//! The animation systems (ENG-ANIM, Poses and the tick update; Root motion; Engine cues):
//! locomotion requests its cues by the character's speed, playback advances every animator by
//! one tick, sends its events, and writes root motion into the movement intent before physics,
//! and the pose system evaluates each animator's pose after physics.

use std::collections::BTreeMap;
use std::sync::Arc;

use mudwright_core::BudgetRow;
use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{Entity, Phase, ScheduleBuilder, Transform, World};
use mudwright_physics::{MovementIntent, MovementMode};
use mudwright_render::{BonePose, Skeleton};

use super::bind::{Bound, wrap_angle};
use super::clip::{ClipSet, Layer};
use super::playback::{Animator, MissingCues, PlaybackEvent, Priority, Request};
use crate::npc::Npc;
use crate::physics::{CharacterMotion, Physics, Player, SYNC_IN, SYNC_OUT};

/// The locomotion system, which requests the engine's locomotion cues on each character's base
/// layer at low priority. Systems that set movement intent or request cues go before it.
pub const LOCOMOTION: &str = "animation_locomotion";
/// Playback, before physics P1: resolves the tick's requests, advances every animator by one
/// tick, sends clip and cue-finished events, and writes root motion into the movement intent.
pub const PLAYBACK: &str = "animation_playback";
/// The pose system, after physics P6: evaluates each animator's pose into its [`TickPose`].
pub const POSE: &str = "animation_pose";

/// Below this horizontal speed, in m/s, locomotion plays `idle`.
pub const START_SPEED: f32 = 0.1;
/// The least and the most a locomotion clip's playback rate is scaled by.
pub const RATE_SCALING: (f32, f32) = (0.5, 1.5);

/// The skeleton of a skinned entity's mesh, which its animator's clip set binds to.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimatedSkeleton(pub Skeleton);

/// The pose an animator's entity shows after the last tick, one per bone of its skeleton.
#[derive(Clone, Debug, PartialEq)]
pub struct TickPose(pub Arc<[BonePose]>);

/// Playback passed a clip event's time (ENG-ANIM, Clip events).
#[derive(Clone, Debug, PartialEq)]
pub struct ClipEventSent {
    /// The animator's entity.
    pub entity: Entity,
    /// The layer.
    pub layer: Layer,
    /// The cue.
    pub cue: Arc<str>,
    /// The clip event's name.
    pub event: Arc<str>,
}

/// A requested cue that doesn't loop reached its end, where it holds its last frame.
#[derive(Clone, Debug, PartialEq)]
pub struct CueFinished {
    /// The animator's entity.
    pub entity: Entity,
    /// The layer.
    pub layer: Layer,
    /// The cue.
    pub cue: Arc<str>,
}

/// A clip set bound to a skeleton, or `None` if it failed the bone check.
type Binding = Option<Arc<Bound>>;

/// The world's clip sets, the reference skeletons they name, and their bindings to the
/// skeletons of the entities that play them.
#[derive(Debug, Default)]
pub struct Animation {
    sets: BTreeMap<Arc<str>, Arc<ClipSet>>,
    skeletons: BTreeMap<Arc<str>, Skeleton>,
    /// Each clip set bound to a mesh's skeleton, by the two's names; `None` if it failed the
    /// bone check.
    bound: BTreeMap<(Arc<str>, Arc<str>), Binding>,
    missing: MissingCues,
    /// Each character's position at the start of the last tick.
    positions: BTreeMap<Entity, Vec3>,
}

impl Animation {
    /// Adds or replaces a clip set; it binds to skeletons again.
    pub fn insert_clip_set(&mut self, set: ClipSet) {
        self.bound.retain(|(s, _), _| *s != set.name);
        self.sets.insert(Arc::clone(&set.name), Arc::new(set));
    }

    /// Adds or replaces the skeleton of a mesh that clip sets name as their reference.
    pub fn insert_skeleton(&mut self, skeleton: Skeleton) {
        self.bound.retain(|(_, m), _| *m != skeleton.mesh);
        self.skeletons.insert(Arc::clone(&skeleton.mesh), skeleton);
    }

