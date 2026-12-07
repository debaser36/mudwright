//! Footsteps (ENG-AUD, Sounds from animation, surfaces, and effects): playback queues one for
//! each `foot_left`, `foot_right`, and `land` clip event, which only characters in full
//! simulation send, and step 6 plays it: within the reach of the surface sound entry's sound
//! events from the listener, it casts a short ray down from the foot's socket, or from the
//! character's position on a skeleton without it, through the world's physics, and plays the
//! entry's sound event for the surface it hit, at the hit.

use std::sync::Arc;

use mudwright_audio::Audio;
use mudwright_core::math::Vec3;
use mudwright_ecs::{Entity, World};
use mudwright_physics::{Layer, LayerMask, Layers, QueryFilter};

use mudwright_render::Socket;

use crate::animation::{AnimatedSkeleton, Animation, Animator};
use crate::physics::Physics;
use crate::surface_sound::{SurfaceSound, WATER_SURFACE, surface_tag};

/// The surface sound entry footsteps play.
pub const FOOTSTEP_ENTRY: &str = "footstep";
/// The surface sound entry landings play.
pub const LANDING_ENTRY: &str = "landing";
/// How far above the foot a footstep's ray starts, in meters, so a foot sunk into the ground
/// still finds it.
pub const STEP_RAY_ABOVE: f32 = 0.25;
/// How far below the foot it reaches, in meters.
pub const STEP_RAY_BELOW: f32 = 0.5;

/// A footstep or landing to play: a surface sound entry at the ground under an entity's
/// socket, or under the entity's position.
#[derive(Clone, Debug, PartialEq)]
pub struct Footstep {
    /// The character.
    pub entity: Entity,
    /// The foot's socket: `foot_l` or `foot_r`, or none for a landing.
    pub socket: Option<Arc<str>>,
    /// The surface sound entry: [`FOOTSTEP_ENTRY`] or [`LANDING_ENTRY`].
    pub entry: Arc<str>,
}

impl Footstep {
    /// The footstep a clip event asks for: `foot_left` and `foot_right` at their foot's
    /// socket, `land` at the character's position; `None` for any other event.
    pub fn of_event(entity: Entity, event: &str) -> Option<Self> {
        let (socket, entry) = match event {
            "foot_left" => (Some("foot_l"), FOOTSTEP_ENTRY),
            "foot_right" => (Some("foot_r"), FOOTSTEP_ENTRY),
            "land" => (None, LANDING_ENTRY),
            _ => return None,
        };
        Some(Self {
            entity,
            socket: socket.map(Arc::from),
            entry: Arc::from(entry),
        })
    }
}

/// Whether the entity's clip set or skeleton has the socket `name`; [`socket_transform`] puts
/// one that neither has at the skeleton's root.
///
/// [`socket_transform`]: crate::animation::socket_transform
pub(crate) fn has_socket(world: &World, entity: Entity, name: &str) -> bool {
    let named = |sockets: &[Socket]| sockets.iter().any(|s| s.name == name);
    let in_skeleton = world
        .get::<AnimatedSkeleton>(entity)
        .is_some_and(|s| named(&s.0.sockets));
    in_skeleton
        || world.get::<Animator>(entity).is_some_and(|a| {
            world.try_resource::<Animation>().is_some_and(|anim| {
                anim.clip_set(&a.clip_set)
                    .is_some_and(|s| named(&s.sockets))
            })
        })
}

/// How far from the listener a surface sound entry's sound events can be heard: the largest
/// maximum distance among those `audio` defines, unbounded if one of them has no position.
pub(crate) fn reach(entry: &SurfaceSound, audio: &Audio) -> f32 {
    entry
        .surfaces
        .values()
        .chain([&entry.default])
        .filter_map(|id| audio.event(id))
        .map(|e| e.spatial.map_or(f32::INFINITY, |d| d.max))
        .fold(0.0, f32::max)
}

/// The layers a character stands on: those its capsule collides with, other than characters.
fn ground_layers(layers: &Layers) -> LayerMask {
    LayerMask(layers.collision_mask(Layer::CHARACTER).0 & !Layer::CHARACTER.mask().0)
}

/// What a foot at `foot` steps on: the point to play at and the surface tag there. That is the
/// water's surface above the ground for ground under water, else the ground's hit and its tag;
/// `None` without ground within [`STEP_RAY_BELOW`].
pub(crate) fn step_on(world: &World, foot: Vec3) -> Option<(Vec3, Option<Arc<str>>)> {
    let physics = world.try_resource::<Physics>()?;
    let filter = QueryFilter::layers(ground_layers(physics.world.layers()));
    let from = foot + Vec3::Y * STEP_RAY_ABOVE;
    let hit = physics
        .world
        .cast_ray(from, Vec3::NEG_Y, STEP_RAY_ABOVE + STEP_RAY_BELOW, filter)?;
    if let Some(surface) = physics.world.water_over(hit.point) {
        let at = Vec3::new(hit.point.x, surface, hit.point.z);
        return Some((at, Some(Arc::from(WATER_SURFACE))));
    }
    drop(physics);
    let tag = surface_tag(world, &hit);
    Some((hit.point, tag))
}

#[cfg(test)]
mod tests;
