//! Stuck characters (ENG-PHYS, Overlap and push-out): a capsule still in an overlap after
//! [`mudwright_physics::STUCK_AFTER`] moves to the nearest navmesh point within
//! [`RESCUE_REACH`] where it fits, with the teleported mark. Where there is none, the player returns to
//! their last safe position, which the session keeps, an NPC with a routine goes to its
//! derived position, and any other NPC stays where it is.

use mudwright_core::math::Vec3;
use mudwright_ecs::{Entity, World};
use mudwright_physics::{BodyId, RESCUE_REACH};

use super::{Physics, Player, pose_of};
use crate::stream::{Persistent, Streaming};

/// Set when the player's capsule couldn't get free of an overlap and no navmesh point is
/// within reach: the session's post-tick returns the player to their last safe position
/// (ENG-WORLD, Leaving the bound) and clears it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlayerStuck(pub bool);

/// Moves the characters physics reported stuck in this tick's P3.
pub(super) fn rescue(world: &mut World, stuck: Vec<BodyId>) {
    if stuck.is_empty() {
        return;
    }
    let found: Vec<(Entity, BodyId, Option<Vec3>)> = {
        let Some(mut guard) = world.try_resource_mut::<Physics>() else {
            return;
        };
        let p = &mut *guard;
        stuck
            .into_iter()
            .filter_map(|body| Some((p.entity_of(body)?, body, p.world.rescue_point(body))))
            .collect()
    };
    for (e, body, point) in found {
        let player = world.has::<Player>(e);
        let id = world.get::<Persistent>(e).map(|p| p.0);
        let who = match id {
            _ if player => "the player".to_owned(),
            Some(id) => format!("the NPC {id:#x}"),
            None => format!("the character {e:?}"),
        };
        let stuck = format!("{who} couldn't get free of an overlap within 2 s");
        if let Some(q) = point {
            teleport(world, e, body, q);
            log::warn!("{stuck} and moves to the nearest navmesh point {}", at(q));
        } else if player {
            // The session holds the last safe position, and warns as it returns them.
            if let Some(mut s) = world.try_resource_mut::<PlayerStuck>() {
                s.0 = true;
            }
        } else if let Some(q) = id.and_then(|id| derived(world, id)) {
            teleport(world, e, body, q);
            log::warn!(
                "{stuck} and, with no navmesh within {RESCUE_REACH} m, moves to its routine's position {}",
                at(q)
            );
        } else {
            log::warn!("{stuck} and stays where it is: no navmesh is within {RESCUE_REACH} m");
        }
    }
}

fn at(p: Vec3) -> String {
    format!("({:.1}, {:.1}, {:.1})", p.x, p.y, p.z)
}

/// The derived position of a live NPC with a routine, if the streaming state is lent.
fn derived(world: &World, id: u64) -> Option<Vec3> {
    let s = world.try_resource::<Streaming>()?;
    crate::npc::derive_any(world, &s, id).map(|d| d.position)
}

/// Teleports the character and its capsule to `to`, so P6 finds the capsule where the
/// transform is.
fn teleport(world: &mut World, e: Entity, body: BodyId, to: Vec3) {
    let Some(mut t) = world.get::<mudwright_ecs::Transform>(e).map(|t| *t) else {
        return;
    };
    t.translation = to;
    world.teleport(e, t);
    if let Some(mut guard) = world.try_resource_mut::<Physics>() {
        let p = &mut *guard;
        p.world.set_pose(body, pose_of(&t));
        if let Some(c) = p.characters.get_mut(&e) {
            c.written = t;
        }
    }
}
