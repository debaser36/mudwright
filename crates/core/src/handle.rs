//! Generational handles and their slot allocator (ENG-CORE, Handles; ADR-0001).

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;

/// A 64-bit generational handle of kind `K`: a 32-bit slot index plus the slot's 32-bit
/// generation. Handles of different kinds are distinct types (ENG-CORE-020). They compare,
/// order, and hash by index, then generation. There is no null handle; absence is an
/// `Option`.
pub struct Handle<K> {
    index: u32,
    generation: u32,
    kind: PhantomData<fn() -> K>,
}

impl<K> Handle<K> {
    /// The handle for this slot index and generation.
    pub const fn new(index: u32, generation: u32) -> Self {
        Self {
            index,
            generation,
            kind: PhantomData,
        }
    }

    /// The slot index.
    pub const fn index(self) -> u32 {
        self.index
    }

    /// The slot generation.
    pub const fn generation(self) -> u32 {
        self.generation
    }

    /// The handle as 64 bits: the generation in the high half, the index in the low half.
    pub const fn to_bits(self) -> u64 {
        ((self.generation as u64) << 32) | self.index as u64
    }

    /// The handle [`Handle::to_bits`] returned these bits for.
    pub const fn from_bits(bits: u64) -> Self {
        Self::new(bits as u32, (bits >> 32) as u32)
    }
}

impl<K> Clone for Handle<K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K> Copy for Handle<K> {}

impl<K> PartialEq for Handle<K> {
    fn eq(&self, other: &Self) -> bool {
        (self.index, self.generation) == (other.index, other.generation)
    }
}

impl<K> Eq for Handle<K> {}

impl<K> PartialOrd for Handle<K> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<K> Ord for Handle<K> {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.index, self.generation).cmp(&(other.index, other.generation))
    }
}

impl<K> Hash for Handle<K> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.index.hash(state);
        self.generation.hash(state);
    }
}

impl<K> fmt::Debug for Handle<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = std::any::type_name::<K>();
        let kind = kind.rsplit("::").next().unwrap_or(kind);
        write!(f, "{kind}({}v{})", self.index, self.generation)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Slot {
    generation: u32,
    live: bool,
}

/// Hands out handles of kind `K` and detects stale ones. A freed slot is reused with its
/// generation raised by one, so a stale handle never resolves to the slot's new occupant
/// (ENG-ARCH-005). A slot whose generation is at its maximum is retired when freed and never
/// reused. Freed slots are reused most recently freed first, so the same sequence of
/// operations always hands out the same handles.
pub struct HandleAllocator<K> {
    slots: Vec<Slot>,
    free: Vec<u32>,
    live: usize,
    kind: PhantomData<fn() -> K>,
}

/// The number of slots an allocator has room for: every `u32` index.
const SLOT_ROOM: usize = 1 << 32;

impl<K> HandleAllocator<K> {
    /// An allocator with no slots in use.
    pub fn new() -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
            live: 0,
            kind: PhantomData,
        }
    }

    /// A fresh live handle.
    ///
    /// # Panics
    ///
    /// When every one of the 2³² slots is live or retired (ENG-CORE, Entities).
    pub fn allocate(&mut self) -> Handle<K> {
        self.live += 1;
        if let Some(index) = self.free.pop() {
            let slot = &mut self.slots[index as usize];
            slot.live = true;
            return Handle::new(index, slot.generation);
        }
        let Ok(index) = u32::try_from(self.slots.len()) else {
            panic!(
                "{} handles: all {SLOT_ROOM} slots are live or retired",
                std::any::type_name::<K>()
            );
        };
        self.slots.push(Slot {
            generation: 0,
            live: true,
        });
        Handle::new(index, 0)
    }

    /// Frees a live handle's slot; returns false, changing nothing, for a stale handle.
    pub fn free(&mut self, handle: Handle<K>) -> bool {
        if !self.is_live(handle) {
            return false;
        }
        self.live -= 1;
        let slot = &mut self.slots[handle.index as usize];
        slot.live = false;
        if let Some(next) = slot.generation.checked_add(1) {
            slot.generation = next;
            self.free.push(handle.index);
        }
        true
    }

    /// Whether the handle is live: its slot is in use and has the handle's generation.
    pub fn is_live(&self, handle: Handle<K>) -> bool {
        self.slots
            .get(handle.index as usize)
            .is_some_and(|s| s.live && s.generation == handle.generation)
    }

    /// The number of live handles.
    pub fn live_count(&self) -> usize {
        self.live
    }

    /// The number of slots ever used, live, free, or retired; live handles have indices below
    /// it.
    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    /// The live handle in slot `index`, if the slot is live.
    pub fn live_at(&self, index: u32) -> Option<Handle<K>> {
        self.slots
            .get(index as usize)
            .filter(|s| s.live)
            .map(|s| Handle::new(index, s.generation))
    }

    /// Frees every live handle, keeping every slot's generation rules, and orders the free
    /// slots so they are reused in ascending index order. After it, the same sequence of
    /// allocations hands out the same indices whatever the allocator held before.
    pub fn free_all(&mut self) {
        let mut free = vec![false; self.slots.len()];
        for &index in &self.free {
            free[index as usize] = true;
        }
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if slot.live {
                slot.live = false;
                if let Some(next) = slot.generation.checked_add(1) {
                    slot.generation = next;
                    free[index] = true;
                }
            }
        }
        self.live = 0;
        // Reuse pops from the end, so the lowest index goes last.
        self.free = (0..self.slots.len())
            .rev()
            .filter(|&i| free[i])
            .map(|i| i as u32)
            .collect();
    }

    /// Sets a live handle's slot to the maximum generation and returns the handle that now
    /// names it. Only for tests of slot retirement (ENG-ARCH-005), which would otherwise free
    /// a slot 2³² times.
    #[doc(hidden)]
    pub fn force_max_generation(&mut self, handle: Handle<K>) -> Option<Handle<K>> {
        if !self.is_live(handle) {
            return None;
        }
        self.slots[handle.index as usize].generation = u32::MAX;
        Some(Handle::new(handle.index, u32::MAX))
    }
}

