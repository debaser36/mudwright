//! Navigation in the world layer (ENG-PHYS, Navmesh tiles and Local avoidance): frame step 2
//! hands the physics crate's tiles the navigation invokers, which are the player and every
//! fully simulated NPC, and the tiles under areas whose scenery or entities are still going
//! in, which are pending. P2 hands the crowd each NPC's navigation target, lets NPCs pass
//! doors, runs the crossings of navigation links, and writes the velocity the crowd steers
//! by to the NPC's movement intent.

use std::collections::BTreeSet;
use std::time::Instant;

use mudwright_core::WorkerPool;
use mudwright_core::math::Vec3;
use mudwright_ecs::{Context, Entity, Transform, With, World};
use mudwright_physics::{
    CharacterSettings, Invoker, MovementIntent, NAV_SLICE, NavAgent, NavState, TileCoord,
};

use super::{CharacterDefaults, Physics, Player};
use crate::nav_link::{CrossingLink, LinkCrossed};
use crate::npc::{Engaged, FullySimulated, SimSettings};
use crate::stream::{AreaStage, Slice, Streaming};

/// P2: queued paths are planned, and the crowd steers every NPC with a navigation target,
/// writing its movement intent.
pub const NAVIGATION: &str = "physics_navigation";

/// An NPC's navigation target: where the crowd walks it (ENG-PHYS, Local avoidance). The
/// player's is ignored. AI that sets the intent itself removes it. Transient: a save holds no
/// paths (ENG-PHYS, Determinism and saves).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NavTarget(pub Vec3);

impl Physics {
    /// Where an NPC with a navigation target stands with it; `None` without one.
    pub fn nav_state(&self, entity: Entity) -> Option<NavState> {
        self.world.nav_state(self.capsule(entity)?)
    }

    /// Whether the crowd has an NPC at its navigation target `target`.
    pub(crate) fn arrived_at(&self, entity: Entity, target: Vec3) -> bool {
        self.capsule(entity).is_some_and(|b| {
            self.world.nav_target(b) == Some(target)
                && self.world.nav_state(b) == Some(NavState::Arrived)
        })
    }
}

/// P2, Navigation: crossings of navigation links that are done end; the crowd gets each
/// character's navigation target and whether it is the player or an engaged NPC, which are
/// never asked to step aside; it plans and steers, and its velocity becomes the movement
/// intent of each NPC it steers, stepping aside included. An NPC it hands to a link crosses
/// it by the movement of the link's kind instead.
pub(super) fn navigate(world: &mut World, cx: &mut Context<'_>) {
    let start = Instant::now();
    let crossed: Vec<LinkCrossed> = cx.read_events(world).iter().copied().collect();
    let walking_speed = world
        .try_resource::<CharacterDefaults>()
        .map_or(CharacterSettings::default().walking_speed, |d| {
            d.0.walking_speed
        });
    let Some(mut guard) = world.try_resource_mut::<Physics>() else {
        return;
    };
    let p = &mut *guard;
    let ended = crate::nav_link::end_crossings(p, &crossed);
    for (&e, c) in &p.characters {
        let target = world
            .get::<NavTarget>(e)
            .filter(|_| !world.has::<Player>(e))
            .map(|t| t.0);
        p.world.set_nav_target(c.body, target);
        let fixed = world.has::<Player>(e) || world.has::<Engaged>(e);
        p.world.set_nav_fixed(c.body, fixed);
    }
    p.world.navigate();
    let crossing = crate::nav_link::run_crossings(p, walking_speed);
    let mut steered: Vec<(Entity, Vec3)> = p
        .characters
        .iter()
        .filter_map(|(&e, c)| Some((e, p.world.nav_velocity(c.body)?)))
        .collect();
    // The budget counts path planning with NPC door use, and the rest of P2 as the crowd's.
    let doors = Instant::now();
    crate::door::pass_doors(world, p, &mut steered);
    let paths = p.world.nav_planning_time() + doors.elapsed();
    p.times.paths += paths;
    drop(guard);
    for e in ended {
        if world.has::<CrossingLink>(e) {
            world.remove::<CrossingLink>(e);
        }
    }
    for (e, c) in crossing.started {
        world.insert(e, c);
    }
    for (e, intent) in crossing.intents {
        world.insert(e, intent);
    }
    for (e, velocity) in steered {
        if let Some(mut intent) = world.get_mut::<MovementIntent>(e) {
            intent.velocity = velocity;
            continue;
        }
        let intent = MovementIntent {
            velocity,
            ..MovementIntent::default()
        };
        world.insert(e, intent);
    }
    if let Some(mut p) = world.try_resource_mut::<Physics>() {
        p.times.crowd += start.elapsed().saturating_sub(paths);
    }
}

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
