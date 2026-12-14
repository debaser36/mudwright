//! Hot reload of what is cooked from place and region entries: the routine table, the
//! routes, and the areas' visitor and asset lists (ENG-SIM, Saves and hot reload), and the
//! rest of the area table (ENG-WORLD, Hot reload).

use std::collections::BTreeSet;
use std::sync::Arc;

use mudwright_ecs::{Entity, World};

use crate::area::AreaTable;
use crate::npc::{Npc, RoutineState};
use crate::stream::Streaming;

impl Streaming {
    /// Applies the active region's rebuilt area table, as hot reload delivers it, before
    /// the changed place entries are applied with [`Streaming::reload_place`]: a removed
    /// area's entities go and it unloads, a new one joins the load set if `active` names
    /// it, and everything else the table holds is replaced, the routines as
    /// [`Streaming::reload_routines`] does. An area that stays keeps its activity until the
    /// next check of the conditions. Returns the warnings.
    pub fn reload_table(
        &mut self,
        world: &mut World,
        table: &AreaTable,
        active: &BTreeSet<String>,
    ) -> Vec<String> {
        let removed: Vec<String> = self
            .table
            .areas
            .keys()
            .filter(|id| !table.areas.contains_key(*id))
            .cloned()
            .collect();
        let mut warnings = Vec::new();
        for id in removed {
            warnings.extend(self.remove_place(world, &id));
        }
        self.reload_routines(world, table);
        for (id, info) in &table.areas {
            if !self.table.areas.contains_key(id) {
                self.table.areas.insert(id.clone(), info.clone());
                if active.contains(id) {
                    self.activate(id);
                }
            }
        }
        self.table.transitions.clone_from(&table.transitions);
        self.table.placed.clone_from(&table.placed);
        self.table.named = Arc::clone(&table.named);
        self.table.view_distance = table.view_distance;
        self.table.reverb = table.reverb;
        self.table.route_graph.clone_from(&table.route_graph);
        self.table_changed();
        warnings
    }

    /// Applies the active region's area table with its routine table, routes, visitor
    /// lists, and asset lists rebuilt, as hot reload delivers them after a batch changes a
    /// routine, a `roles` field, or a marker. A live NPC whose routine table entry changed
    /// rechecks its plan; one that gained a routine starts following it, and one that lost
    /// it stops. Unloaded NPCs follow the new table at their next derivation, and a new
    /// visitor of a loaded area is listed for the rolling check.
    pub fn reload_routines(&mut self, world: &mut World, table: &AreaTable) {
        let old = std::mem::replace(&mut self.table.sim, table.sim.clone());
        for (id, info) in &mut self.table.areas {
            if let Some(new) = table.areas.get(id) {
                info.visitors.clone_from(&new.visitors);
                info.assets.clone_from(&new.assets);
            }
        }
        let mut live: Vec<(u64, Entity)> = self.entities.iter().map(|(id, e)| (*id, *e)).collect();
        live.sort_unstable();
        for (id, e) in live {
            if !world.has::<Npc>(e) {
                continue;
            }
            match (old.npcs.get(&id), self.table.sim.npcs.get(&id)) {
                (_, None) => {
                    world.remove::<RoutineState>(e);
                }
                (None, Some(_)) => {
                    world.insert(e, RoutineState::default());
                }
                (Some(was), Some(now)) if was != now => {
                    if let Some(mut state) = world.get_mut::<RoutineState>(e) {
                        state.recheck = true;
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests;