    /// A clip set by name.
    pub fn clip_set(&self, name: &str) -> Option<&Arc<ClipSet>> {
        self.sets.get(name)
    }

    /// `set` bound to `target`, binding it on first use; `None` if it fails the bone check,
    /// which logs one error, or while its reference skeleton isn't known.
    fn bound(&mut self, set: &ClipSet, target: &Skeleton) -> Option<Arc<Bound>> {
        let key = (Arc::clone(&set.name), Arc::clone(&target.mesh));
        if let Some(b) = self.bound.get(&key) {
            return b.clone();
        }
        let reference = if target.mesh == set.mesh {
            target
        } else {
            self.skeletons.get(&set.mesh)?
        };
        let bound = match Bound::new(set, reference, target) {
            Ok(b) => Some(Arc::new(b)),
            Err(e) => {
                log::error!("{e}");
                None
            }
        };
        self.bound.insert(key, bound.clone());
        bound
    }
}

/// Registers the animation components and events.
pub(crate) fn register_animation_components(world: &mut World) {
    world.register_transient::<Animator>("animator");
    world.register_transient::<AnimatedSkeleton>("animated_skeleton");
    world.register_transient::<TickPose>("tick_pose");
    world.register_event::<ClipEventSent>("clip_event");
    world.register_event::<CueFinished>("cue_finished");
}

/// Puts the [`Animation`] resource in the world and registers [`LOCOMOTION`] and
/// [`PLAYBACK`] before physics P1 and [`POSE`] after P6. Register it after
/// [`crate::register_physics`].
pub fn register_animation(world: &mut World, schedule: &mut ScheduleBuilder) {
    world.insert_resource(Animation::default());
    schedule
        .add(Phase::Tick, LOCOMOTION, |world, _| locomotion(world))
        .before(PLAYBACK)
        .counts_toward(BudgetRow::Animation);
    schedule
        .add(Phase::Tick, PLAYBACK, |world, _| playback(world))
        .before(SYNC_IN)
        .counts_toward(BudgetRow::Animation);
    schedule
        .add(Phase::Tick, POSE, |world, _| pose(world))
        .after(SYNC_OUT)
        .counts_toward(BudgetRow::Animation);
}

fn tick_length(world: &World) -> Option<f32> {
    world
        .try_resource::<Physics>()
        .map(|p| p.world.tick_length())
}

/// Requests each character's locomotion cues by its movement mode, its intent's crouch, and
/// its horizontal speed in the previous tick.
fn locomotion(world: &mut World) {
    let Some(dt) = tick_length(world) else {
        return;
    };
    let characters: Vec<(Entity, Vec3)> = world
        .query::<(Entity, &Transform, &Animator)>()
        .filter(|(e, ..)| world.has::<Player>(*e) || world.has::<Npc>(*e))
        .map(|(e, t, _)| (e, t.translation))
        .collect();
    let mut requests = Vec::new();
    {
        let Some(mut anim) = world.try_resource_mut::<Animation>() else {
            return;
        };
        let last = std::mem::take(&mut anim.positions);
        for (e, at) in characters {
            anim.positions.insert(e, at);
            let speed = last.get(&e).map_or(0.0, |p| {
                let d = at - *p;
                (d.x * d.x + d.z * d.z).sqrt() / dt
            });
            let mode = world
                .get::<CharacterMotion>(e)
                .map_or(MovementMode::Grounded, |m| m.mode());
            let crouch = world.get::<MovementIntent>(e).is_some_and(|i| i.crouch);
            let Some(set) = world
                .get::<Animator>(e)
                .and_then(|a| anim.sets.get(&a.clip_set).cloned())
            else {
                continue;
            };
            requests.push((e, locomotion_request(&set, mode, crouch, speed)));
        }
    }
    for (e, request) in requests {
        if let Some(mut a) = world.get_mut::<Animator>(e) {
            a.request(Layer::Base, request);
        }
    }
}

