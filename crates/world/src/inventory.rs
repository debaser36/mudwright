//! Inventories and transfers (ENG-ENT, Inventories and carrying): who carries what, the
//! carried index, the transfer operation with its splits and merges, giving, and
//! destroying down the chain. Each works on live, stored, and pristine entities alike.

use std::collections::BTreeSet;

use mudwright_core::math::Vec3;
use mudwright_core::serial::{EntryRef, Serial, Value};
use mudwright_ecs::{Entity, Transform, World};

use crate::define::ITEM_KIND;
use crate::items::{MAX_STACKS, Stack};
use crate::stream::{EntityState, Persistent, Resolved, StoredExtra, Streaming};

/// Where a transfer puts what it moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dest {
    /// Into a carrier's inventory, or a container item.
    Carrier(u64),
    /// Into the world, in front of the nearest carrier up the chain that isn't an item.
    Drop,
}

/// How far in front of its carrier a dropped item lands.
pub const DROP_DISTANCE: f32 = 0.5;

impl Streaming {
    /// Records which carrier carries an entity, keeping the carried index: every carried
    /// entity except a starting item still with the carrier content gives it.
    pub(crate) fn index_carrier(&mut self, id: u64, carrier: Option<u64>) {
        for set in self.carried_index.values_mut() {
            set.remove(&id);
        }
        if let Some(c) = carrier
            && self.content_carrier(id) != Some(c)
        {
            self.carried_index.entry(c).or_default().insert(id);
        }
    }

    /// The carrier of an entity: its live carrier, its stored one, or, for a pristine
    /// starting item, the one content gives it.
    pub fn carrier_of(&self, id: u64) -> Option<u64> {
        if let Some(c) = self.carried.get(&id) {
            return Some(*c);
        }
        if let Some(c) = self.extras.get(&id).and_then(|x| x.carrier) {
            return Some(c);
        }
        match self.states.get(&id) {
            Some(_) => None,
            None => self.content_carrier(id),
        }
    }

    /// What a carrier carries directly, in ascending order of persistent ID: the carried
    /// index's entities and its pristine starting items, without scanning stored state
    /// (ENG-ENT-038, ENG-ENT-046).
    pub fn carried_items(&self, carrier: u64) -> Vec<u64> {
        let mut out: BTreeSet<u64> = self
            .carried_index
            .get(&carrier)
            .cloned()
            .unwrap_or_default();
        out.extend(self.starting_of(carrier));
        out.into_iter()
            .filter(|id| !matches!(self.states.get(id), Some(EntityState::Destroyed)))
            .filter(|id| self.carrier_of(*id) == Some(carrier))
            .collect()
    }

    /// Everything a carrier holds, at any level: its items, and what its container items
    /// hold.
    pub fn carried_deep(&self, carrier: u64) -> Vec<u64> {
        let mut out = Vec::new();
        for id in self.carried_items(carrier) {
            out.push(id);
            out.extend(self.carried_items(id));
        }
        out
    }

    /// The item entry an entity was spawned from, if it is an item.
    pub fn item_entry(&self, id: u64) -> Option<String> {
        self.entry_of(id)
            .filter(|e| e.kind == ITEM_KIND)
            .map(|e| e.id)
    }

