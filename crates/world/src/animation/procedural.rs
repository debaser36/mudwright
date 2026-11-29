//! Look-at targets, the conversation look-at system, and the procedural adjustments' step in
//! the pose system (ENG-ANIM, Procedural adjustments).

use mudwright_core::math::{Vec2, Vec3};
use mudwright_ecs::{Entity, Transform, World};
use mudwright_physics::{CharacterSettings, Layer, LayerMask, MovementMode, QueryFilter};
use mudwright_render::{BonePose, bone_globals};

use super::adjust::{FOOT_FADE, FOOT_REACH, Look, aim, place_feet, turn_chain};
use super::bind::Bound;
use super::clip::ClipSet;
use crate::dialogue::{Conversation, Shown, shown};
use crate::physics::{CharacterMotion, Physics, Player};
use crate::stream::{Resolved, Streaming};

/// The conversation look-at system: each participant of the running conversation looks at
/// the other.
pub const CONVERSATION_LOOK_AT: &str = "conversation_look_at";

/// How far above the character's position foot placement's rays start, in meters, and half
/// how far they reach.
const PROBE_ABOVE: f32 = FOOT_REACH + 0.1;

/// What foot placement stands on.
const GROUND: LayerMask = LayerMask(Layer::WORLD.mask().0 | Layer::LOOSE_OBJECT.mask().0);

/// What a character looks at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LookTarget {
    /// An entity: the look-at end bone of its pose, such as its head, or its position if it
    /// has none.
    Entity(Entity),
    /// A point, in region space.
    Point(Vec3),
}

/// A character's look-at targets (transient): the one game code or the combat AI sets, which
/// takes precedence, and the conversation look-at system's. The systems that set them set
/// them again after a load.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LookAt {
    /// The target game code or the combat AI sets.
    pub target: Option<LookTarget>,
    conversation: Option<LookTarget>,
}

impl LookAt {
    /// Looks at `target`.
    pub fn at(target: LookTarget) -> Self {
        Self {
            target: Some(target),
            conversation: None,
        }
    }

    /// The target the character looks at: the one set by code, or else the conversation's.
    pub fn current(&self) -> Option<LookTarget> {
        self.target.or(self.conversation)
    }

    /// The target the conversation look-at system set.
    pub fn conversation(&self) -> Option<LookTarget> {
        self.conversation
    }
}

/// Sets each participant of the running conversation as the other's conversation target: each
/// NPC looks at the player, and the player at the NPC speaking the shown line, or else the
/// conversation's owner. Clears the conversation target of everyone else.
pub(super) fn conversation_look_at(world: &mut World) {
    let targets = {
        let streaming = world.try_resource::<Streaming>();
        let live = |id: u64| match streaming.as_deref()?.resolve(id) {
            Resolved::Live(e) if world.is_alive(e) => Some(e),
            _ => None,
        };
        conversation_targets(world, &live)
    };
    set_conversation_targets(world, targets);
}

/// Sets each entity's conversation target to the one `targets` gives it, and clears
/// everyone else's.
pub(super) fn set_conversation_targets(world: &mut World, targets: Vec<(Entity, LookTarget)>) {
    let stale: Vec<Entity> = world
        .query::<(Entity, &LookAt)>()
        .filter(|(e, l)| l.conversation.is_some() && !targets.iter().any(|(t, _)| t == e))
        .map(|(e, _)| e)
        .collect();
    for e in stale {
        if let Some(mut l) = world.get_mut::<LookAt>(e) {
            l.conversation = None;
        }
    }
    for (e, target) in targets {
        let kept = world
            .get_mut::<LookAt>(e)
            .map(|mut l| {
                if l.conversation != Some(target) {
                    l.conversation = Some(target);
                }
            })
            .is_some();
        if !kept {
            let look = LookAt {
                target: None,
                conversation: Some(target),
            };
            world.insert(e, look);
        }
    }
}

/// Each live participant of the running conversation and its conversation target; `live`
/// gives a persistent ID's live entity.
pub(super) fn conversation_targets(
    world: &World,
    live: &dyn Fn(u64) -> Option<Entity>,
) -> Vec<(Entity, LookTarget)> {
    let participants: Vec<u64> = match world.try_resource::<Conversation>() {
        Some(c) if c.active => std::iter::once(c.owner)
            .chain(c.speakers.iter().copied())
            .collect(),
        _ => return Vec::new(),
    };
    let Some(player) = world.query::<(Entity, &Player)>().map(|(e, _)| e).next() else {
        return Vec::new();
    };
    let live = |id: u64| live(id).filter(|e| *e != player);
    let npcs: Vec<Entity> = participants.into_iter().filter_map(live).collect();
    let speaking = match shown(world) {
        Shown::Line { by: Some(id), .. } => live(id).filter(|e| npcs.contains(e)),
        _ => None,
    };
    let mut targets: Vec<(Entity, LookTarget)> = npcs
        .iter()
        .map(|&e| (e, LookTarget::Entity(player)))
        .collect();
    if let Some(faced) = speaking.or_else(|| npcs.first().copied()) {
        targets.push((player, LookTarget::Entity(faced)));
    }
    targets
}