impl<K> Default for HandleAllocator<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K> fmt::Debug for HandleAllocator<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HandleAllocator")
            .field("live", &self.live)
            .field("slots", &self.slots.len())
            .field("free", &self.free.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::hash_map::DefaultHasher;

    use super::*;

    struct Thing;

    fn hash(h: Handle<Thing>) -> u64 {
        let mut s = DefaultHasher::new();
        h.hash(&mut s);
        s.finish()
    }

    #[test]
    fn a_handle_is_64_bit_and_round_trips_through_its_bits() {
        assert_eq!(size_of::<Handle<Thing>>(), 8);
        assert_eq!(size_of::<Option<Handle<Thing>>>(), 12);
        let h = Handle::<Thing>::new(7, 3);
        assert_eq!(h.to_bits(), (3 << 32) | 7);
        assert_eq!(Handle::<Thing>::from_bits(h.to_bits()), h);
    }

    #[test]
    fn handles_order_by_index_then_generation() {
        let mut hs = [
            Handle::<Thing>::new(2, 0),
            Handle::new(1, 5),
            Handle::new(1, 2),
        ];
        hs.sort();
        assert_eq!(
            hs,
            [Handle::new(1, 2), Handle::new(1, 5), Handle::new(2, 0)]
        );
        assert_eq!(hash(Handle::new(4, 1)), hash(Handle::new(4, 1)));
        assert_ne!(Handle::<Thing>::new(4, 1), Handle::new(4, 2));
        assert_eq!(format!("{:?}", Handle::<Thing>::new(4, 1)), "Thing(4v1)");
    }

    #[test]
    fn a_stale_handle_is_never_live_after_its_slot_is_reused() {
        let mut slots = HandleAllocator::<Thing>::new();
        let old = slots.allocate();
        let other = slots.allocate();
        assert!(slots.free(old));
        assert!(!slots.is_live(old));
        assert!(!slots.free(old), "freeing a stale handle changes nothing");
        let reused = slots.allocate();
        assert_eq!(reused.index(), old.index());
        assert_ne!(reused, old);
        assert!(!slots.is_live(old));
        assert!(slots.is_live(reused) && slots.is_live(other));
        assert_eq!(slots.live_at(old.index()), Some(reused));
        assert_eq!(slots.live_count(), 2);
    }

    #[test]
    fn a_slot_at_maximum_generation_retires_when_freed() {
        let mut slots = HandleAllocator::<Thing>::new();
        let h = slots.allocate();
        let max = slots.force_max_generation(h).unwrap();
        assert!(!slots.is_live(h));
        assert!(slots.free(max));
        let next = slots.allocate();
        assert_ne!(next.index(), max.index(), "the retired slot isn't reused");
        assert!(!slots.is_live(max));
        assert_eq!(slots.live_at(max.index()), None);
        assert_eq!(slots.slot_count(), 2);
    }

    #[test]
    fn the_same_operations_hand_out_the_same_handles() {
        let run = || {
            let mut slots = HandleAllocator::<Thing>::new();
            let hs: Vec<_> = (0..5).map(|_| slots.allocate()).collect();
            slots.free(hs[1]);
            slots.free(hs[3]);
            (0..3).map(|_| slots.allocate()).collect::<Vec<_>>()
        };
        let first = run();
        assert_eq!(first, run());
        assert_eq!(first[0], Handle::new(3, 1));
        assert_eq!(first[1], Handle::new(1, 1));
        assert_eq!(first[2], Handle::new(5, 0));
    }

    #[test]
    fn free_all_reuses_slots_in_ascending_order_and_keeps_generations() {
        let mut slots = HandleAllocator::<Thing>::new();
        let hs: Vec<_> = (0..4).map(|_| slots.allocate()).collect();
        slots.free(hs[2]);
        let retiring = slots.force_max_generation(hs[3]).unwrap();
        slots.free_all();
        assert_eq!(slots.live_count(), 0);
        assert!(hs.iter().all(|&h| !slots.is_live(h)));
        let again: Vec<_> = (0..4).map(|_| slots.allocate()).collect();
        assert_eq!(
            again,
            [
                Handle::new(0, 1),
                Handle::new(1, 1),
                Handle::new(2, 1),
                Handle::new(4, 0)
            ]
        );
        assert_eq!(
            slots.live_at(retiring.index()),
            None,
            "the retired slot stays retired"
        );
    }
}
