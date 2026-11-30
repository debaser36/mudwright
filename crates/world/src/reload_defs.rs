//! Hot reload of defining entries (ENG-ENT, Hot reload and removed content): a changed
//! definition applies to every entity spawned from it, live or stored, per component, and
//! a changed `items` list works by item entry ID.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mudwright_core::serial::{Serial, Value};
use mudwright_ecs::World;

use crate::define::Definitions;
use crate::npc::RoutineState;
use crate::routine::Routine;
use crate::stream::{EntityState, Streaming};

impl Streaming {
    /// Applies changed definitions, as hot reload delivers them. Live entities take each
    /// component whose definition changed, unless the game changed it; stored and pristine
    /// ones read the new definitions through content. Loaded placed carriers gain the
    /// starting stacks of new rows, lose the pristine ones of removed rows, and pristine
    /// stacks take a changed count. An equipped mark whose slot is gone, or that its item no
    /// longer fits, is removed with a warning and no event (ENG-ENT-057). Returns the
    /// warnings.
    pub fn reload_definitions(&mut self, world: &mut World, new: Arc<Definitions>) -> Vec<String> {
        let mut warnings = Vec::new();
        // Before the swap: each live entity's content under the old definitions, and
        // whether it still matches it.
        let live: Vec<(u64, mudwright_ecs::Entity)> =
            self.entities.iter().map(|(id, e)| (*id, *e)).collect();
        let old_content: BTreeMap<u64, Vec<(String, Value)>> = live
            .iter()
            .map(|(id, _)| (*id, self.content_values(*id)))
            .collect();
        let pristine: BTreeSet<u64> = live
            .iter()
            .filter(|(id, e)| {
                self.content_carrier(*id).is_some()
                    && self.carrier_of(*id) == self.content_carrier(*id)
                    && world.serialize_entity(*e).iter().all(|(n, v)| {
                        *n == "transform" || old_content[id].iter().any(|(c, cv)| c == n && cv == v)
                    })
            })
            .map(|(id, _)| *id)
            .collect();
        // Each live routine NPC's routine before the swap: one whose routine changed
        // rechecks its plan (ENG-SIM, Saves and hot reload).
        type Was = (mudwright_ecs::Entity, String, Option<Arc<Routine>>);
        let routines: Vec<Was> = live
            .iter()
            .filter(|(_, e)| world.has::<RoutineState>(*e))
            .filter_map(|(id, e)| {
                let character = self.table.sim.npcs.get(id)?.character.clone();
                let was = self.definitions().routine(&character).cloned();
                Some((*e, character, was))
            })
            .collect();
        let effects: BTreeMap<String, Arc<crate::animation::VisualEffect>> = self
            .definitions()
            .visual_effects()
            .map(|(id, e)| (id.to_owned(), Arc::clone(e)))
            .collect();
        self.set_definitions(new);
        // A changed visual effect restarts its running instances (ENG-ANIM, Streaming, hot
        // reload, and failures).
        if let Some(mut fx) = world.try_resource_mut::<crate::animation::VisualEffects>() {
            for (id, def) in self.definitions().visual_effects() {
                if effects.get(id).is_some_and(|was| was != def) {
                    fx.restart(id, def);
                }
            }
        }
        for (e, character, was) in routines {
            if self.definitions().routine(&character) != was.as_ref()
                && let Some(mut state) = world.get_mut::<RoutineState>(e)
            {
                state.recheck = true;
            }
        }
        // Components, per component.
        for (id, e) in &live {
            let new_content = self.content_values(*id);
            let old = &old_content[id];
            let names: BTreeSet<&String> = old
                .iter()
                .chain(new_content.iter())
                .map(|(n, _)| n)
                .collect();
            let current = world.serialize_entity(*e);
            for name in names {
                if name == "transform" {
                    continue;
                }
                let was = old.iter().find(|(n, _)| n == name).map(|(_, v)| v);
                let now = new_content.iter().find(|(n, _)| n == name).map(|(_, v)| v);
                if was == now {
                    continue;
                }
                let have = current.iter().find(|(n, _)| *n == name).map(|(_, v)| v);
                // The game changed it: it keeps its value.
                if have != was {
                    continue;
                }
                match now {
                    Some(v) => {
                        if let Err(err) = world.deserialize_component(*e, name, v) {
                            warnings.push(format!("{id:#x}: {err}"));
                        }
                    }
                    None => world.remove_component_named(*e, name),
                }
            }
        }
        // Starting items of loaded placed carriers, by item entry ID.
        let areas: Vec<String> = self.areas.keys().cloned().collect();
        for area in areas {
            let Some(mut a) = self.areas.remove(&area) else {
                continue;
            };
            for p in &mut a.placed {
                let mut rows: Vec<crate::items::Row> = p
                    .defines
                    .as_deref()
                    .map(|d| self.definitions().items().rows_of(d).to_vec())
                    .unwrap_or_default();
                rows.extend(p.rows.iter().cloned());
                let stacks = self.definitions().items().stacks(&p.key, &rows);
                let old_ids: BTreeSet<u64> = p.items.iter().map(|s| s.id).collect();
                let new_ids: BTreeSet<u64> = stacks.iter().map(|s| s.id).collect();
                // A removed row's pristine starting item despawns.
                for gone in old_ids.difference(&new_ids) {
                    if pristine.contains(gone)
                        && let Some(e) = self.entities.remove(gone)
                    {
                        world.despawn(e);
                        self.carried.remove(gone);
                        self.states.remove(gone);
                        self.starting.remove(gone);
                    }
                }
                p.items = stacks;
            }
            let placed = a.placed.clone();
            self.cache_placed(&area, placed.clone());
            self.note_starting(&placed);
            for p in &placed {
                if let Some(&ce) = self.entities.get(&p.id) {
                    // A changed count reaches a pristine stack with its carrier.
                    for st in &p.items {
                        if pristine.contains(&st.id)
                            && let Some(&e) = self.entities.get(&st.id)
                            && let Err(err) = world.deserialize_component(
                                e,
                                "stack",
                                &crate::items::Stack { count: st.count }.to_value(),
                            )
                        {
                            warnings.push(format!("{:#x}: {err}", st.id));
                        }
                    }
                    // A new row's starting item spawns.
                    self.spawn_starting(world, p.id, ce, &p.items);
                }
            }
            self.areas.insert(area, a);
        }
        // Equipped marks that no longer fit.
        for (id, e) in &live {
            if !self.entities.contains_key(id) {
                continue;
            }
            let Some(slot) = self.equipped_slot(world, *id) else {
                continue;
            };
            let item = self.item_entry(*id).unwrap_or_default();
            if !self.definitions().fits(&item, &slot) {
                world.remove_component_named(*e, "equipped");
                warnings.push(format!(
                    "the item `{item}` ({id:#x}) is no longer equipped: the slot `{slot}` is gone or no longer fits it"
                ));
                warnings.extend(self.unwield_unequipped(world, *id));
            }
        }
        let stored: Vec<u64> = self
            .extras
            .iter()
            .filter(|(_, x)| x.components.iter().any(|(n, _)| n == "equipped"))
            .map(|(id, _)| *id)
            .collect();
        for id in stored {
            if matches!(self.states.get(&id), Some(EntityState::Live(_))) {
                continue;
            }
            let Some(slot) = self.equipped_slot(world, id) else {
                continue;
            };
            let item = self.item_entry(id).unwrap_or_default();
            if !self.definitions().fits(&item, &slot) {
                if let Some(x) = self.extras.get_mut(&id) {
                    x.components.retain(|(n, _)| n != "equipped");
                }
                warnings.push(format!(
                    "the item `{item}` ({id:#x}) is no longer equipped: the slot `{slot}` is gone or no longer fits it"
                ));
                warnings.extend(self.unwield_unequipped(world, id));
            }
        }
        for w in &warnings {
            log::warn!("{w}");
        }
        warnings
    }
}

#[cfg(test)]
mod tests;
