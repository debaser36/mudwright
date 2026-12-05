//! Hostility and perception (ENG-CMB, Hostility; Perception): the game's hostility and sight
//! checks, noise events, and what each fully simulated NPC sees and hears in a tick.

use mudwright_core::math::Vec3;
use mudwright_ecs::{Context, Entity, Transform, World};

use super::CombatSettings;
use super::attack::{HitEvent, HitTarget, blocked, horizontal};
use crate::define::CHARACTER_KIND;
use crate::npc::{FullySimulated, Inert, Npc};
use crate::physics::Physics;
use crate::stream::{Persistent, Resolved, Streaming};

/// Each NPC checks sight every this many ticks, staggered by persistent ID.
pub const SIGHT_INTERVAL: u64 = 4;
/// The height of the eyes on the capsule's axis, as a fraction of its height.
pub const EYE_HEIGHT: f32 = 0.9;

/// A check over two entities by persistent ID, such as whether the first is hostile to the
/// second.
pub type PairFn = dyn Fn(&World, u64, u64) -> bool;

/// The game's hostility check, as a world resource: whether the first entity is hostile to the
/// second. Without it nothing is hostile.
pub struct HostilityCheck(pub Box<PairFn>);

/// A game's sight check, as a world resource: whether the NPC sees the entity. It replaces the
/// engine's sight test (distance, view cone, and line of sight) for every candidate.
pub struct SightCheck(pub Box<PairFn>);

/// Whether `from` is hostile to `to`, by the game's hostility check.
pub fn hostile(world: &World, from: u64, to: u64) -> bool {
    world
        .try_resource::<HostilityCheck>()
        .is_some_and(|check| (check.0)(world, from, to))
}

/// A noise: every perceiving NPC within its radius of its point hears it, without a line of
/// sight.
#[derive(Clone, Debug, PartialEq)]
pub struct NoiseEvent {
    /// Where it sounds, in region space.
    pub point: Vec3,
    /// How far it carries, in meters.
    pub radius: f32,
    /// The entity that caused it, by persistent ID.
    pub cause: u64,
}

/// Sends a noise event (ENG-CMB, Rust API).
pub fn send_noise(world: &World, point: Vec3, radius: f32, cause: u64) {
    world.send_event(NoiseEvent {
        point,
        radius,
        cause,
    });
}

/// What a fully simulated NPC perceived in this tick (ENG-CMB, Rust API); transient.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Perceived {
    /// Whether it checked sight in this tick.
    pub checked: bool,
    /// The entities it saw, by persistent ID, with their positions; an attacker that hit it
    /// in this tick counts as seen.
    pub seen: Vec<(u64, Vec3)>,
    /// The noises it heard.
    pub heard: Vec<NoiseEvent>,
}

/// The NPCs combat AI runs for, by persistent ID: fully simulated and not inert.
pub(super) fn perceivers(world: &World) -> Vec<(u64, Entity)> {
    let mut out: Vec<(u64, Entity)> = world
        .query::<(Entity, &Persistent, &Npc, &FullySimulated)>()
        .filter(|(e, ..)| !world.has::<Inert>(*e))
        .map(|(e, p, ..)| (p.0, e))
        .collect();
    out.sort_unstable();
    out
}

/// A character with a capsule, which perception can see.
struct Seeable {
    id: u64,
    e: Entity,
    /// Its position.
    at: Vec3,
    /// Its capsule's center.
    center: Vec3,
    /// Its eyes.
    eyes: Vec3,
    /// Its horizontal facing.
    facing: Vec3,
}

fn seeable(world: &World, physics: &Physics) -> Vec<Seeable> {
    world
        .query::<(Entity, &Persistent, &Transform)>()
        .filter_map(|(e, p, t)| {
            let body = physics.capsule(e)?;
            let feet = physics.world.pose(body)?.position;
            let (_, height) = physics.world.capsule_size(body)?;
            Some(Seeable {
                id: p.0,
                e,
                at: t.translation,
                center: feet + Vec3::Y * (height * 0.5),
                eyes: feet + Vec3::Y * (height * EYE_HEIGHT),
                facing: horizontal(t.rotation * Vec3::NEG_Z).unwrap_or(Vec3::NEG_Z),
            })
        })
        .collect()
}

