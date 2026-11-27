//! The physics state a save holds beyond transforms (ENG-PHYS, Determinism and saves): the
//! velocities of awake loose objects and of moving platforms, and each character's movement
//! mode and vertical speed. Sync out writes them as components, so a save holds them; a body
//! or capsule made for an entity that has them, as after a load, starts from them. Moving
//! platforms are here too: an entity with the moving platform component gets a kinematic
//! body from the collision asset of its mesh's file, as a door does (ENG-PHYS, Moving
//! platforms).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mudwright_core::math::Vec3;
use mudwright_core::serial_struct;
use mudwright_ecs::{Entity, Transform, World};
use mudwright_physics::{
    BlockedMode, BodyDesc, BodyId, BodyKind, DEFAULT_MASS, Layer, MovementMode, Owner, PhysicsWorld,
};

use super::loose::Parts;
use super::{BodyCollision, Physics, Synced, pose_of};
use crate::stream::Persistent;

serial_struct! {
    /// The velocity of an awake loose object or a moving platform after the last tick: linear
    /// in m/s, angular in rad/s about each axis. Sync out writes it, and takes it from a loose
    /// object that sleeps or loses its body.
    #[derive(Debug, Clone, Copy, PartialEq, Default)]
    pub struct Velocity {
        pub linear: Vec3,
        pub angular: Vec3,
    }
}

serial_struct! {
    /// A character's movement mode after the last tick, `grounded`, `falling`, or `swimming`,
    /// and its vertical speed in m/s, positive up. Sync out writes it while the character has
    /// a capsule.
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct CharacterMotion {
        pub mode: String,
        pub vertical_speed: f32,
    }
}

serial_struct! {
    /// Makes an entity a moving platform (ENG-PHYS, Moving platforms): `crush` selects the
    /// crush blocked mode, and without it the platform stops where it is blocked. Code moves
    /// it by setting its transform before P1, which is the tick's target pose.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub struct MovingPlatform {
        pub crush: bool,
    }
}

/// A platform in crush mode pinned a character or loose object against something solid
/// (ENG-PHYS-079).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlatformCrushed {
    /// The platform.
    pub platform: Entity,
    /// The character or loose object it pinned.
    pub pinned: Entity,
}

/// Registers the saved physics components, the moving platform component, and the crushed
/// event.
pub(crate) fn register_saved_components(world: &mut World) {
    world.register_serial::<Velocity>("velocity");
    world.register_serial::<CharacterMotion>("character_motion");
    world.register_serial::<MovingPlatform>("moving_platform");
    world.register_event::<PlatformCrushed>("platform_crushed");
}

const MODES: [(MovementMode, &str); 3] = [
    (MovementMode::Grounded, "grounded"),
    (MovementMode::Falling, "falling"),
    (MovementMode::Swimming, "swimming"),
];

impl CharacterMotion {
    /// The motion of a character in `mode` at `vertical_speed`.
    pub fn new(mode: MovementMode, vertical_speed: f32) -> Self {
        let name = MODES
            .iter()
            .find(|(m, _)| *m == mode)
            .map_or("", |(_, n)| n);
        Self {
            mode: name.to_owned(),
            vertical_speed,
        }
    }

    /// Its movement mode; an empty or unknown name is Grounded.
    pub fn mode(&self) -> MovementMode {
        MODES
            .iter()
            .find(|(_, n)| *n == self.mode)
            .map_or(MovementMode::Grounded, |(m, _)| *m)
    }
}

/// A moving platform's body: the collision parts it was made from, which a hot reload
/// replaces, and the body with the transform last synced; no body if its shapes can't make one.
pub(crate) struct PlatformBody {
    parts: Parts,
    synced: Option<Synced>,
}

impl PlatformBody {
    pub(crate) fn synced(&mut self) -> Option<&mut Synced> {
        self.synced.as_mut()
    }

    pub(crate) fn body(&self) -> Option<BodyId> {
        self.synced.map(|s| s.body)
    }
}

/// A body's velocity after the last step.
pub(crate) fn velocity(physics: &PhysicsWorld, body: BodyId) -> Option<Velocity> {
    Some(Velocity {
        linear: physics.linear_velocity(body)?,
        angular: physics.angular_velocity(body)?,
    })
}

