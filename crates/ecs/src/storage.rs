//! Sparse-set component storage (ENG-ARCH, Data model) and the borrowed views it hands out.
//!
//! Each component instance sits in its own `RefCell`, so a query can hand out mutable access
//! to many instances at once without `unsafe`. The storage's own borrow flag is what detects
//! conflicts between queries (ENG-CORE-003); an instance's cell only guards an item kept
//! alive after its query was dropped. Change stamps sit beside the instances in plain
//! `Cell`s, so a `Changed` filter reads them while a mutable item holds the instance.

use std::any::Any;
use std::cell::{self, Cell, RefCell};
use std::ops::{Deref, DerefMut};

use crate::Entity;
use crate::borrow::{BorrowFlag, ExclusiveGuard, SharedGuard};

/// The storage of one component type: a dense array of instances, the entity and change
/// stamp of each, and a map from entity slot index to dense position.
/// Unnameable outside the crate: it appears in [`crate::QueryData`] states only.
pub struct Storage<T> {
    pub(crate) name: &'static str,
    pub(crate) flag: BorrowFlag,
    /// Dense position plus one, by entity slot index; 0 is absent.
    sparse: Vec<u32>,
    entities: Vec<Entity>,
    values: Vec<RefCell<T>>,
    /// The change epoch each instance was last changed at.
    stamps: Vec<Cell<u64>>,
}

impl<T: 'static> Storage<T> {
    pub(crate) fn new(name: &'static str) -> Self {
        Self {
            name,
            flag: BorrowFlag::default(),
            sparse: Vec::new(),
            entities: Vec::new(),
            values: Vec::new(),
            stamps: Vec::new(),
        }
    }

    /// The entities that have this component, in dense order.
    pub(crate) fn entities(&self) -> &[Entity] {
        &self.entities
    }

    fn dense(&self, entity: Entity) -> Option<usize> {
        let d = *self.sparse.get(entity.index() as usize)?;
        let d = d.checked_sub(1)? as usize;
        (self.entities[d] == entity).then_some(d)
    }

    pub(crate) fn contains(&self, entity: Entity) -> bool {
        self.dense(entity).is_some()
    }

    /// The epoch the entity's instance was last changed at, if it has one.
    pub(crate) fn stamp(&self, entity: Entity) -> Option<u64> {
        self.dense(entity).map(|d| self.stamps[d].get())
    }

    /// The entity's instance, for engine code that holds the world exclusively, where no
    /// item can be live.
    pub(crate) fn peek(&self, entity: Entity) -> Option<cell::Ref<'_, T>> {
        self.dense(entity).map(|d| self.values[d].borrow())
    }

    /// The entity's instance for writing, stamped with `epoch`.
    pub(crate) fn modify(&mut self, entity: Entity, epoch: u64) -> Option<&mut T> {
        let d = self.dense(entity)?;
        self.stamps[d].set(epoch);
        Some(self.values[d].get_mut())
    }

    /// Inserts or replaces the entity's instance, stamped with `epoch`; returns the old value.
    pub(crate) fn insert(&mut self, entity: Entity, value: T, epoch: u64) -> Option<T> {
        if let Some(d) = self.dense(entity) {
            self.stamps[d].set(epoch);
            return Some(std::mem::replace(self.values[d].get_mut(), value));
        }
        let index = entity.index() as usize;
        if self.sparse.len() <= index {
            self.sparse.resize(index + 1, 0);
        }
        let Ok(position) = u32::try_from(self.entities.len() + 1) else {
            panic!("storage of `{}` is full", self.name);
        };
        self.sparse[index] = position;
        self.entities.push(entity);
        self.values.push(RefCell::new(value));
        self.stamps.push(Cell::new(epoch));
        None
    }

    /// Removes the entity's instance; the last instance moves into the gap.
    pub(crate) fn remove(&mut self, entity: Entity) -> Option<T> {
        let d = self.dense(entity)?;
        self.sparse[entity.index() as usize] = 0;
        self.entities.swap_remove(d);
        self.stamps.swap_remove(d);
        let value = self.values.swap_remove(d).into_inner();
        if let Some(&moved) = self.entities.get(d) {
            // Fits: it held a larger position before the move.
            self.sparse[moved.index() as usize] = (d + 1) as u32;
        }
        Some(value)
    }

    /// Shared access to the entity's instance.
    pub(crate) fn read<'w>(
        &'w self,
        entity: Entity,
        guard: Option<SharedGuard<'w>>,
    ) -> Option<Ref<'w, T>> {
        let d = self.dense(entity)?;
        let Ok(value) = self.values[d].try_borrow() else {
            outlived(self.name, entity)
        };
        Some(Ref {
            value,
            _guard: guard,
        })
    }

    /// Mutable access to the entity's instance; writes through it stamp `epoch`.
    pub(crate) fn write<'w>(
        &'w self,
        entity: Entity,
        epoch: u64,
        guard: Option<ExclusiveGuard<'w>>,
    ) -> Option<Mut<'w, T>> {
        let d = self.dense(entity)?;
        let Ok(value) = self.values[d].try_borrow_mut() else {
            outlived(self.name, entity)
        };
        Some(Mut {
            value,
            stamp: &self.stamps[d],
            epoch,
            _guard: guard,
        })
    }
}

fn outlived(name: &str, entity: Entity) -> ! {
    panic!(
        "borrow conflict: `{name}` of {entity:?} is still borrowed by an item that outlived its query"
    )
}

/// A storage without its component type, for operations that span every storage.
pub(crate) trait ErasedStorage {
    /// Removes the entity's instance, if any; returns whether it had one.
    fn remove_entity(&mut self, entity: Entity) -> bool;
    /// Removes every instance.
    fn clear(&mut self);
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

impl<T: 'static> ErasedStorage for Storage<T> {
    fn remove_entity(&mut self, entity: Entity) -> bool {
        self.remove(entity).is_some()
    }

    fn clear(&mut self) {
        self.sparse.clear();
        self.entities.clear();
        self.values.clear();
        self.stamps.clear();
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Shared access to one component instance. Holds the storage's borrow when it came from
/// `get`; query items rely on their query's borrow.
pub struct Ref<'w, T> {
    value: cell::Ref<'w, T>,
    _guard: Option<SharedGuard<'w>>,
}

impl<T> Deref for Ref<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

/// Mutable access to one component instance; its first mutable dereference stamps the
/// instance with the current change epoch (ENG-CORE, Change detection).
pub struct Mut<'w, T> {
    value: cell::RefMut<'w, T>,
    stamp: &'w Cell<u64>,
    epoch: u64,
    _guard: Option<ExclusiveGuard<'w>>,
}

impl<T> Deref for Mut<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> DerefMut for Mut<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.stamp.set(self.epoch);
        &mut self.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mudwright_core::HandleAllocator;

    #[test]
    fn removal_moves_the_last_instance_into_the_gap() {
        let mut ids = HandleAllocator::new();
        let e: Vec<Entity> = (0..4).map(|_| ids.allocate()).collect();
        let mut s = Storage::new("n");
        for (i, &id) in e.iter().enumerate() {
            s.insert(id, i, 1);
        }
        assert_eq!(s.remove(e[1]), Some(1));
        assert_eq!(s.entities(), &[e[0], e[3], e[2]]);
        assert_eq!(*s.read(e[3], None).unwrap(), 3);
        assert_eq!(s.remove(e[2]), Some(2));
        assert_eq!(s.remove(e[2]), None);
        assert_eq!(s.entities(), &[e[0], e[3]]);
    }
}
