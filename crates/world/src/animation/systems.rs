//! The animation systems (ENG-ANIM, Poses and the tick update; Root motion; Engine cues):
//! locomotion requests its cues by the character's speed, playback advances every animator by
//! one tick, sends its events, and writes root motion into the movement intent before physics,
//! and the pose system evaluates the poses that are due after physics (see `rate`). NPCs on
//! the reduced update play back with that update, which moves them by root motion directly.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mudwright_core::BudgetRow;
use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{Entity, Phase, ScheduleBuilder, Teleported, Transform, World};
use mudwright_physics::{MovementIntent, MovementMode};
use mudwright_render::{BonePose, Scene, Skeleton, TickPoses};

use super::bind::{Bound, wrap_angle};
use super::clip::{ClipSet, EffectBinding, Layer, SoundBinding};
use super::playback::{Animator, MissingCues, PlaybackEvent, Priority, Request};
use super::procedural::{
    Adjusted, CONVERSATION_LOOK_AT, Inputs, LookAt, LookTarget, adjust, conversation_look_at,
    eye_of, foot_weight, mode_of,
};
use super::rate::{self, PoseState, UpdateRate, View};
use super::vfx::{EffectPlace, VisualEffects};
use crate::extract::Extracted;
use crate::footsteps::Footstep;
use crate::npc::{Npc, reduced_update};
use crate::physics::{CharacterMotion, Physics, Player, SYNC_IN, SYNC_OUT};
use crate::sounds::{SoundPlace, SoundPlay, SoundQueue};
use crate::stream::Streaming;

/// The locomotion system, which requests the engine's locomotion cues on each character's base
/// layer at low priority. Systems that set movement intent or request cues go before it.
pub const LOCOMOTION: &str = "animation_locomotion";
/// Playback, before physics P1: resolves the tick's requests, advances every animator by one
/// tick, sends clip and cue-finished events, and writes root motion into the movement intent.
pub const PLAYBACK: &str = "animation_playback";
/// The pose system, after physics P6: evaluates the poses that are due and sends each
/// animator's [`TickPose`].
pub const POSE: &str = "animation_pose";
/// The worn system, after [`POSE`]: places attached items at their carriers' sockets.
pub const WORN: &str = "animation_worn";

/// The animator's component name, under which saves and content hold it.
pub const ANIMATOR: &str = "animator";

/// Below this horizontal speed, in m/s, locomotion plays `idle`.
pub const START_SPEED: f32 = 0.1;
/// The least and the most a locomotion clip's playback rate is scaled by.
pub const RATE_SCALING: (f32, f32) = (0.5, 1.5);

/// The skeleton of a skinned entity's mesh, which its animator's clip set binds to.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimatedSkeleton(pub Skeleton);

/// The poses of an animator's entity that render blends (ENG-REN-059): the pose it sent in
/// the last tick it sent one, the one before, and whether the last was teleported.
/// Render-extract hands them to its mesh instance when they change.
#[derive(Clone, Debug, PartialEq)]
pub struct TickPose(pub TickPoses);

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
    /// Each character's position when locomotion last measured its speed, that tick, and the
    /// speed.
    positions: BTreeMap<Entity, (Vec3, u64, f32)>,
    /// The skeletons and sockets warned about as missing (ENG-ANIM, Worn items).
    pub(super) socket_warnings: BTreeSet<(Arc<str>, String)>,
    /// The visual effects clip sets bind that were warned about as missing.
    effect_warnings: BTreeSet<Arc<str>>,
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

    /// The point a look-at target stands for, in region space.
    fn look_point(&self, world: &World, target: LookTarget) -> Option<Vec3> {
        match target {
            LookTarget::Point(p) => Some(p),
            LookTarget::Entity(t) => {
                let bound = world
                    .get::<Animator>(t)
                    .zip(world.get::<AnimatedSkeleton>(t))
                    .and_then(|(a, s)| {
                        let key = (Arc::clone(&a.clip_set), Arc::clone(&s.0.mesh));
                        self.bound.get(&key).cloned().flatten()
                    });
                eye_of(world, t, bound.as_deref())
            }
        }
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
    world.register_serial::<Animator>(ANIMATOR);
    world.register_transient::<AnimatedSkeleton>("animated_skeleton");
    world.register_transient::<TickPose>("tick_pose");
    world.register_transient::<PoseState>("pose_state");
    world.register_transient::<LookAt>("look_at");
    world.register_transient::<Adjusted>("pose_adjusted");
    world.register_event::<ClipEventSent>("clip_event");
    world.register_event::<CueFinished>("cue_finished");
    world.register_serial::<super::worn::Wielded>(super::worn::WIELDED);
    world.register_transient::<super::worn::Attached>("attached");
    world.register_transient::<super::worn::OnCarrier>("on_carrier");
    world.register_transient::<super::worn::WornModel>("worn_model");
    world.register_transient::<super::props::ActivityProps>("activity_props");
}

