//! Navmesh tiles in the world layer (ENG-PHYS, Navmesh tiles): frame step 2 hands the physics
//! crate's tiles the navigation invokers, which are the player and every fully simulated NPC,
//! and the tiles under areas whose scenery or entities are still going in, which are pending.

use std::collections::BTreeSet;

use mudwright_core::WorkerPool;
use mudwright_core::math::Vec3;
use mudwright_ecs::{Transform, With, World};
use mudwright_physics::{Invoker, NAV_SLICE, NavAgent, TileCoord};

use super::{CharacterDefaults, Physics, Player};
use crate::npc::{FullySimulated, SimSettings};
use crate::stream::{AreaStage, Slice, Streaming};

/// How far the navigation radius reaches beyond the full-simulation radius, in meters.
pub const NAVIGATION_RADIUS_BEYOND_FULL: f32 = 20.0;

/// Frame step 2's navigation work, after spawning: tiles whose static collision changed are
/// built again, tiles the invokers want are built by jobs on `pool`, and finished ones go
/// into the navmesh. In Play's slice, gathering and adding stop once the navigation share is
/// spent. Without physics there is nothing to do.
pub fn step_navigation<C: 'static>(
    world: &mut World,
    streaming: &Streaming,
    pool: &mut WorkerPool<C>,
    slice: Slice,
) {
    if world.try_resource::<Physics>().is_none() {
        return;
    }
    let invokers = invokers(world);
    let pending = pending_tiles(world, streaming);
    let agent = world
        .try_resource::<CharacterDefaults>()
        .map_or_else(NavAgent::default, |d| NavAgent::of(&d.0));
    let budget = match slice {
        Slice::Budget(_) => Some(NAV_SLICE),
        Slice::Unlimited => None,
    };
    let Some(mut guard) = world.try_resource_mut::<Physics>() else {
        return;
    };
    let p = &mut *guard;
    p.nav.set_agent(agent);
    p.nav
        .update(&mut p.world, &invokers, &pending, pool, budget);
}

/// The player, and every fully simulated NPC: one within the full-simulation radius plus the
/// selection margin of the player wants the tiles within the navigation radius, one farther
/// away, such as an engaged NPC, only its own tile and the 8 around it.
fn invokers(world: &World) -> Vec<Invoker> {
    let settings = world
        .try_resource::<SimSettings>()
        .map(|s| *s)
        .unwrap_or_default();
    let radius = settings.radius + NAVIGATION_RADIUS_BEYOND_FULL;
    let player: Option<Vec3> = world
        .query::<(&Transform, With<Player>)>()
        .map(|(t, _)| t.translation)
        .next();
    let near = |position| Invoker::Near { position, radius };
    let mut invokers: Vec<Invoker> = player.map(near).into_iter().collect();
    let npcs = world
        .query::<(&Transform, With<FullySimulated>)>()
        .map(|(t, _)| t.translation);
    for position in npcs {
        let far = player.is_some_and(|p| p.distance(position) > settings.radius + settings.margin);
        invokers.push(if far {
            Invoker::Far(position)
        } else {
            near(position)
        });
    }
    invokers
}

/// The tiles under areas that are spawning, or whose replaced scenery is going in.
fn pending_tiles(world: &World, streaming: &Streaming) -> BTreeSet<TileCoord> {
    let inserting: BTreeSet<String> = world
        .try_resource::<Physics>()
        .map(|p| p.scenery.inserting().map(str::to_owned).collect())
        .unwrap_or_default();
    streaming
        .table()
        .areas
        .values()
        .filter(|a| {
            streaming.stage(&a.id) == Some(AreaStage::Spawning) || inserting.contains(&a.id)
        })
        .filter_map(|a| a.bounds)
        .flat_map(|b| TileCoord::under(b.min, b.max))
        .collect()
}

#[cfg(test)]
mod tests;
