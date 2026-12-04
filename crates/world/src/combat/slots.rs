//! Attack slots (ENG-CMB, Combat AI; Rust API): at most the slot limit of attackers make melee
//! attacks on one target at a time, and a freed slot goes to the attacker that has waited
//! longest for one on that target.

use std::collections::BTreeMap;

use mudwright_ecs::{Entity, World};

use super::CombatSettings;
use super::perception::live;
use crate::stream::Persistent;

/// An attacker waiting for a slot on a target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Waiter {
    attacker: u64,
    target: u64,
    /// The last tick it asked; a waiter that stops asking leaves the line.
    asked: u64,
}

/// The attack slots, by persistent ID; transient (ENG-CMB, Determinism and saves).
#[derive(Debug, Default)]
pub struct AttackSlots {
    /// Each holder's target.
    held: BTreeMap<u64, u64>,
    /// Those waiting, in the order they started.
    waiting: Vec<Waiter>,
}

impl AttackSlots {
    fn holders(&self, target: u64) -> usize {
        self.held.values().filter(|t| **t == target).count()
    }

    /// Keeps `attacker`'s place in the line for a slot on `target`, or puts it at the end, and
    /// says whether a slot is free for it: fewer than `limit` are held, and no more than the
    /// free slots wait ahead of it.
    fn open(&mut self, attacker: u64, target: u64, tick: u64, limit: usize) -> bool {
        if self.held.get(&attacker) == Some(&target) {
            return true;
        }
        // Those that stopped asking leave the line, and so does a wait of the attacker's for
        // another target.
        self.waiting.retain(|w| {
            w.asked.saturating_add(1) >= tick && (w.attacker != attacker || w.target == target)
        });
        match self.waiting.iter_mut().find(|w| w.attacker == attacker) {
            Some(w) => w.asked = tick,
            None => self.waiting.push(Waiter {
                attacker,
                target,
                asked: tick,
            }),
        }
        let free = limit.saturating_sub(self.holders(target));
        self.waiting
            .iter()
            .filter(|w| w.target == target)
            .take(free)
            .any(|w| w.attacker == attacker)
    }

    fn acquire(&mut self, attacker: u64, target: u64, tick: u64, limit: usize) -> bool {
        if !self.open(attacker, target, tick, limit) {
            return false;
        }
        self.waiting.retain(|w| w.attacker != attacker);
        self.held.insert(attacker, target);
        true
    }

    fn release(&mut self, attacker: u64) {
        self.held.remove(&attacker);
        self.waiting.retain(|w| w.attacker != attacker);
    }
}

fn id_of(world: &World, e: Entity) -> Option<u64> {
    world.get::<Persistent>(e).map(|p| p.0)
}

fn limit(world: &World) -> usize {
    world
        .try_resource::<CombatSettings>()
        .map_or(2, |s| s.slot_limit)
}

/// Waits for a slot on `target` for `attacker`, keeping its place in the line while it asks
/// in every tick, and says whether one is free for it, without taking it.
pub(super) fn slot_open(world: &mut World, attacker: Entity, target: u64) -> bool {
    let (Some(id), tick, limit) = (id_of(world, attacker), world.tick(), limit(world)) else {
        return false;
    };
    world
        .try_resource_mut::<AttackSlots>()
        .is_some_and(|mut s| s.open(id, target, tick, limit))
}

/// Takes a slot on `target` for `attacker` if one is free for it, and otherwise puts it in
/// line for one; true if it holds one (ENG-CMB, Rust API). An attacker holds at most one slot,
/// which its attack's end releases. An attacker that stops asking in every tick leaves the
/// line.
pub fn acquire_slot(world: &mut World, attacker: Entity, target: u64) -> bool {
    let (Some(id), tick, limit) = (id_of(world, attacker), world.tick(), limit(world)) else {
        return false;
    };
    world
        .try_resource_mut::<AttackSlots>()
        .is_some_and(|mut s| s.acquire(id, target, tick, limit))
}

/// Releases `attacker`'s slot, and takes it out of every line (ENG-CMB, Rust API).
pub fn release_slot(world: &mut World, attacker: Entity) {
    if let Some(id) = id_of(world, attacker)
        && let Some(mut s) = world.try_resource_mut::<AttackSlots>()
    {
        s.release(id);
    }
}

/// Who holds slots on `target`, by persistent ID (ENG-CMB, Rust API).
pub fn slot_holders(world: &World, target: u64) -> Vec<u64> {
    world
        .try_resource::<AttackSlots>()
        .map_or_else(Vec::new, |s| {
            s.held
                .iter()
                .filter(|(_, t)| **t == target)
                .map(|(a, _)| *a)
                .collect()
        })
}

/// Frees the slots of attackers that are no longer live, such as one that despawned.
pub(super) fn prune(world: &mut World) {
    let gone: Vec<u64> = world
        .try_resource::<AttackSlots>()
        .map(|s| {
            s.held
                .keys()
                .copied()
                .filter(|&a| live(world, a).is_none())
                .collect()
        })
        .unwrap_or_default();
    if let Some(mut s) = world.try_resource_mut::<AttackSlots>() {
        for a in gone {
            s.release(a);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::AttackSlots;

    #[test]
    fn a_freed_slot_goes_to_the_longest_waiting_and_a_waiter_that_stops_asking_leaves() {
        let mut s = AttackSlots::default();
        assert!(s.acquire(1, 9, 0, 1));
        assert!(!s.acquire(2, 9, 0, 1));
        assert!(!s.acquire(3, 9, 1, 1));
        assert!(!s.acquire(2, 9, 1, 1));
        s.release(1);
        assert!(!s.acquire(3, 9, 2, 1), "2 waited longer");
        assert!(s.acquire(2, 9, 2, 1));
        s.release(2);
        // 3 stopped asking after tick 2.
        assert!(s.acquire(4, 9, 4, 1));
        assert_eq!(s.holders(9), 1);
    }
}