/// What Sync out does with a loose object's velocity component: keeps it while the object is
/// held, which goes on with it once released (`None`); takes it while it sleeps
/// (`Some(None)`); and otherwise sets it.
pub(crate) fn loose_velocity(physics: &PhysicsWorld, body: BodyId) -> Option<Option<Velocity>> {
    if physics.is_held(body) == Some(true) {
        return None;
    }
    if physics.is_sleeping(body) != Some(false) {
        return Some(None);
    }
    Some(velocity(physics, body))
}

/// Part of P1, before platforms move: creates the bodies of moving platforms that gained
/// collision, in persistent ID order, and removes those of platforms that despawned; gives
/// each the transform code set as its target, and its blocked mode.
pub(crate) fn sync_platforms(world: &World, physics: &mut Physics) {
    let mut wanted: Vec<(u64, Entity, Transform, BodyCollision, BlockedMode)> = world
        .query::<(
            Entity,
            &Persistent,
            &Transform,
            &MovingPlatform,
            &BodyCollision,
        )>()
        .map(|(e, p, t, m, c)| {
            let mode = if m.crush {
                BlockedMode::Crush
            } else {
                BlockedMode::Stop
            };
            (p.0, e, *t, c.clone(), mode)
        })
        .collect();
    wanted.sort_unstable_by_key(|(id, ..)| *id);
    let keep: BTreeSet<Entity> = wanted.iter().map(|(_, e, ..)| *e).collect();
    let platforms: &mut BTreeMap<Entity, PlatformBody> = &mut physics.platforms;
    platforms.retain(|e, p| {
        let kept = keep.contains(e);
        if !kept && let Some(s) = p.synced {
            physics.world.remove_body(s.body);
        }
        kept
    });
    for (id, e, t, collision, mode) in wanted {
        match platforms.get_mut(&e) {
            Some(PlatformBody {
                parts,
                synced: Some(s),
            }) if Arc::ptr_eq(parts, &collision.parts) && s.written.scale == t.scale => {
                if s.written != t {
                    physics.world.set_platform_target(s.body, pose_of(&t));
                    s.written = t;
                }
                physics.world.set_blocked_mode(s.body, mode);
            }
            Some(PlatformBody {
                parts,
                synced: None,
            }) if Arc::ptr_eq(parts, &collision.parts) => {}
            _ => {
                if let Some(s) = platforms.remove(&e).and_then(|p| p.synced) {
                    physics.world.remove_body(s.body);
                }
                let synced = add_platform(&mut physics.world, id, e, &t, &collision, mode);
                platforms.insert(
                    e,
                    PlatformBody {
                        parts: Arc::clone(&collision.parts),
                        synced,
                    },
                );
            }
        }
    }
}

/// The kinematic body of a moving platform; `None`, with a warning, if its shapes can't be
/// one.
fn add_platform(
    physics: &mut PhysicsWorld,
    id: u64,
    e: Entity,
    t: &Transform,
    collision: &BodyCollision,
    mode: BlockedMode,
) -> Option<Synced> {
    let desc = BodyDesc {
        kind: BodyKind::Kinematic,
        pose: pose_of(t),
        parts: collision.parts.to_vec(),
        scale: t.scale,
        layer: Layer::WORLD,
        owner: Owner::Entity(e.to_bits()),
        mass: DEFAULT_MASS,
    };
    match physics.add_body(desc) {
        Ok(body) => {
            physics.set_blocked_mode(body, mode);
            Some(Synced { body, written: *t })
        }
        Err(err) => {
            log::warn!("the moving platform {id:#x} has no body: {err}");
            None
        }
    }
}

/// The crushed events of the tick, by entity.
pub(crate) fn crushed(physics: &mut PhysicsWorld) -> Vec<PlatformCrushed> {
    let entity = |physics: &PhysicsWorld, body| match physics.owner(body) {
        Some(Owner::Entity(bits)) => Some(Entity::from_bits(*bits)),
        _ => None,
    };
    let list = physics.take_crushed();
    let physics = &*physics;
    list.into_iter()
        .filter_map(|c| {
            Some(PlatformCrushed {
                platform: entity(physics, c.platform)?,
                pinned: entity(physics, c.body)?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