    /// A component's value on any entity, live or not.
    fn component(&self, world: &World, id: u64, name: &str) -> Option<Value> {
        match self.resolve(id) {
            Resolved::Live(e) => world
                .serialize_entity(e)
                .into_iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| v),
            Resolved::NotLoaded => self.stored_component(id, name),
            _ => None,
        }
    }

    /// A stack's count; 1 if it has none.
    pub fn count_of(&self, world: &World, id: u64) -> u32 {
        // A live stack's component is read as it is, not serialized with the others.
        if let Resolved::Live(e) = self.resolve(id) {
            return world.get::<Stack>(e).map_or(1, |s| s.count);
        }
        self.component(world, id, "stack")
            .and_then(|v| Stack::from_value(&v))
            .map_or(1, |s| s.count)
    }

    pub(crate) fn set_count(&mut self, world: &mut World, id: u64, count: u32) {
        let value = Stack { count }.to_value();
        match self.resolve(id) {
            Resolved::Live(e) => {
                if let Err(err) = world.deserialize_component(e, "stack", &value) {
                    log::warn!("{id:#x}: {err}");
                }
            }
            _ => {
                if let Err(err) = self.set_stored_component(id, "stack", value) {
                    log::warn!("{err}");
                }
            }
        }
    }

    /// Whether an entity can take an item: a container item that accepts its entry, or
    /// anything else with the carrier component.
    fn takes(&self, world: &World, carrier: u64, item: &str) -> Result<(), String> {
        if !matches!(
            self.resolve(carrier),
            Resolved::Live(_) | Resolved::NotLoaded
        ) {
            return Err(format!("the carrier {carrier:#x} is absent"));
        }
        match self.item_entry(carrier) {
            Some(container) => {
                if self.definitions().items().accepts(&container, item) {
                    Ok(())
                } else {
                    Err(format!("`{container}` doesn't accept `{item}`"))
                }
            }
            None if self.component(world, carrier, "carrier").is_some() => Ok(()),
            None => Err(format!("the entity {carrier:#x} has no carrier component")),
        }
    }

    /// Whether a stack may merge: it has no equipped mark and no changed component other
    /// than its count and `Transform` (ENG-ENT-040).
    fn mergeable(&self, world: &World, id: u64) -> bool {
        let content = self.content_values(id);
        let current: Vec<(String, Value)> = match self.resolve(id) {
            Resolved::Live(e) => world
                .serialize_entity(e)
                .into_iter()
                .map(|(n, v)| (n.to_owned(), v))
                .collect(),
            Resolved::NotLoaded => {
                let x = self.extras.get(&id);
                if x.is_some_and(|x| !x.lost.is_empty()) {
                    return false;
                }
                let mut all = content.clone();
                for (n, v) in x.iter().flat_map(|x| x.components.iter()) {
                    all.retain(|(c, _)| c != n);
                    all.push((n.clone(), v.clone()));
                }
                all
            }
            _ => return false,
        };
        let skip = |n: &str| matches!(n, "stack" | "transform");
        current
            .iter()
            .filter(|(n, _)| !skip(n))
            .all(|(n, v)| n != "equipped" && content.iter().any(|(c, cv)| c == n && cv == v))
            && content
                .iter()
                .filter(|(n, _)| !skip(n))
                .all(|(n, _)| current.iter().any(|(c, _)| c == n))
    }

    /// The live entity of a carrier chain's top, and its transform: the nearest carrier up
    /// the chain that isn't an item, as a drop needs it.
    fn drop_origin(&self, world: &World, id: u64) -> Option<(u64, Transform)> {
        let mut at = self.carrier_of(id)?;
        while self.item_entry(at).is_some() {
            at = self.carrier_of(at)?;
        }
        let t = match self.resolve(at) {
            Resolved::Live(e) => world.get::<Transform>(e).map(|t| *t)?,
            Resolved::NotLoaded => self
                .stored_component(at, "transform")
                .and_then(|v| Transform::from_value(&v))?,
            _ => return None,
        };
        Some((at, t))
    }

    /// Moves a live entity's state into a stored record carried by `carrier`.
    fn store_carried(&mut self, world: &mut World, id: u64, carrier: u64) {
        let Some(e) = self.entities.remove(&id) else {
            return;
        };
        let content = self.content_values(id);
        let components: Vec<(String, Value)> = world
            .serialize_entity(e)
            .into_iter()
            .filter(|(n, v)| *n != "transform" && !content.iter().any(|(c, cv)| c == n && cv == v))
            .map(|(n, v)| (n.to_owned(), v))
            .collect();
        // What it carries goes with it.
        for c in self.carried_items(id) {
            self.store_carried(world, c, id);
        }
        world.despawn(e);
        self.carried.remove(&id);
        self.last_pos.remove(&id);
        self.unlist(id);
        self.states.remove(&id);
        let entry = self.spawned_entries.remove(&id);
        self.extras.insert(
            id,
            StoredExtra {
                components,
                lost: Vec::new(),
                parent: Some(carrier),
                entry,
                carrier: Some(carrier),
            },
        );
    }

    /// Takes an entity out of every holder's list of live entities.
    fn unlist(&mut self, id: u64) {
        for a in self.areas.values_mut() {
            a.live.retain(|l| *l != id);
            a.queue.retain(|l| *l != id);
        }
        self.region_live.retain(|l| *l != id);
    }

    /// Spawns a stored entity carried by a live carrier, with what it carries.
    fn spawn_carried(&mut self, world: &mut World, id: u64, carrier: Entity) -> Entity {
        let e = world.spawn();
        world.insert(e, Persistent(id));
        world.insert(e, Transform::IDENTITY);
        self.states.insert(id, EntityState::Live(e));
        self.entities.insert(id, e);
        self.apply_extra(world, id, e);
        world.attach(e, carrier);
        e
    }

    /// Gives a moved entity a fresh spawned ID: a starting item that leaves its carrier
    /// keeps its state, and its old ID enters the destroyed record (ENG-ENT-041).
    fn renumber(&mut self, world: &mut World, id: u64, new: u64) {
        let entry = self.entry_of(id);
        let content = self.content_values(id);
        match self.resolve(id) {
            Resolved::Live(e) => {
                world.insert(e, Persistent(new));
                self.entities.remove(&id);
                self.entities.insert(new, e);
                self.states.insert(new, EntityState::Live(e));
                if let Some(c) = self.carried.remove(&id) {
                    self.carried.insert(new, c);
                }
                if let Some(entry) = entry {
                    self.spawned_entries.insert(new, entry);
                }
            }
            _ => {
                let mut x = self.extras.remove(&id).unwrap_or_else(|| StoredExtra {
                    carrier: self.content_carrier(id),
                    parent: self.content_carrier(id),
                    ..StoredExtra::default()
                });
                // What content gave it is now its own state.
                for (n, v) in content {
                    if n != "transform" && !x.components.iter().any(|(c, _)| *c == n) {
                        x.components.push((n, v));
                    }
                }
                x.components.sort_by(|a, b| a.0.cmp(&b.0));
                x.entry = entry;
                if let Some(EntityState::Stored { transform, holder }) = self.states.remove(&id) {
                    self.states
                        .insert(new, EntityState::Stored { transform, holder });
                }
                self.extras.insert(new, x);
            }
        }
        // What it carries follows the new ID.
        for c in self.carried_items(id) {
            if let Some(x) = self.extras.get_mut(&c) {
                x.carrier = Some(new);
                x.parent = Some(new);
            }
            if self.carried.get(&c) == Some(&id) {
                self.carried.insert(c, new);
            }
            self.index_carrier(c, Some(new));
        }
        self.index_carrier(id, None);
        self.states.insert(id, EntityState::Destroyed);
    }

    /// Splits `count` off a stack into a new spawned stack that copies every component but
    /// the count and the equipped mark; the rest keeps its ID and mark (ENG-ENT, Items and
    /// stacks). Returns the new stack's ID.
    fn split(&mut self, world: &mut World, id: u64, new: u64, count: u32) -> u64 {
        let have = self.count_of(world, id);
        self.set_count(world, id, have - count);
        let entry = self.entry_of(id);
        let carrier = self.carrier_of(id);
        match self.resolve(id) {
            Resolved::Live(e) => {
                let ne = world.spawn();
                world.insert(ne, Persistent(new));
                for (n, v) in world.serialize_entity(e) {
                    if !matches!(n, "stack" | "equipped")
                        && let Err(err) = world.deserialize_component(ne, n, &v)
                    {
                        log::warn!("{new:#x}: {err}");
                    }
                }
                self.states.insert(new, EntityState::Live(ne));
                self.entities.insert(new, ne);
                if let Some(entry) = entry {
                    self.spawned_entries.insert(new, entry);
                }
                if let Some(c) = carrier {
                    self.carried.insert(new, c);
                    if let Some(&ce) = self.entities.get(&c) {
                        world.attach(ne, ce);
                    }
                }
            }
            _ => {
                let mut x = self.extras.get(&id).cloned().unwrap_or_default();
                for (n, v) in self.content_values(id) {
                    if n != "transform" && !x.components.iter().any(|(c, _)| *c == n) {
                        x.components.push((n, v));
                    }
                }
                x.components
                    .retain(|(n, _)| !matches!(n.as_str(), "stack" | "equipped"));
                x.components.sort_by(|a, b| a.0.cmp(&b.0));
                x.entry = entry;
                x.carrier = carrier;
                x.parent = carrier;
                if let Some(EntityState::Stored { transform, holder }) =
                    self.states.get(&id).cloned()
                {
                    self.states
                        .insert(new, EntityState::Stored { transform, holder });
                }
                self.extras.insert(new, x);
            }
        }
        self.set_count(world, new, count);
        self.index_carrier(new, carrier);
        new
    }

    /// Merges a stack into the matching stacks its carrier already has, up to the stack
    /// limit; the receiving stack keeps its ID, and a moved stack merged whole is
    /// destroyed (ENG-ENT-014). Returns the ID of what is left of the moved stack.
    fn merge(&mut self, world: &mut World, id: u64, carrier: u64) -> Option<u64> {
        let item = self.item_entry(id)?;
        if !self.mergeable(world, id) {
            return Some(id);
        }
        let limit = self.definitions().items().limit(&item);
        let mut left = self.count_of(world, id);
        for other in self.carried_items(carrier) {
            if other == id
                || self.item_entry(other).as_deref() != Some(item.as_str())
                || !self.mergeable(world, other)
            {
                continue;
            }
            let have = self.count_of(world, other);
            let take = left.min(limit.saturating_sub(have));
            if take == 0 {
                continue;
            }
            self.set_count(world, other, have + take);
            left -= take;
            if left == 0 {
                self.destroy(world, id);
                return None;
            }
        }
        self.set_count(world, id, left);
        Some(id)
    }

    /// The transfer operation (ENG-ENT, Transfers): moves up to `count` of a stack to a
    /// carrier, or drops it into the world. It checks the target's `accepts`, splits the
    /// stack if only part moves, gives a starting item that leaves its carrier a fresh ID,
    /// updates who carries it, and merges it into the target's stacks. `ids` issues fresh
    /// spawned IDs. Returns the moved stack's ID, or `None` if it merged away; an error,
    /// changing nothing, if the move can't happen.
    pub fn transfer(
        &mut self,
        world: &mut World,
        ids: &mut dyn FnMut() -> u64,
        stack: u64,
        dest: Dest,
        count: u32,
    ) -> Result<Option<u64>, String> {
        let item = self
            .item_entry(stack)
            .ok_or_else(|| format!("only items can be carried, and {stack:#x} isn't one"))?;
        if !matches!(self.resolve(stack), Resolved::Live(_) | Resolved::NotLoaded) {
            return Err(format!("the stack {stack:#x} is absent"));
        }
        let from = self.carrier_of(stack);
        match dest {
            Dest::Carrier(c) => {
                if c == stack || self.carried_deep(stack).contains(&c) {
                    return Err(format!("{stack:#x} can't go inside itself"));
                }
                self.takes(world, c, &item)?;
                if from == Some(c) {
                    return Ok(Some(stack));
                }
            }
            Dest::Drop if from.is_none() => {
                return Err(format!("{stack:#x} isn't carried, so it can't be dropped"));
            }
            Dest::Drop => {}
        }
        let have = self.count_of(world, stack);
        let n = count.min(have);
        if n == 0 {
            return Err("a transfer of 0 moves nothing".to_owned());
        }
        // The equipped mark of what moves goes; a split leaves it on the rest.
        let mut moved = if n < have {
            self.split(world, stack, ids(), n)
        } else {
            self.clear_mark(world, stack);
            stack
        };
        if crate::state::is_placed(moved) && self.content_carrier(moved).is_some() {
            let new = ids();
            self.renumber(world, moved, new);
            moved = new;
        }
        match dest {
            Dest::Carrier(c) => {
                self.carry_into(world, moved, c);
                Ok(self.merge(world, moved, c))
            }
            Dest::Drop => {
                self.drop_out(world, moved);
                Ok(Some(moved))
            }
        }
    }

    /// Puts an entity in a carrier: live with a live carrier, stored with a stored one.
    fn carry_into(&mut self, world: &mut World, id: u64, carrier: u64) {
        match (self.resolve(id), self.resolve(carrier)) {
            (Resolved::Live(e), Resolved::Live(ce)) => {
                self.unlist(id);
                self.last_pos.remove(&id);
                world.detach(e);
                world.insert(e, Transform::IDENTITY);
                world.attach(e, ce);
                self.carried.insert(id, carrier);
            }
            (Resolved::Live(_), _) => {
                self.store_carried(world, id, carrier);
            }
            (_, Resolved::Live(ce)) => {
                if let Some(x) = self.extras.get_mut(&id) {
                    x.carrier = Some(carrier);
                    x.parent = Some(carrier);
                }
                self.states.remove(&id);
                self.spawn_carried(world, id, ce);
                self.carried.insert(id, carrier);
            }
            _ => {
                if !self.extras.contains_key(&id) {
                    self.extras.insert(id, StoredExtra::default());
                }
                if let Some(x) = self.extras.get_mut(&id) {
                    x.carrier = Some(carrier);
                    x.parent = Some(carrier);
                }
                self.states.remove(&id);
            }
        }
        self.index_carrier(id, Some(carrier));
    }

    /// Drops a carried entity in front of the nearest carrier up its chain that isn't an
    /// item, at that carrier's center height; from a stored carrier, it stays stored with
    /// that carrier's holder (ENG-ENT, Transfers).
    fn drop_out(&mut self, world: &mut World, id: u64) {
        let Some((top, t)) = self.drop_origin(world, id) else {
            log::warn!("{id:#x} has no carrier to drop from");
            return;
        };
        let forward = t.rotation * Vec3::new(0.0, 0.0, -1.0);
        let at = Transform {
            translation: t.translation + forward * DROP_DISTANCE,
            rotation: t.rotation,
            scale: 1.0,
        };
        self.index_carrier(id, None);
        match self.resolve(id) {
            Resolved::Live(e) => {
                self.carried.remove(&id);
                world.detach(e);
                world.insert(e, at);
                world.teleport(e, at);
                self.region_live.push(id);
                self.recheck(world, id, None);
            }
            _ => {
                let holder = match self.states.get(&top) {
                    Some(EntityState::Stored { holder, .. }) => Some(holder.clone()),
                    _ => self.table.placed.get(&top).cloned(),
                };
                if let Some(x) = self.extras.get_mut(&id) {
                    x.carrier = None;
                    x.parent = None;
                }
                if let Some(holder) = holder {
                    self.states.insert(
                        id,
                        EntityState::Stored {
                            transform: at,
                            holder,
                        },
                    );
                }
            }
        }
    }

    /// Gives a carrier `count` of an item entry: first into its matching stacks up to the
    /// stack limit, then as new stacks, at most 1,024 (ENG-ENT-053). Returns the new
    /// stacks' IDs, or an error, changing nothing, for a count below 1 or a carrier that
    /// can't take the item. A count that would need more stacks gives what fits, with a
    /// warning.
    pub fn give(
        &mut self,
        world: &mut World,
        ids: &mut dyn FnMut() -> u64,
        carrier: u64,
        item: &str,
        count: i64,
    ) -> Result<Vec<u64>, String> {
        if count < 1 {
            return Err(format!("giving {count} of `{item}` gives nothing"));
        }
        if self.definitions().items().item(item).is_none() {
            return Err(format!("`{item}` isn't an item entry"));
        }
        self.takes(world, carrier, item)?;
        let limit = i64::from(self.definitions().items().limit(item));
        let mut left = count;
        for other in self.carried_items(carrier) {
            if left == 0 {
                break;
            }
            if self.item_entry(other).as_deref() != Some(item) || !self.mergeable(world, other) {
                continue;
            }
            let have = i64::from(self.count_of(world, other));
            let take = left.min(limit - have).max(0);
            if take > 0 {
                self.set_count(world, other, u32::try_from(have + take).unwrap_or(u32::MAX));
                left -= take;
            }
        }
        let mut made = Vec::new();
        while left > 0 {
            if made.len() >= MAX_STACKS as usize {
                log::warn!(
                    "giving `{item}` stopped at {MAX_STACKS} stacks; {left} more weren't given"
                );
                break;
            }
            let n = left.min(limit);
            left -= n;
            let id = ids();
            let entry = EntryRef {
                kind: ITEM_KIND.to_owned(),
                id: item.to_owned(),
            };
            match self.resolve(carrier) {
                Resolved::Live(ce) => {
                    self.spawned_entries.insert(id, entry);
                    let e = world.spawn();
                    world.insert(e, Persistent(id));
                    world.insert(e, Transform::IDENTITY);
                    self.states.insert(id, EntityState::Live(e));
                    self.entities.insert(id, e);
                    self.apply_content(world, id, e);
                    world.attach(e, ce);
                    self.carried.insert(id, carrier);
                }
                _ => {
                    self.extras.insert(
                        id,
                        StoredExtra {
                            entry: Some(entry),
                            carrier: Some(carrier),
                            parent: Some(carrier),
                            ..StoredExtra::default()
                        },
                    );
                }
            }
            let n = u32::try_from(n).unwrap_or(1);
            if n != 1 {
                self.set_count(world, id, n);
            }
            self.index_carrier(id, Some(carrier));
            made.push(id);
        }
        Ok(made)
    }

    /// A carrier's stacks of an item entry in the order removal and moves take them: the
    /// top level before container items, unequipped stacks before equipped ones, then
    /// ascending persistent ID (ENG-ENT-054).
    pub fn stacks_in_order(&self, world: &World, carrier: u64, item: &str) -> Vec<u64> {
        let of = |list: Vec<u64>| -> Vec<u64> {
            let mine: Vec<u64> = list
                .into_iter()
                .filter(|id| self.item_entry(*id).as_deref() == Some(item))
                .collect();
            let (equipped, plain): (Vec<u64>, Vec<u64>) = mine
                .into_iter()
                .partition(|id| self.equipped_slot(world, *id).is_some());
            plain.into_iter().chain(equipped).collect()
        };
        let top = self.carried_items(carrier);
        let mut out = of(top.clone());
        for container in top {
            out.extend(of(self.carried_items(container)));
        }
        out
    }

    /// Removes up to `count` of an item entry from a carrier, at any level, in the fixed
    /// order; fewer is not an error. Returns how many it removed, or an error, changing
    /// nothing, for a count below 1.
    pub fn take(
        &mut self,
        world: &mut World,
        carrier: u64,
        item: &str,
        count: i64,
    ) -> Result<u32, String> {
        if count < 1 {
            return Err(format!("taking {count} of `{item}` takes nothing"));
        }
        let mut left = u32::try_from(count).unwrap_or(u32::MAX);
        let mut taken = 0;
        for stack in self.stacks_in_order(world, carrier, item) {
            if left == 0 {
                break;
            }
            let have = self.count_of(world, stack);
            let n = left.min(have);
            if n == have {
                self.destroy(world, stack);
            } else {
                self.set_count(world, stack, have - n);
            }
            left -= n;
            taken += n;
        }
        Ok(taken)
    }

    /// Transfers up to `count` of an item entry from one carrier to another, in the fixed
    /// order. Returns how many moved, or an error, changing nothing, for a count below 1 or
    /// a target that can't take the item.
    pub fn move_items(
        &mut self,
        world: &mut World,
        ids: &mut dyn FnMut() -> u64,
        from: u64,
        to: u64,
        item: &str,
        count: i64,
    ) -> Result<u32, String> {
        if count < 1 {
            return Err(format!("moving {count} of `{item}` moves nothing"));
        }
        self.takes(world, to, item)?;
        let mut left = u32::try_from(count).unwrap_or(u32::MAX);
        let mut moved = 0;
        for stack in self.stacks_in_order(world, from, item) {
            if left == 0 {
                break;
            }
            let n = left.min(self.count_of(world, stack));
            self.transfer(world, ids, stack, Dest::Carrier(to), n)?;
            left -= n;
            moved += n;
        }
        Ok(moved)
    }

    /// Destroys a persistent entity, and what it carries, down the chain (ENG-ENT-025): each
    /// is despawned if live, and in the destroyed record for good.
    pub fn destroy(&mut self, world: &mut World, id: u64) {
        for c in self.carried_items(id) {
            self.destroy(world, c);
        }
        // An equipped item destroyed changes its mark.
        if let Some(slot) = self.equipped_slot(world, id) {
            world.send_event(crate::equipment::EquipChanged {
                item: id,
                carrier: self.carrier_of(id),
                slot,
                equipped: false,
            });
        }
        self.extras.remove(&id);
        self.spawned_entries.remove(&id);
        self.carried.remove(&id);
        self.index_carrier(id, None);
        self.carried_index.remove(&id);
        if let Some(e) = self.entities.remove(&id) {
            world.despawn(e);
        }
        self.unlist(id);
        self.states.insert(id, EntityState::Destroyed);
    }
}

#[cfg(test)]
mod tests;
