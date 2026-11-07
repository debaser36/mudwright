//! Sparse-set component storage (ENG-ARCH, Data model) and the borrowed views it hands out.
//!
//! Each component instance sits in its own `RefCell`, so a query can hand out mutable access
//! to many instances at once without `unsafe`. The storage's own borrow flag is what detects
//! conflicts between queries (ENG-CORE-003); an instance's cell only guards an item kept
//! alive after its query was dropped.

use std::any::Any;
use std::cell::{self, RefCell};
use std::ops::{Deref, DerefMut};

use crate::Entity;
use crate::borrow::{BorrowFlag, ExclusiveGuard, SharedGuard};

/// One component instance and the change epoch it was last changed at.
pub(crate) struct Slot<T> {
    pub(crate) value: T,
    pub(crate) stamp: u64,
}

/// The storage of one component type: a dense array of instances, the entity of each, and a
/// map from entity slot index to dense position.
/// Unnameable outside the crate: it appears in [`crate::QueryData`] states only.
pub struct Storage<T> {
    pub(crate) name: &'static str,
    pub(crate) flag: BorrowFlag,
    /// Dense position plus one, by entity slot index; 0 is absent.
    sparse: Vec<u32>,
    entities: Vec<Entity>,
    slots: Vec<RefCell<Slot<T>>>,
}

impl<T: 'static> Storage<T> {
    pub(crate) fn new(name: &'static str) -> Self {
        Self {
            name,
            flag: BorrowFlag::default(),
            sparse: Vec::new(),
            entities: Vec::new(),
            slots: Vec::new(),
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

    /// Inserts or replaces the entity's instance, stamped with `epoch`; returns the old value.
    pub(crate) fn insert(&mut self, entity: Entity, value: T, epoch: u64) -> Option<T> {
        if let Some(d) = self.dense(entity) {
            let slot = self.slots[d].get_mut();
            slot.stamp = epoch;
            return Some(std::mem::replace(&mut slot.value, value));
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
        self.slots.push(RefCell::new(Slot {
            value,
            stamp: epoch,
        }));
        None
    }

    /// Removes the entity's instance; the last instance moves into the gap.
    pub(crate) fn remove(&mut self, entity: Entity) -> Option<T> {
        let d = self.dense(entity)?;
        self.sparse[entity.index() as usize] = 0;
        self.entities.swap_remove(d);
        let slot = self.slots.swap_remove(d).into_inner();
        if let Some(&moved) = self.entities.get(d) {
            // Fits: it held a larger position before the move.
            self.sparse[moved.index() as usize] = (d + 1) as u32;
        }
        Some(slot.value)
    }

    /// The entity's instance cell.
    pub(crate) fn cell(&self, entity: Entity) -> Option<&RefCell<Slot<T>>> {
        self.dense(entity).map(|d| &self.slots[d])
    }

    /// Shared access to the entity's instance.
    pub(crate) fn read<'w>(
        &'w self,
        entity: Entity,
        guard: Option<SharedGuard<'w>>,
    ) -> Option<Ref<'w, T>> {
        let cell = self.cell(entity)?;
        let Ok(slot) = cell.try_borrow() else {
            outlived(self.name, entity)
        };
        Some(Ref {
            value: cell::Ref::map(slot, |s| &s.value),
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
        let cell = self.cell(entity)?;
        let Ok(slot) = cell.try_borrow_mut() else {
            outlived(self.name, entity)
        };
        Some(Mut {
            slot,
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
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

impl<T: 'static> ErasedStorage for Storage<T> {
    fn remove_entity(&mut self, entity: Entity) -> bool {
        self.remove(entity).is_some()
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
    slot: cell::RefMut<'w, Slot<T>>,
    epoch: u64,
    _guard: Option<ExclusiveGuard<'w>>,
}

impl<T> Deref for Mut<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.slot.value
    }
}

impl<T> DerefMut for Mut<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.slot.stamp = self.epoch;
        &mut self.slot.value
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