/// An NPC's sight distance and the cosine of half its view cone, from its character entry or
/// the game's defaults.
fn sight_of(world: &World, id: u64) -> (f32, f32) {
    let settings = world.try_resource::<CombatSettings>();
    let (mut distance, mut cone) = settings
        .as_deref()
        .map_or((40.0, 120.0), |s| (s.sight_distance, s.view_cone));
    if let Some(s) = world.try_resource::<Streaming>()
        && let Some(entry) = s.entry_of(id).filter(|e| e.kind == CHARACTER_KIND)
        && let Some(f) = s.definitions().combat().fighter(&entry.id)
    {
        distance = f.sight_distance.unwrap_or(distance);
        cone = f.view_cone.unwrap_or(cone);
    }
    (distance, (cone * 0.5).to_radians().cos())
}

/// The engine's sight test: within the sight distance and view cone, and a ray from the eyes
/// to the capsule center that the world doesn't block.
fn sees(
    physics: &Physics,
    me: &Seeable,
    other: &Seeable,
    (distance, cos_half): (f32, f32),
) -> bool {
    let to = other.center - me.eyes;
    if to.length() > distance {
        return false;
    }
    let in_cone = horizontal(to).is_none_or(|d| d.dot(me.facing) >= cos_half - 1.0e-6);
    in_cone && !blocked(physics, me.eyes, other.center)
}

/// Fills each perceiving NPC's [`Perceived`]: sight every [`SIGHT_INTERVAL`] ticks, the
/// attackers that hit it, and the noises sent since the last run, so in this tick and the
/// last (ENG-CMB, Perception). Returns how many NPCs it perceived for.
pub(super) fn perceive(world: &mut World, cx: &mut Context<'_>) -> usize {
    let noises: Vec<NoiseEvent> = cx.read_events(world).iter().cloned().collect();
    let hits: Vec<(u64, u64)> = cx
        .read_events::<HitEvent>(world)
        .iter()
        .filter_map(|h| match h.target {
            HitTarget::Entity(target) => Some((target, h.attacker)),
            _ => None,
        })
        .collect();
    let npcs = perceivers(world);
    let stale: Vec<Entity> = world
        .query::<(Entity, &Perceived)>()
        .map(|(e, _)| e)
        .filter(|e| !npcs.iter().any(|(_, n)| n == e))
        .collect();
    for e in stale {
        world.remove::<Perceived>(e);
    }
    let tick = world.tick();
    let mut out = Vec::new();
    {
        let Some(physics) = world.try_resource::<Physics>() else {
            return 0;
        };
        let bodies = seeable(world, &physics);
        let game_sight = world.try_resource::<SightCheck>();
        for (id, e) in npcs {
            let Some(me) = bodies.iter().find(|b| b.e == e) else {
                continue;
            };
            let mut p = Perceived {
                checked: tick.wrapping_add(id).is_multiple_of(SIGHT_INTERVAL),
                ..Perceived::default()
            };
            if p.checked {
                let sight = sight_of(world, id);
                for other in bodies.iter().filter(|b| b.e != e) {
                    let seen = match &game_sight {
                        Some(check) => (check.0)(world, id, other.id),
                        None => sees(&physics, me, other, sight),
                    };
                    if seen {
                        p.seen.push((other.id, other.at));
                    }
                }
            }
            for &(_, attacker) in hits.iter().filter(|(target, _)| *target == id) {
                if p.seen.iter().any(|(s, _)| *s == attacker) {
                    continue;
                }
                if let Some(at) = position(world, attacker) {
                    p.seen.push((attacker, at));
                }
            }
            p.heard = noises
                .iter()
                .filter(|n| n.cause != id && n.point.distance(me.at) <= n.radius)
                .cloned()
                .collect();
            out.push((e, p));
        }
    }
    let perceived = out.len();
    for (e, p) in out {
        world.insert(e, p);
    }
    perceived
}

/// The live entity with persistent ID `id`.
pub(super) fn live(world: &World, id: u64) -> Option<Entity> {
    match world.try_resource::<Streaming>()?.resolve(id) {
        Resolved::Live(e) => Some(e),
        _ => None,
    }
}

/// A live entity's position.
pub(super) fn position(world: &World, id: u64) -> Option<Vec3> {
    let e = live(world, id)?;
    world.get::<Transform>(e).map(|t| t.translation)
}

#[cfg(test)]
#[path = "perception_tests.rs"]
mod tests;