/// The locomotion cues a character plays at `speed` (ENG-ANIM, Engine cues).
pub(super) fn locomotion_request(
    set: &ClipSet,
    mode: MovementMode,
    crouch: bool,
    speed: f32,
) -> Request {
    let moving = speed >= START_SPEED;
    let rate = |authored: Option<f32>| {
        authored
            .filter(|s| *s > 0.0)
            .map_or(1.0, |s| (speed / s).clamp(RATE_SCALING.0, RATE_SCALING.1))
    };
    let scaled = |cue: &str| {
        let authored = set.cue(cue).and_then(|c| c.speed);
        Request::cue(cue, Priority::LOW).with_rate(rate(authored))
    };
    match mode {
        MovementMode::Falling => Request::cue("fall", Priority::LOW),
        MovementMode::Swimming if moving => scaled("swim"),
        MovementMode::Swimming => Request::cue("swim_idle", Priority::LOW),
        MovementMode::Grounded if crouch && moving => scaled("crouch_walk"),
        MovementMode::Grounded if crouch => Request::cue("crouch_idle", Priority::LOW),
        MovementMode::Grounded if !moving => Request::cue("idle", Priority::LOW),
        MovementMode::Grounded => {
            let speed_of = |cue: &str| set.cue(cue).and_then(|c| c.speed);
            match (speed_of("walk"), speed_of("run")) {
                (Some(w), Some(r)) if r > w => {
                    let k = ((speed - w) / (r - w)).clamp(0.0, 1.0);
                    let cues: Vec<(&str, f32)> = if k <= 0.0 {
                        vec![("walk", 1.0)]
                    } else if k >= 1.0 {
                        vec![("run", 1.0)]
                    } else {
                        vec![("walk", 1.0 - k), ("run", k)]
                    };
                    Request::blend(&cues, Priority::LOW).with_rate(rate(Some(w + (r - w) * k)))
                }
                _ if set.cue("walk").is_none() && set.cue("run").is_some() => scaled("run"),
                _ => scaled("walk"),
            }
        }
    }
}

/// One tick of every animator's playback, its events, and its root motion.
fn playback(world: &mut World) {
    let Some(dt) = tick_length(world) else {
        return;
    };
    let entities: Vec<Entity> = world
        .query::<(Entity, &Animator)>()
        .map(|(e, _)| e)
        .collect();
    let mut sent = Vec::new();
    let mut new_intents = Vec::new();
    {
        let Some(mut anim) = world.try_resource_mut::<Animation>() else {
            return;
        };
        let anim = &mut *anim;
        for e in entities {
            let Some(mut animator) = world.get_mut::<Animator>(e) else {
                continue;
            };
            let Some(set) = anim.sets.get(&animator.clip_set).cloned() else {
                continue;
            };
            let mut events = Vec::new();
            animator.playback(&set, dt, &mut anim.missing, &mut events);
            sent.extend(events.into_iter().map(|ev| (e, ev)));
            let bound = world
                .get::<AnimatedSkeleton>(e)
                .and_then(|s| anim.bound(&set, &s.0));
            let root = root_motion(&animator, &set, bound.as_deref());
            drop(animator);
            if let Some(intent) = write_root_motion(world, e, root, dt) {
                new_intents.push((e, intent));
            }
        }
    }
    for (e, intent) in new_intents {
        world.insert(e, intent);
    }
    for (entity, event) in sent {
        match event {
            PlaybackEvent::Clip { layer, cue, event } => world.send_event(ClipEventSent {
                entity,
                layer,
                cue,
                event,
            }),
            PlaybackEvent::CueFinished { layer, cue } => {
                world.send_event(CueFinished { entity, layer, cue });
            }
        }
    }
}

/// The root movement of one tick, in the character's frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct RootMotion {
    translation: Vec3,
    yaw: f32,
    /// The steer rate, in degrees per second.
    steer_rate: f32,
}

