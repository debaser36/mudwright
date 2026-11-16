//! Hot reload of what is cooked from routines (ENG-SIM, Saves and hot reload): the routine
//! table, the routes, and the areas' visitor and asset lists.

use mudwright_ecs::{Entity, World};

use crate::area::AreaTable;
use crate::npc::{Npc, RoutineState};
use crate::stream::Streaming;

impl Streaming {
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
