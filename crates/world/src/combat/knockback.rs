//! Knockback (ENG-CMB, Knockback): an external velocity on a character's movement intent that
//! decays linearly to zero, so the character controller moves the character as usual. A
//! knockback on an NPC on the reduced update waits for it to enter full simulation (ENG-CMB,
//! Hit targets).

use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{Entity, Transform, World};
use mudwright_physics::MovementIntent;

use super::attack::tick_length;
use crate::npc::{FullySimulated, Npc};

/// How long a knockback's velocity takes to decay to zero, in seconds.
pub const KNOCKBACK_TIME: f32 = 0.3;
/// How many ticks a knockback on an NPC on the reduced update waits for full simulation
/// before it is dropped.
pub const KNOCKBACK_HOLD: u32 = 2;

/// A knockback in progress, or held for an NPC on the reduced update. Transient (ENG-CMB,
/// Determinism and saves).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Knockback {
    /// Its starting velocity, horizontal, in m/s.
    pub velocity: Vec3,
    /// The ticks it has moved the character.
    pub ticks: u32,
    /// The ticks it has waited for full simulation.
    pub held: u32,
}

/// Knocks `entity` back at the horizontal part of `velocity`, replacing a knockback still
/// running (ENG-CMB, Knockback). The engine never calls it on its own.
pub fn knockback(world: &mut World, entity: Entity, velocity: Vec3) {
    let velocity = Vec3::new(velocity.x, 0.0, velocity.z);
    world.insert(
        entity,
        Knockback {
            velocity,
            ticks: 0,
            held: 0,
        },
    );
}

/// The velocity of a knockback of `speed` on `entity`, away from `from` horizontally; straight
/// back from its facing where the two stand on one vertical line.
pub fn knockback_away(world: &World, entity: Entity, from: Vec3, speed: f32) -> Vec3 {
    let (at, facing) = world
        .get::<Transform>(entity)
        .map_or((Vec3::ZERO, Quat::IDENTITY), |t| {
            (t.translation, t.rotation)
        });
    let away = Vec3::new(at.x - from.x, 0.0, at.z - from.z);
    let direction = if away.length() > 1.0e-4 {
        away.normalize()
    } else {
        let back = facing * Vec3::Z;
        let back = Vec3::new(back.x, 0.0, back.z);
        if back.length() > 1.0e-4 {
            back.normalize()
        } else {
            Vec3::Z
        }
    };
    direction * speed
}

/// The mean of the decay `1 − t / KNOCKBACK_TIME`, never below 0, over the tick from `a` to
/// `b` seconds into the knockback, so a knockback moves as far at any tick length.
fn mean_decay(a: f32, b: f32) -> f32 {
    let end = b.min(KNOCKBACK_TIME);
    if end <= a {
        return 0.0;
    }
    let area = (end - a) - (end * end - a * a) / (2.0 * KNOCKBACK_TIME);
    area / (b - a)
}

/// The knockback system: sets each knocked-back character's external velocity for the tick,
/// clears it once the knockback has decayed, and holds or drops one on an NPC on the reduced
/// update.
pub(super) fn knock(world: &mut World) {
    let dt = tick_length(world);
    // The ticks the decay spans; a knockback clears the external velocity in the tick after.
    let span = (KNOCKBACK_TIME / dt - 1.0e-3).ceil() as u32;
    let knocked: Vec<(Entity, Knockback)> = world
        .query::<(Entity, &Knockback)>()
        .map(|(e, k)| (e, *k))
        .collect();
    for (e, mut k) in knocked {
        if world.has::<Npc>(e) && !world.has::<FullySimulated>(e) {
            k.held += 1;
            if k.held >= KNOCKBACK_HOLD {
                world.remove::<Knockback>(e);
            } else {
                world.insert(e, k);
            }
            continue;
        }
        let external = if k.ticks < span {
            let a = k.ticks as f32 * dt;
            k.velocity * mean_decay(a, a + dt)
        } else {
            Vec3::ZERO
        };
        k.ticks += 1;
        if k.ticks > span {
            world.remove::<Knockback>(e);
        } else {
            world.insert(e, k);
        }
        if let Some(mut i) = world.get_mut::<MovementIntent>(e) {
            i.external = external;
        } else if external != Vec3::ZERO {
            let intent = MovementIntent {
                external,
                ..MovementIntent::default()
            };
            world.insert(e, intent);
        }
    }
}

#[cfg(test)]
#[path = "knockback_tests.rs"]
mod tests;
