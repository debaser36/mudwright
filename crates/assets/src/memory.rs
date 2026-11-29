//! Memory tracking per asset kind (ENG-ASSET, Lifetime and memory): each kind has a meter of
//! the RAM its data holds, current and peak, which the diagnostics view shows. Whatever holds
//! a kind's data counts it with a [`Charge`], which lasts until it is dropped. The meter is
//! shared through an `Arc` and counts with atomics, so jobs on workers charge it too.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Default)]
struct Counts {
    current: AtomicU64,
    peak: AtomicU64,
}

/// One asset kind's meter: the bytes its charges hold now, and the most they held at once.
/// Cloning shares the meter.
#[derive(Debug, Clone, Default)]
pub struct KindMemory(Arc<Counts>);

impl KindMemory {
    /// Counts `bytes` until the charge is dropped.
    pub fn charge(&self, bytes: usize) -> Charge {
        let mut charge = Charge {
            memory: self.clone(),
            bytes: 0,
        };
        charge.set(bytes);
        charge
    }

    /// The bytes held now.
    pub fn current(&self) -> u64 {
        self.0.current.load(Ordering::Relaxed)
    }

    /// The most bytes held at once since the meter began or [`Self::reset_peak`].
    pub fn peak(&self) -> u64 {
        self.0.peak.load(Ordering::Relaxed)
    }

    /// Starts a new peak from the bytes held now.
    pub fn reset_peak(&self) {
        self.0.peak.store(self.current(), Ordering::Relaxed);
    }

    fn add(&self, bytes: u64) {
        let now = self.0.current.fetch_add(bytes, Ordering::Relaxed) + bytes;
        self.0.peak.fetch_max(now, Ordering::Relaxed);
    }

    fn sub(&self, bytes: u64) {
        self.0.current.fetch_sub(bytes, Ordering::Relaxed);
    }
}

/// Bytes counted against a kind's meter until the charge is dropped.
#[derive(Debug)]
pub struct Charge {
    memory: KindMemory,
    bytes: u64,
}

impl Charge {
    /// The bytes it counts.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Counts `bytes` instead, as when data is turned into other data in its place.
    pub fn set(&mut self, bytes: usize) {
        let bytes = bytes as u64;
        if bytes > self.bytes {
            self.memory.add(bytes - self.bytes);
        } else {
            self.memory.sub(self.bytes - bytes);
        }
        self.bytes = bytes;
    }

    /// Adds `other`'s bytes to this charge; both count against one meter.
    pub fn absorb(&mut self, mut other: Charge) {
        self.bytes += std::mem::take(&mut other.bytes);
    }
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.memory.sub(self.bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charges_count_until_dropped_and_the_peak_keeps_the_most_held_at_once() {
        let m = KindMemory::default();
        let a = m.charge(100);
        let mut b = m.charge(50);
        assert_eq!((m.current(), m.peak()), (150, 150));
        b.set(20);
        assert_eq!((m.current(), m.peak()), (120, 150));
        drop(a);
        assert_eq!((m.current(), m.peak()), (20, 150));
        m.reset_peak();
        assert_eq!(m.peak(), 20);
        let c = m.charge(5);
        b.absorb(c);
        assert_eq!((b.bytes(), m.current()), (25, 25));
        drop(b);
        assert_eq!((m.current(), m.peak()), (0, 25));
    }

    #[test]
    fn charges_from_several_threads_add_up() {
        let m = KindMemory::default();
        let charges: Vec<Charge> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..4).map(|_| s.spawn(|| m.charge(1000))).collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!((m.current(), m.peak()), (4000, 4000));
        drop(charges);
        assert_eq!(m.current(), 0);
    }
}