/// An adjusted animator's eased adjustments (transient): look-at's turn, foot placement's
/// weight, and the tick they last ran in. An animator not adjusted in the tick before starts
/// over, from rest and at its foot placement weight.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Adjusted {
    look: Look,
    feet: f32,
    tick: u64,
}

/// What one tick's adjustments of an animator take from the world.
pub(super) struct Inputs {
    /// The tick length, in seconds.
    pub(super) dt: f32,
    /// The tick.
    pub(super) tick: u64,
    /// The point it looks at, in region space.
    pub(super) look: Option<Vec3>,
    /// The weight foot placement fades toward.
    pub(super) feet: f32,
}

/// The weight foot placement fades toward for a character in `mode` at `speed`: full up to
/// its clip set's walking speed, none from its running speed and while it is airborne or
/// swims. Without authored speeds, the character controller's defaults stand in.
pub(super) fn foot_weight(set: &ClipSet, mode: MovementMode, speed: f32) -> f32 {
    if mode != MovementMode::Grounded {
        return 0.0;
    }
    let defaults = CharacterSettings::default();
    let walk = set
        .cue("walk")
        .and_then(|c| c.speed)
        .unwrap_or(defaults.walking_speed);
    let run = set
        .cue("run")
        .and_then(|c| c.speed)
        .filter(|r| *r > walk)
        .unwrap_or_else(|| defaults.running_speed.max(walk * 2.0));
    1.0 - ((speed - walk) / (run - walk)).clamp(0.0, 1.0)
}

/// The movement mode of a character, grounded for an entity without a capsule.
pub(super) fn mode_of(world: &World, e: Entity) -> MovementMode {
    world
        .get::<CharacterMotion>(e)
        .map_or(MovementMode::Grounded, |m| m.mode())
}

/// Applies foot placement and then look-at to `pose`, the blended pose of `e`'s animator on
/// the skeleton `bound` binds its clip set to, and returns the eased state to keep.
pub(super) fn adjust(
    world: &World,
    e: Entity,
    bound: &Bound,
    input: &Inputs,
    pose: &mut [BonePose],
) -> Adjusted {
    let rig = bound.rig();
    let t = world
        .get::<Transform>(e)
        .map_or(Transform::IDENTITY, |t| *t);
    let scale = t.scale.max(1.0e-6);
    let to_world = |p: Vec3| t.translation + t.rotation * (p * scale);
    let to_model = |p: Vec3| t.rotation.inverse() * (p - t.translation) / scale;
    let mut state = world
        .get::<Adjusted>(e)
        .map(|a| *a)
        .filter(|a| a.tick + 1 == input.tick)
        .unwrap_or(Adjusted {
            look: Look::default(),
            feet: input.feet,
            tick: input.tick,
        });
    state.tick = input.tick;
    let fade = input.dt / FOOT_FADE;
    state.feet += (input.feet - state.feet).clamp(-fade, fade);
    if let Some(physics) = world.try_resource::<Physics>() {
        let exclude = [e.to_bits()];
        place_feet(rig, bound.bones(), pose, state.feet, |foot| {
            let at = to_world(foot);
            let origin = Vec3::new(at.x, t.translation.y + PROBE_ABOVE, at.z);
            let filter = QueryFilter {
                layers: GROUND,
                exclude: &exclude,
            };
            let hit = physics
                .world
                .cast_ray(origin, Vec3::NEG_Y, 2.0 * PROBE_ABOVE, filter)?;
            // A ray that starts inside a collider found a wall, not the ground.
            (hit.distance > 0.0).then(|| (to_model(hit.point), t.rotation.inverse() * hit.normal))
        });
    }
    if rig.looks() {
        let globals = bone_globals(bound.bones(), pose);
        let wanted = input
            .look
            .map_or(Vec2::ZERO, |p| aim(rig, &globals, to_model(p)));
        state.look.step(wanted, input.dt);
        turn_chain(rig, &globals, pose, state.look.turn);
    }
    state
}

/// The look-at end bone of an entity's pose in region space, such as its head, or its
/// position if it has none.
pub(super) fn eye_of(world: &World, target: Entity, bound: Option<&Bound>) -> Option<Vec3> {
    let t = *world.get::<Transform>(target)?;
    let head = bound.and_then(|b| {
        let pose = world.get::<super::systems::TickPose>(target)?;
        b.rig().eye(&bone_globals(b.bones(), &pose.0.current))
    });
    Some(head.map_or(t.translation, |p| {
        t.translation + t.rotation * (p * t.scale)
    }))
}
