//! The ring buffer of recent log lines the crash report reads (ENG-CORE, Logging).
//!
//! Each slot has its own lock, held only to swap one line in or out. A snapshot never waits:
//! it skips a slot that a logging thread holds at that moment, so a panic hook gets the
//! lines even while another thread is stuck inside a log call.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError, TryLockError};

/// A fixed number of the most recent lines.
pub(crate) struct Ring {
    /// Each slot holds a line with its sequence number, so a snapshot can order them.
    slots: Vec<Mutex<(u64, String)>>,
    next: AtomicU64,
}

impl Ring {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            slots: (0..capacity)
                .map(|_| Mutex::new((0, String::new())))
                .collect(),
            next: AtomicU64::new(1),
        }
    }

    pub(crate) fn push(&self, line: &str) {
        let seq = self.next.fetch_add(1, Ordering::Relaxed);
        let slot = &self.slots[(seq % self.slots.len() as u64) as usize];
        let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
        slot.0 = seq;
        slot.1.clear();
        slot.1.push_str(line);
        crate::crash::mirror_line(seq, line);
    }

    /// Copies every line into the crash helper's shared memory, each under its slot's lock.
    pub(crate) fn mirror_all(&self, region: &crate::crash::Region) {
        for slot in &self.slots {
            let slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
            if slot.0 > 0 {
                region.put_line(slot.0, &slot.1);
            }
        }
    }

    /// The lines, oldest first, without waiting for any lock.
    pub(crate) fn snapshot(&self) -> Vec<String> {
        let mut lines: Vec<(u64, String)> = self
            .slots
            .iter()
            .filter_map(|slot| match slot.try_lock() {
                Ok(s) => Some(s.clone()),
                Err(TryLockError::Poisoned(p)) => Some(p.into_inner().clone()),
                Err(TryLockError::WouldBlock) => None,
            })
            .filter(|(seq, _)| *seq > 0)
            .collect();
        lines.sort_unstable_by_key(|(seq, _)| *seq);
        lines.into_iter().map(|(_, line)| line).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_keeps_the_newest_lines_in_order() {
        let ring = Ring::new(3);
        for i in 0..5 {
            ring.push(&format!("{i}"));
        }
        assert_eq!(ring.snapshot(), ["2", "3", "4"]);
        let held = ring.slots[0].lock().unwrap();
        assert_eq!(
            ring.snapshot().len(),
            2,
            "a held slot is skipped, not waited for"
        );
        drop(held);
    }
}
