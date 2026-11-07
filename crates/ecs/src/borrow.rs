//! Run-time borrow states of component storages (ENG-CORE, Queries and borrowing; ADR-0035).

use std::cell::Cell;

/// The borrow state of one storage: any number of shared borrows (a positive count), one
/// exclusive borrow (-1), or none (0).
#[derive(Default)]
pub(crate) struct BorrowFlag(Cell<isize>);

/// The kind of borrow that blocked a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Held {
    Shared,
    Exclusive,
}

impl Held {
    /// The access as written in a query term, such as `&mut position`.
    pub(crate) fn term(self, name: &str) -> String {
        match self {
            Self::Shared => format!("&{name}"),
            Self::Exclusive => format!("&mut {name}"),
        }
    }
}

impl BorrowFlag {
    /// A shared borrow, or the kind of borrow that blocks it.
    pub(crate) fn shared(&self) -> Result<SharedGuard<'_>, Held> {
        let n = self.0.get();
        if n < 0 {
            return Err(Held::Exclusive);
        }
        self.0.set(n + 1);
        Ok(SharedGuard(&self.0))
    }

    /// An exclusive borrow, or the kind of borrow that blocks it.
    pub(crate) fn exclusive(&self) -> Result<ExclusiveGuard<'_>, Held> {
        match self.0.get() {
            0 => {
                self.0.set(-1);
                Ok(ExclusiveGuard(&self.0))
            }
            n if n < 0 => Err(Held::Exclusive),
            _ => Err(Held::Shared),
        }
    }
}

/// The panic for a request that conflicts with a live borrow; names both accesses
/// (ENG-CORE-003).
pub(crate) fn conflict(requested: &str, held: &str) -> ! {
    panic!("borrow conflict: `{requested}` requested while `{held}` is live")
}

/// A live shared borrow of a storage; released when dropped.
pub struct SharedGuard<'w>(&'w Cell<isize>);

impl Drop for SharedGuard<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

/// A live exclusive borrow of a storage; released when dropped.
pub struct ExclusiveGuard<'w>(&'w Cell<isize>);

impl Drop for ExclusiveGuard<'_> {
    fn drop(&mut self) {
        self.0.set(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_borrows_stack_and_block_exclusive_ones() {
        let flag = BorrowFlag::default();
        let a = flag.shared().unwrap();
        let b = flag.shared().unwrap();
        assert_eq!(flag.exclusive().err(), Some(Held::Shared));
        drop((a, b));
        let c = flag.exclusive().unwrap();
        assert_eq!(flag.shared().err(), Some(Held::Exclusive));
        assert_eq!(flag.exclusive().err(), Some(Held::Exclusive));
        drop(c);
        assert!(flag.shared().is_ok());
    }
}
