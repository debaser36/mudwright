//! Removal detection: one shared log per declared component type, read through a cursor per
//! declaring system (ENG-CORE, Removal detection).

use std::collections::VecDeque;

use crate::Entity;

/// Once a consumer's unread entries reach this many, its cursor skips to the end of the log
/// and its next query reports an overflow (ENG-CORE-050).
pub const REMOVAL_LIMIT: usize = 65_536;

/// What a removal query returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removals {
    /// The entities whose component was removed since the system's last query, in removal
    /// order. An entity can appear more than once.
    Entities(Vec<Entity>),
    /// Too many removals went unread; the consumer rebuilds its state from the world, as on
    /// its first run.
    Overflow,
}

#[derive(Debug, Clone, Copy)]
struct Cursor {
    /// The absolute index of the consumer's next unread entry.
    next: u64,
    overflow: bool,
}

/// The removals of one component type that some declaring consumer hasn't read yet.
#[derive(Debug, Default)]
pub(crate) struct RemovalLog {
    entries: VecDeque<Entity>,
    /// The absolute index of `entries[0]`.
    start: u64,
    cursors: Vec<Cursor>,
}

impl RemovalLog {
    fn end(&self) -> u64 {
        self.start + self.entries.len() as u64
    }

    /// Adds a consumer whose cursor starts at the end of the log; returns its index.
    pub(crate) fn add_consumer(&mut self) -> usize {
        self.cursors.push(Cursor {
            next: self.end(),
            overflow: false,
        });
        self.cursors.len() - 1
    }

    /// Appends a removal; skips every consumer whose unread entries reach the limit.
    pub(crate) fn push(&mut self, entity: Entity) {
        self.entries.push_back(entity);
        let end = self.end();
        let mut skipped = false;
        for cursor in &mut self.cursors {
            if end - cursor.next >= REMOVAL_LIMIT as u64 {
                cursor.next = end;
                cursor.overflow = true;
                skipped = true;
            }
        }
        if skipped {
            self.trim();
        }
    }

    /// The consumer's unread removals, or an overflow; its cursor moves to the end.
    pub(crate) fn read(&mut self, consumer: usize) -> Removals {
        let end = self.end();
        let cursor = &mut self.cursors[consumer];
        let from = cursor.next;
        cursor.next = end;
        let result = if std::mem::take(&mut cursor.overflow) {
            Removals::Overflow
        } else {
            let skip = usize::try_from(from - self.start).unwrap_or(usize::MAX);
            Removals::Entities(self.entries.iter().skip(skip).copied().collect())
        };
        self.trim();
        result
    }

    /// Makes every consumer's next query report an overflow, and empties the log.
    pub(crate) fn overflow_all(&mut self) {
        let end = self.end();
        for cursor in &mut self.cursors {
            cursor.next = end;
            cursor.overflow = true;
        }
        self.trim();
    }

    /// Drops the entries every cursor has passed.
    fn trim(&mut self) {
        let end = self.end();
        let min = self.cursors.iter().map(|c| c.next).min().unwrap_or(end);
        let drop = usize::try_from(min - self.start).unwrap_or(self.entries.len());
        self.entries.drain(..drop.min(self.entries.len()));
        self.start = min;
    }

    /// The number of entries kept.
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use mudwright_core::HandleAllocator;

    use super::*;

    fn entities(n: usize) -> Vec<Entity> {
        let mut ids = HandleAllocator::new();
        (0..n).map(|_| ids.allocate()).collect()
    }

    // req: ENG-CORE-050
    #[test]
    fn the_limit_counts_unread_entries_inclusively() {
        let e = entities(REMOVAL_LIMIT);
        let mut log = RemovalLog::default();
        let c = log.add_consumer();
        for &x in &e[..REMOVAL_LIMIT - 1] {
            log.push(x);
        }
        assert_eq!(
            log.read(c),
            Removals::Entities(e[..REMOVAL_LIMIT - 1].to_vec())
        );
        assert_eq!(log.len(), 0);

        for &x in &e {
            log.push(x);
        }
        assert_eq!(log.read(c), Removals::Overflow);
        assert_eq!(log.len(), 0);
        assert_eq!(log.read(c), Removals::Entities(Vec::new()));
    }

    #[test]
    fn an_entry_is_kept_until_every_cursor_passed_it() {
        let e = entities(3);
        let mut log = RemovalLog::default();
        let (a, b) = (log.add_consumer(), log.add_consumer());
        log.push(e[0]);
        log.push(e[1]);
        assert_eq!(log.read(a), Removals::Entities(e[..2].to_vec()));
        assert_eq!(log.len(), 2);
        log.push(e[2]);
        assert_eq!(log.read(b), Removals::Entities(e.clone()));
        assert_eq!(log.len(), 1);
        assert_eq!(log.read(a), Removals::Entities(vec![e[2]]));
        assert_eq!(log.len(), 0);
    }
}