/// The root motion of the base layer's requested root-motion cues in the last tick, blended by
/// their weights in the request, in full whatever their weights in a crossfade; `None` if none
/// plays. Without a binding, such as before its skeleton is known, it doesn't move.
fn root_motion(animator: &Animator, set: &ClipSet, bound: Option<&Bound>) -> Option<RootMotion> {
    let cues = animator.root_cues();
    if cues.is_empty() {
        return None;
    }
    let total: f32 = cues.iter().map(|c| c.weight).sum();
    let mut m = RootMotion::default();
    for c in cues {
        let w = if total > 0.0 {
            c.weight / total
        } else {
            1.0 / cues.len() as f32
        };
        for &(from, to) in &c.spans {
            if let Some((t, y)) = bound.and_then(|b| b.root_delta(&c.cue, from, to)) {
                m.translation += t * w;
                m.yaw += y * w;
            }
        }
        m.steer_rate += set.cue(&c.cue).map_or(0.0, |s| s.steer_rate) * w;
    }
    Some(m)
}

/// Writes root motion into the entity's movement intent: its displacement, in place of the
/// velocity, and its turn, the root's plus steering toward the velocity's direction at the
/// steer rate. Without root motion, clears both. Returns the intent to give an entity that has
/// none.
fn write_root_motion(
    world: &World,
    e: Entity,
    root: Option<RootMotion>,
    dt: f32,
) -> Option<MovementIntent> {
    let intent = world.get_mut::<MovementIntent>(e);
    let Some(m) = root else {
        if let Some(mut i) = intent
            && (i.displacement.is_some() || i.turn != 0.0)
        {
            i.displacement = None;
            i.turn = 0.0;
        }
        return None;
    };
    let facing = world
        .get::<Transform>(e)
        .map_or(Quat::IDENTITY, |t| t.rotation);
    let current = intent.as_deref().copied().unwrap_or_default();
    let wanted = Vec3::new(current.velocity.x, 0.0, current.velocity.z);
    let forward = facing * Vec3::NEG_Z;
    let forward = Vec3::new(forward.x, 0.0, forward.z);
    let steer = if wanted.length_squared() > 1.0e-8 && forward.length_squared() > 1.0e-8 {
        let angle = f32::atan2(forward.cross(wanted).y, forward.dot(wanted));
        let max = m.steer_rate.max(0.0).to_radians() * dt;
        angle.clamp(-max, max)
    } else {
        0.0
    };
    let d = facing * m.translation;
    let new = MovementIntent {
        displacement: Some(Vec3::new(d.x, 0.0, d.z)),
        turn: wrap_angle(m.yaw + steer),
        ..current
    };
    match intent {
        Some(mut i) => {
            *i = new;
            None
        }
        None => Some(new),
    }
}

/// Evaluates every animator's pose on its entity's skeleton: the bind pose while its clip set
/// can't bind.
fn pose(world: &mut World) {
    let entities: Vec<Entity> = world
        .query::<(Entity, &Animator, &AnimatedSkeleton)>()
        .map(|(e, ..)| e)
        .collect();
    let mut poses = Vec::with_capacity(entities.len());
    {
        let Some(mut anim) = world.try_resource_mut::<Animation>() else {
            return;
        };
        for e in entities {
            let (Some(animator), Some(skeleton)) =
                (world.get::<Animator>(e), world.get::<AnimatedSkeleton>(e))
            else {
                continue;
            };
            let bound = anim
                .sets
                .get(&animator.clip_set)
                .cloned()
                .and_then(|set| anim.bound(&set, &skeleton.0));
            let pose: Arc<[BonePose]> = match bound {
                Some(b) => animator.pose(&b).into(),
                None => skeleton.0.bones.iter().map(BonePose::bind).collect(),
            };
            poses.push((e, pose));
        }
    }
    for (e, pose) in poses {
        if !world.has::<TickPose>(e) {
            world.insert(e, TickPose(pose));
        } else if let Some(mut p) = world.get_mut::<TickPose>(e) {
            p.0 = pose;
        }
    }
}