/// Puts the [`Animation`] resource in the world and registers [`LOCOMOTION`] and
/// [`PLAYBACK`] before physics P1, [`POSE`] after P6, [`CONVERSATION_LOOK_AT`] before it, and
/// [`WORN`] and [`super::PROPS`] after it. Register it after [`crate::register_physics`] and
/// [`crate::register_simulation`], so props follow the phase the routine walk set in the tick.
pub fn register_animation(world: &mut World, schedule: &mut ScheduleBuilder) {
    world.insert_resource(Animation::default());
    schedule
        .add(Phase::Tick, CONVERSATION_LOOK_AT, |world, _| {
            conversation_look_at(world);
        })
        .before(POSE)
        .counts_toward(BudgetRow::Animation);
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
    schedule
        .add(Phase::Tick, WORN, |world, _| super::worn::worn(world))
        .after(POSE)
        .counts_toward(BudgetRow::Animation);
    schedule
        .add(Phase::Tick, super::PROPS, |world, _| {
            super::props::props(world)
        })
        .after(WORN)
        .counts_toward(BudgetRow::Animation);
}

fn tick_length(world: &World) -> Option<f32> {
    world
        .try_resource::<Physics>()
        .map(|p| p.world.tick_length())
}

/// Requests each character's locomotion cues by its movement mode, its intent's crouch, and
/// its horizontal speed since it was last measured: the previous tick, or for an NPC on the
/// reduced update, its previous update.
fn locomotion(world: &mut World) {
    let Some(dt) = tick_length(world) else {
        return;
    };
    let now = world.tick();
    let characters: Vec<(Entity, Vec3)> = world
        .query::<(Entity, &Transform, &Animator)>()
        .filter(|(e, ..)| world.has::<Player>(*e) || world.has::<Npc>(*e))
        .filter(|(e, ..)| reduced_update(world, *e).is_none_or(|r| r.due))
        .map(|(e, t, _)| (e, t.translation))
        .collect();
    let mut requests = Vec::new();
    {
        let Some(mut anim) = world.try_resource_mut::<Animation>() else {
            return;
        };
        let mut last = std::mem::take(&mut anim.positions);
        for (e, at) in characters {
            let speed = last.remove(&e).map_or(0.0, |(p, then, _)| {
                let d = at - p;
                let ticks = now.saturating_sub(then).max(1) as f32;
                (d.x * d.x + d.z * d.z).sqrt() / (dt * ticks)
            });
            anim.positions.insert(e, (at, now, speed));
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
        // Characters not measured in this tick, such as NPCs between reduced updates, keep
        // their last measurement; despawned ones drop it.
        last.retain(|e, _| world.has::<Animator>(*e));
        anim.positions.append(&mut last);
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

/// One tick of every animator's playback, its events, and its root motion. An NPC on the
/// reduced update plays back only in its update's ticks, by the update's interval, sends no
/// clip events, and moves by its root motion directly (ENG-ANIM, Root motion).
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
    let mut bound_effects = Vec::new();
    let mut bound_sounds = Vec::new();
    let mut steps = Vec::new();
    {
        let Some(mut anim) = world.try_resource_mut::<Animation>() else {
            return;
        };
        let anim = &mut *anim;
        for e in entities {
            let reduced = reduced_update(world, e);
            if reduced.is_some_and(|r| !r.due) {
                continue;
            }
            let Some(mut animator) = world.get_mut::<Animator>(e) else {
                continue;
            };
            let Some(set) = anim.sets.get(&animator.clip_set).cloned() else {
                continue;
            };
            let step = reduced.map_or(dt, |r| dt * r.interval as f32);
            let mut events = Vec::new();
            let had_root = !animator.root_cues().is_empty();
            animator.playback(&set, step, &mut anim.missing, &mut events);
            if reduced.is_some() {
                events.retain(|ev| !matches!(ev, PlaybackEvent::Clip { .. }));
            }
            for ev in &events {
                if let PlaybackEvent::Clip { event, .. } = ev {
                    let bindings = set.effects.iter().filter(|b| b.event == *event);
                    bound_effects.extend(bindings.map(|b| (e, b.clone())));
                    let sounds = set.sounds.iter().filter(|b| b.event == *event);
                    bound_sounds.extend(sounds.map(|b| (e, b.clone())));
                    steps.extend(Footstep::of_event(e, event));
                }
            }
            sent.extend(events.into_iter().map(|ev| (e, ev)));
            let bound = world
                .get::<AnimatedSkeleton>(e)
                .and_then(|s| anim.bound(&set, &s.0));
            let root = root_motion(&animator, &set, bound.as_deref());
            drop(animator);
            if reduced.is_some() {
                move_by_root_motion(world, e, root);
            } else if let Some(intent) = write_root_motion(world, e, root, had_root, dt) {
                new_intents.push((e, intent));
            }
        }
    }
    for (e, intent) in new_intents {
        world.insert(e, intent);
    }
    play_bound_effects(world, bound_effects);
    queue_bound_sounds(world, bound_sounds);
    if !steps.is_empty()
        && let Some(mut queue) = world.try_resource_mut::<SoundQueue>()
    {
        steps.into_iter().for_each(|step| queue.push_step(step));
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

/// Starts the visual effects that clip sets bind to the clip events of this tick, each at its
/// socket or the entity's origin (ENG-ANIM, Clip events). An effect content doesn't define is
/// warned about once.
fn play_bound_effects(world: &World, plays: Vec<(Entity, EffectBinding)>) {
    if plays.is_empty() {
        return;
    }
    let Some(mut fx) = world.try_resource_mut::<VisualEffects>() else {
        return;
    };
    let streaming = world.try_resource::<Streaming>();
    let mut missing = Vec::new();
    for (entity, b) in plays {
        let def = streaming
            .as_deref()
            .and_then(|s| s.definitions().visual_effect(&b.effect).cloned());
        match def {
            Some(def) => {
                let place = EffectPlace::Entity {
                    entity,
                    socket: b.socket,
                };
                fx.play(&b.effect, def, place);
            }
            None => missing.push(b.effect),
        }
    }
    if let Some(mut anim) = world.try_resource_mut::<Animation>() {
        for effect in missing {
            if anim.effect_warnings.insert(Arc::clone(&effect)) {
                log::warn!("a clip event plays the visual effect `{effect}`, which isn't defined");
            }
        }
    }
}

/// Queues the sound events that clip sets bind to the clip events of this tick, each at its
/// socket or the entity's origin (ENG-AUD, Sounds from animation, surfaces, and effects).
fn queue_bound_sounds(world: &World, plays: Vec<(Entity, SoundBinding)>) {
    if plays.is_empty() {
        return;
    }
    let Some(mut queue) = world.try_resource_mut::<SoundQueue>() else {
        return;
    };
    for (entity, b) in plays {
        queue.push(SoundPlay {
            event: b.sound,
            place: SoundPlace::Entity {
                entity,
                socket: b.socket,
            },
        });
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
/// steer rate. Without root motion, clears both if root motion wrote them in the tick before
/// (`had_root`), and leaves a turn that something else set, such as an activity's alignment.
/// Returns the intent to give an entity that has none.
fn write_root_motion(
    world: &World,
    e: Entity,
    root: Option<RootMotion>,
    had_root: bool,
    dt: f32,
) -> Option<MovementIntent> {
    let intent = world.get_mut::<MovementIntent>(e);
    let Some(m) = root else {
        if let Some(mut i) = intent
            && had_root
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

/// Moves an NPC on the reduced update, which has no character controller, by its root motion
/// directly: the displacement in its facing, horizontally, and the turn.
fn move_by_root_motion(world: &World, e: Entity, root: Option<RootMotion>) {
    let (Some(m), Some(mut t)) = (root, world.get_mut::<Transform>(e)) else {
        return;
    };
    let d = t.rotation * m.translation;
    t.translation += Vec3::new(d.x, 0.0, d.z);
    t.rotation = (Quat::from_rotation_y(m.yaw) * t.rotation).normalize();
}

/// Sends every animator's tick pose by its update rate: evaluated on its entity's skeleton
/// when due, the bind pose while its clip set can't bind, and interpolated between its last
/// two evaluations otherwise. An animator out of view sends nothing. One evaluated every tick
/// has foot placement and look-at applied (ENG-ANIM, Procedural adjustments).
fn pose(world: &mut World) {
    let entities: Vec<Entity> = world
        .query::<(Entity, &Animator, &AnimatedSkeleton)>()
        .map(|(e, ..)| e)
        .collect();
    let dues: Vec<(Entity, rate::Due)> = {
        let scene = world.try_resource::<Scene>().filter(|s| s.rendered);
        let extracted = world.try_resource::<Extracted>();
        let view = scene.as_deref().map(|scene| View {
            scene,
            extracted: extracted.as_deref(),
        });
        entities
            .into_iter()
            .map(|e| (e, rate::due(world, e, view)))
            .collect()
    };
    let dt = tick_length(world);
    let tick = world.tick();
    let mut sent = Vec::with_capacity(dues.len());
    let mut adjusted = Vec::new();
    {
        let Some(mut anim) = world.try_resource_mut::<Animation>() else {
            return;
        };
        for (e, due) in dues {
            if due.rate == UpdateRate::Off {
                if let Some(mut s) = world.get_mut::<PoseState>(e) {
                    s.hide();
                }
                continue;
            }
            let (Some(animator), Some(skeleton)) =
                (world.get::<Animator>(e), world.get::<AnimatedSkeleton>(e))
            else {
                continue;
            };
            let set = anim.sets.get(&animator.clip_set).cloned();
            let bound = set.as_deref().and_then(|set| anim.bound(set, &skeleton.0));
            let inputs = match (&set, &bound, dt) {
                (Some(set), Some(b), Some(dt))
                    if due.rate == UpdateRate::EveryTick && b.rig().adjusts() =>
                {
                    let speed = anim.positions.get(&e).map_or(0.0, |p| p.2);
                    let look = world
                        .get::<LookAt>(e)
                        .and_then(|l| l.current())
                        .and_then(|target| anim.look_point(world, target));
                    Some(Inputs {
                        dt,
                        tick,
                        look,
                        feet: foot_weight(set, mode_of(world, e), speed),
                    })
                }
                _ => None,
            };
            let old = world.get::<PoseState>(e).map(|s| s.clone());
            let mut state = None;
            let evaluate = || -> Arc<[BonePose]> {
                match &bound {
                    Some(b) if due.rate == UpdateRate::Reduced => animator.base_pose(b).into(),
                    Some(b) => {
                        let mut pose = animator.pose(b);
                        if let Some(inputs) = &inputs {
                            state = Some(adjust(world, e, b, inputs, &mut pose));
                        }
                        pose.into()
                    }
                    None => skeleton.0.bones.iter().map(BonePose::bind).collect(),
                }
            };
            let teleported = world.has::<Teleported>(e);
            if let Some(s) = rate::step(old.as_ref(), due, teleported, evaluate) {
                sent.push((e, s));
            }
            adjusted.extend(state.map(|s| (e, s)));
        }
    }
    for (e, state) in adjusted {
        let kept = world
            .get_mut::<Adjusted>(e)
            .map(|mut a| *a = state)
            .is_some();
        if !kept {
            world.insert(e, state);
        }
    }
    for (e, s) in sent {
        let previous = world
            .get::<TickPose>(e)
            .filter(|_| !s.teleported)
            .map_or_else(|| Arc::clone(&s.pose), |p| Arc::clone(&p.0.current));
        let poses = TickPose(TickPoses {
            previous,
            current: s.pose,
            teleported: s.teleported,
        });
        world.insert(e, poses);
        world.insert(e, s.state);
    }
}
