//! Visual effect instances and their simulation (ENG-ANIM, Visual effects). Effects are
//! visual only: [`VisualEffects`] is a world resource outside world state, which no save
//! holds, and its randomness is its own generator, not the simulation's. Instances requested
//! at any time start in the next render-extract, where [`VISUAL_EFFECTS`] advances every
//! instance in reach by the frame's real time step, capped at [`MAX_STEP`], and submits their
//! particle and ribbon batches nearest to the camera first.

use std::collections::VecDeque;
use std::f32::consts::TAU;
use std::sync::Arc;

use mudwright_core::BudgetRow;
use mudwright_core::math::{Quat, Vec3, Vec4};
use mudwright_ecs::{
    Entity, Phase, ScheduleBuilder, TRANSFORM_PROPAGATION_LATE, World, WorldTransform,
};
use mudwright_physics::TerrainField;
use mudwright_render::{InteriorVolume, Particle, ParticleBatch, RibbonBatch, RibbonPoint, Scene};
use mudwright_terrain::Terrain;

use super::systems::Animation;
use super::vfx_def::{Emitter, EntityEffect, VisualEffect, over};
use super::worn::socket_transform;
use crate::extract::drawn;
use crate::random::SimRandom;
use crate::stream::Streaming;

/// The render-extract system that simulates visual effects.
pub const VISUAL_EFFECTS: &str = "visual_effects";
/// The longest time step effects advance by in one frame, in seconds.
pub const MAX_STEP: f32 = 0.1;
/// The live particles one instance has at most.
pub const INSTANCE_PARTICLES: usize = 4_096;
/// Once a frame's live particles reach this many, emitters spawn no more that frame.
pub const FRAME_PARTICLES: usize = 60_000;
/// Beyond this distance from the camera, in meters, emitters spawn at half their rate.
pub const SPAWN_HALF_DISTANCE: f32 = 30.0;

/// Standard gravity in meters per second squared.
const GRAVITY: f32 = 9.81;
/// The visual generator's seed.
const SEED: u64 = 0x7669_7375_616c_6678;

/// Where an effect instance plays.
#[derive(Clone, Debug, PartialEq)]
pub enum EffectPlace {
    /// At a point in world space, with an orientation.
    Point { position: Vec3, rotation: Quat },
    /// On an entity, at its origin or at one of its sockets, which it follows.
    Entity {
        entity: Entity,
        socket: Option<Arc<str>>,
    },
    /// Around the camera, as rain is.
    Camera,
}

/// The looping visual effects an entity's entry lists, which it plays while it is spawned
/// (ENG-ANIM, Visual effects). An entity gets it, and its effects start, when content gives it
/// its components at spawn, including the spawns of a load.
#[derive(Clone, Debug, PartialEq)]
pub struct EntityEffects(pub Arc<[EntityEffect]>);

/// An effect instance, from the time it is requested.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EffectId(u64);

#[derive(Clone, Copy, Debug)]
struct Live {
    position: Vec3,
    velocity: Vec3,
    age: f32,
}

#[derive(Clone, Debug, Default)]
struct Emitting {
    particles: Vec<Live>,
    /// The particles the rate has spawned in part.
    carry: f32,
}

#[derive(Clone, Debug)]
struct Instance {
    id: EffectId,
    effect: Arc<str>,
    def: Arc<VisualEffect>,
    place: EffectPlace,
    /// The time it has simulated for, in seconds.
    age: f32,
    started: bool,
    emitters: Vec<Emitting>,
    /// The trail's points, newest first, with the age each was recorded at.
    trail: VecDeque<(f32, Vec3)>,
    trail_on: bool,
    /// Its origin in the last frame it simulated.
    origin: (Vec3, Quat),
    /// Where it is in this frame for its draw distance, without interpolation or socket.
    seen: Vec3,
}

impl Instance {
    fn live(&self) -> usize {
        self.emitters.iter().map(|e| e.particles.len()).sum()
    }

    fn entity(&self) -> Option<Entity> {
        match self.place {
            EffectPlace::Entity { entity, .. } => Some(entity),
            _ => None,
        }
    }

    /// Starts it again with `def`, from no particles and no trail.
    fn restart(&mut self, def: Arc<VisualEffect>) {
        self.emitters = vec![Emitting::default(); def.emitters.len()];
        self.def = def;
        self.age = 0.0;
        self.started = false;
        self.trail.clear();
    }

    fn finished(&self) -> bool {
        !self.def.looping
            && self.started
            && self.age >= self.def.duration
            && self.live() == 0
            && self.trail.is_empty()
    }
}

#[derive(Clone, Debug)]
enum Op {
    Play(Box<Instance>),
    Stop(Arc<str>, Entity),
}

/// The visual effects playing, a world resource that isn't saved.
#[derive(Clone, Debug)]
pub struct VisualEffects {
    instances: Vec<Instance>,
    ops: Vec<Op>,
    random: SimRandom,
    next: u64,
}

impl Default for VisualEffects {
    fn default() -> Self {
        Self {
            instances: Vec::new(),
            ops: Vec::new(),
            random: SimRandom::seeded(SEED),
            next: 0,
        }
    }
}

impl VisualEffects {
    /// Requests an instance of the effect entry `effect`, which starts in the next
    /// render-extract. A one-shot beyond its draw distance, then or later, is discarded.
    pub fn play(&mut self, effect: &str, def: Arc<VisualEffect>, place: EffectPlace) -> EffectId {
        let id = EffectId(self.next);
        self.next += 1;
        let emitters = vec![Emitting::default(); def.emitters.len()];
        self.ops.push(Op::Play(Box::new(Instance {
            id,
            effect: Arc::from(effect),
            def,
            place,
            age: 0.0,
            started: false,
            emitters,
            trail: VecDeque::new(),
            trail_on: true,
            origin: (Vec3::ZERO, Quat::IDENTITY),
            seen: Vec3::ZERO,
        })));
        id
    }

    /// Stops the entity's looping instances of `effect` in the next render-extract, after the
    /// requests made before this.
    pub fn stop(&mut self, effect: &str, entity: Entity) {
        self.ops.push(Op::Stop(Arc::from(effect), entity));
    }

    /// Restarts every instance of the effect entry `effect`, playing or requested, with a new
    /// definition, as hot reload does (ENG-ANIM, Streaming, hot reload, and failures).
    pub fn restart(&mut self, effect: &str, def: &Arc<VisualEffect>) {
        let pending = self.ops.iter_mut().filter_map(|op| match op {
            Op::Play(i) => Some(&mut **i),
            Op::Stop(..) => None,
        });
        for i in self.instances.iter_mut().chain(pending) {
            if &*i.effect == effect {
                i.restart(Arc::clone(def));
            }
        }
    }

    /// Switches an instance's trail on or off; while it is off, the trail records no points.
    pub fn set_trail(&mut self, id: EffectId, on: bool) {
        let pending = self.ops.iter_mut().filter_map(|op| match op {
            Op::Play(i) => Some(&mut **i),
            Op::Stop(..) => None,
        });
        for i in self.instances.iter_mut().chain(pending) {
            if i.id == id {
                i.trail_on = on;
            }
        }
    }

    /// Whether an instance is requested or playing.
    pub fn is_playing(&self, id: EffectId) -> bool {
        self.instances.iter().any(|i| i.id == id)
            || self
                .ops
                .iter()
                .any(|op| matches!(op, Op::Play(i) if i.id == id))
    }

    /// An instance's live particles, if it is playing.
    pub fn live_particles(&self, id: EffectId) -> Option<usize> {
        self.instances
            .iter()
            .find(|i| i.id == id)
            .map(Instance::live)
    }

    /// The instances playing.
    pub fn playing(&self) -> usize {
        self.instances.len()
    }

    /// The effects playing on an entity, one name per instance, in the order they started.
    pub fn playing_on(&self, entity: Entity) -> Vec<&str> {
        self.instances
            .iter()
            .filter(|i| i.entity() == Some(entity))
            .map(|i| &*i.effect)
            .collect()
    }
}

/// Puts the [`VisualEffects`] resource in the world, and an empty [`Scene`] if it has none,
/// registers [`EntityEffects`], and adds [`VISUAL_EFFECTS`] to render-extract, after the late
/// transform propagation.
pub fn register_visual_effects(world: &mut World, schedule: &mut ScheduleBuilder) {
    world.register_transient::<EntityEffects>("entity_effects");
    world.insert_resource(VisualEffects::default());
    if !world.contains_resource::<Scene>() {
        world.insert_resource(Scene::new());
    }
    schedule
        .add(Phase::RenderExtract, VISUAL_EFFECTS, |world, _| {
            simulate(world);
        })
        .after(TRANSFORM_PROPAGATION_LATE)
        .counts_toward(BudgetRow::Vfx);
}

/// Starts the looping effects a newly spawned entity's entry lists, with the definitions
/// `def` gives, unless it has started them already. Does nothing in a world without visual
/// effects.
pub(crate) fn start_entity_effects(
    world: &mut World,
    e: Entity,
    effects: &[EntityEffect],
    def: impl Fn(&str) -> Option<Arc<VisualEffect>>,
) {
    if effects.is_empty()
        || !world.contains_resource::<VisualEffects>()
        || world.has::<EntityEffects>(e)
    {
        return;
    }
    let mut fx = world.resource_mut::<VisualEffects>();
    for x in effects {
        match def(&x.effect) {
            Some(d) => {
                let place = EffectPlace::Entity {
                    entity: e,
                    socket: x.socket.clone(),
                };
                fx.play(&x.effect, d, place);
            }
            None => log::warn!("no visual effect `{}` to play on {e:?}", x.effect),
        }
    }
    drop(fx);
    world.insert(e, EntityEffects(effects.into()));
}

/// The ground particles are removed below: the scene's terrain while it still has its grid,
/// or else the height field physics holds.
pub(super) enum Ground<'a> {
    Grid(&'a Terrain),
    Field(&'a TerrainField),
    None,
}

impl Ground<'_> {
    pub(super) fn height(&self, p: Vec3) -> Option<f32> {
        match self {
            Self::Grid(t) => {
                let gx = (p.x - t.origin[0]) / t.spacing;
                let gz = (p.z - t.origin[1]) / t.spacing;
                let (cx, cz) = (t.cells_x() as f32, t.cells_z() as f32);
                let inside = (0.0..=cx).contains(&gx) && (0.0..=cz).contains(&gz);
                (inside && !t.is_hole(gx as u32, gz as u32)).then(|| t.ground_height(gx, gz))
            }
            Self::Field(f) => f.height_at(p.x, p.z),
            Self::None => None,
        }
    }

    fn below(&self, p: Vec3) -> bool {
        self.height(p).is_some_and(|h| p.y < h)
    }
}

/// Where an instance is for its draw distance: its entity's world transform of the last tick,
/// a cheap stand-in for the origin; `None` once its entity is gone.
fn seen(world: &World, camera: Vec3, place: &EffectPlace) -> Option<Vec3> {
    match place {
        EffectPlace::Point { position, .. } => Some(*position),
        EffectPlace::Camera => Some(camera),
        EffectPlace::Entity { entity, .. } => {
            Some(world.get::<WorldTransform>(*entity)?.get().translation)
        }
    }
}

/// An instance's origin in this frame; `None` once its entity is gone.
fn origin(
    world: &World,
    anim: Option<&mut Animation>,
    factor: f32,
    camera: Vec3,
    place: &EffectPlace,
) -> Option<(Vec3, Quat)> {
    match place {
        EffectPlace::Point { position, rotation } => Some((*position, *rotation)),
        EffectPlace::Camera => Some((camera, Quat::IDENTITY)),
        EffectPlace::Entity { entity, socket } => {
            let t = drawn(world, *entity, factor)?;
            let local = socket
                .as_deref()
                .zip(anim)
                .and_then(|(name, anim)| socket_transform(world, anim, *entity, name));
            Some(match local {
                Some(s) => (
                    t.translation + t.rotation * (s.translation * t.scale),
                    t.rotation * s.rotation,
                ),
                None => (t.translation, t.rotation),
            })
        }
    }
}

/// A direction in a cone around `axis`, uniform over the cone's cap.
fn cone(axis: Vec3, spread: f32, random: &mut SimRandom) -> Vec3 {
    let axis = axis.try_normalize().unwrap_or(Vec3::Y);
    let cos = random.range(spread.clamp(0.0, 180.0).to_radians().cos(), 1.0);
    let sin = (1.0 - cos * cos).max(0.0).sqrt();
    let phi = random.range(0.0, TAU);
    Quat::from_rotation_arc(Vec3::Y, axis) * Vec3::new(sin * phi.cos(), cos, sin * phi.sin())
}

fn spawn(e: &Emitter, origin: (Vec3, Quat), random: &mut SimRandom) -> Live {
    let b = e.spawn_box * 0.5;
    let offset = Vec3::new(
        random.range(-b.x, b.x),
        random.range(-b.y, b.y),
        random.range(-b.z, b.z),
    );
    let velocity = cone(e.direction, e.spread, random) * e.speed;
    let (position, velocity) = if e.world_space {
        (origin.0 + origin.1 * offset, origin.1 * velocity)
    } else {
        (offset, velocity)
    };
    Live {
        position,
        velocity,
        age: 0.0,
    }
}

fn placed(e: &Emitter, origin: (Vec3, Quat), p: &Live) -> Vec3 {
    if e.world_space {
        p.position
    } else {
        origin.0 + origin.1 * p.position
    }
}

/// Advances every instance in reach by the frame's time step and submits its batches.
pub(super) fn simulate(world: &mut World) {
    let Some(mut fx) = world
        .try_resource_mut::<VisualEffects>()
        .map(|mut f| std::mem::take(&mut *f))
    else {
        return;
    };
    let mut scene = world.resource_mut::<Scene>();
    let dt = scene.frame_seconds.clamp(0.0, MAX_STEP);
    let (factor, camera) = (scene.interpolation, scene.camera.position);
    let volumes: Vec<InteriorVolume> = scene.volumes().cloned().collect();
    let terrain = scene.terrain.clone();
    let streaming = world.try_resource::<Streaming>();
    let ground = match (terrain.as_deref(), streaming.as_deref()) {
        (Some(t), _) if t.grid().is_some() => Ground::Grid(t),
        (_, Some(s)) => s.ground_field().map_or(Ground::None, Ground::Field),
        _ => Ground::None,
    };
    let mut anim = world.try_resource_mut::<Animation>();

    // Requests and stops, in the order they were made.
    for op in std::mem::take(&mut fx.ops) {
        match op {
            Op::Play(i) => {
                if seen(world, camera, &i.place).is_some() {
                    fx.instances.push(*i);
                }
            }
            Op::Stop(effect, entity) => fx
                .instances
                .retain(|i| !(i.def.looping && i.effect == effect && i.entity() == Some(entity))),
        }
    }
    // A looping instance ends with its entity, a one-shot detaches where it was.
    fx.instances
        .retain_mut(|i| match seen(world, camera, &i.place) {
            Some(at) => {
                i.seen = at;
                true
            }
            None if i.def.looping => false,
            None => {
                let position = if i.started { i.origin.0 } else { i.seen };
                i.place = EffectPlace::Point {
                    position,
                    rotation: i.origin.1,
                };
                i.seen = position;
                true
            }
        });
    // A one-shot beyond its draw distance is discarded, at its start or later.
    fx.instances.retain(|i| {
        i.def.looping
            || i.place == EffectPlace::Camera
            || i.seen.distance(camera) <= i.def.draw_distance
    });

    // The instances in reach, nearest first, those around the camera last. One on an entity
    // that is carried without a worn form has no world presence, so it waits like one out of
    // reach (ENG-ANIM, Visual effects).
    let carried = |i: &Instance| {
        i.entity()
            .zip(streaming.as_deref())
            .is_some_and(|(e, s)| crate::models::carried(world, s, e))
    };
    let mut order: Vec<(bool, f32, usize)> = fx
        .instances
        .iter()
        .enumerate()
        .filter(|(_, i)| !carried(i))
        .map(|(k, i)| (i.place == EffectPlace::Camera, i.seen.distance(camera), k))
        .filter(|&(cam, d, k)| cam || d <= fx.instances[k].def.draw_distance)
        .collect();
    order.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    for &(.., k) in &order {
        let i = &mut fx.instances[k];
        if let Some(at) = origin(world, anim.as_deref_mut(), factor, camera, &i.place) {
            i.origin = at;
        }
    }

    // Aging and motion.
    for &(_, _, k) in &order {
        let i = &mut fx.instances[k];
        i.age += dt;
        for (e, s) in i.def.emitters.iter().zip(&mut i.emitters) {
            let down = Vec3::new(0.0, -GRAVITY * e.gravity, 0.0);
            let g = if e.world_space {
                down
            } else {
                i.origin.1.inverse() * down
            };
            let damp = (-e.drag * dt).exp();
            s.particles.retain_mut(|p| {
                p.age += dt;
                p.velocity = (p.velocity + g * dt) * damp;
                p.position += p.velocity * dt;
                p.age < e.lifetime
            });
        }
    }

    // Spawning, within the instance's and the frame's limits.
    let mut budget = FRAME_PARTICLES.saturating_sub(
        order
            .iter()
            .map(|&(.., k)| fx.instances[k].live())
            .sum::<usize>(),
    );
    for &(cam, d, k) in &order {
        let i = &mut fx.instances[k];
        let def = Arc::clone(&i.def);
        let window = if def.looping {
            dt
        } else {
            (def.duration.min(i.age) - (i.age - dt).min(def.duration)).max(0.0)
        };
        let scale = if !cam && d > SPAWN_HALF_DISTANCE {
            0.5
        } else {
            1.0
        };
        let mut live = i.live();
        for (e, s) in def.emitters.iter().zip(&mut i.emitters) {
            let mut room = INSTANCE_PARTICLES.saturating_sub(live).min(budget);
            let burst = if i.started {
                0
            } else {
                (e.burst as usize).min(room)
            };
            room -= burst;
            s.carry += e.rate * scale * window;
            let rated = (s.carry.max(0.0) as usize).min(room);
            s.carry = (s.carry - rated as f32).min(INSTANCE_PARTICLES as f32);
            for _ in 0..burst + rated {
                s.particles.push(spawn(e, i.origin, &mut fx.random));
            }
            live += burst + rated;
            budget -= burst + rated;
        }
        i.started = true;
    }

    // Removal below the ground and inside interior volumes, where the origin isn't.
    for &(cam, _, k) in &order {
        let i = &mut fx.instances[k];
        let at = i.origin;
        let below = !cam && ground.below(at.0);
        let outside: Vec<&InteriorVolume> = volumes
            .iter()
            .filter(|v| cam || !v.contains(at.0))
            .collect();
        for (e, s) in i.def.emitters.iter().zip(&mut i.emitters) {
            s.particles.retain(|p| {
                let w = placed(e, at, p);
                !(!below && ground.below(w)) && !outside.iter().any(|v| v.contains(w))
            });
        }
    }

    // Trails record the origin while they are on, and keep their last `length` seconds.
    for &(.., k) in &order {
        let i = &mut fx.instances[k];
        let Some(t) = &i.def.trail else {
            continue;
        };
        let recording = i.def.looping || i.age - dt < i.def.duration;
        if i.trail_on && recording {
            i.trail.push_front((i.age, i.origin.0));
        }
        while i
            .trail
            .back()
            .is_some_and(|(at, _)| i.age - at > t.length + 1.0e-4)
        {
            i.trail.pop_back();
        }
    }

    for &(.., k) in &order {
        let i = &fx.instances[k];
        for (e, s) in i.def.emitters.iter().zip(&i.emitters) {
            if s.particles.is_empty() {
                continue;
            }
            let particles = s
                .particles
                .iter()
                .map(|p| {
                    let life = p.age / e.lifetime;
                    Particle {
                        position: placed(e, i.origin, p),
                        size: over(&e.size, life, |a, b, t| a + (b - a) * t).unwrap_or(0.0),
                        color: over(&e.color, life, Vec4::lerp).unwrap_or(Vec4::ONE),
                    }
                })
                .collect();
            scene.submit_particles(ParticleBatch {
                particles,
                material: None,
            });
        }
        if let Some(t) = &i.def.trail
            && i.trail.len() >= 2
        {
            let strip = i
                .trail
                .iter()
                .map(|&(at, position)| RibbonPoint {
                    position,
                    width: t.width,
                    color: over(&t.color, (i.age - at) / t.length, Vec4::lerp).unwrap_or(Vec4::ONE),
                })
                .collect();
            scene.submit_ribbons(RibbonBatch {
                strips: vec![strip],
                material: None,
            });
        }
    }
    fx.instances.retain(|i| !i.finished());
    drop((scene, streaming, anim));
    *world.resource_mut::<VisualEffects>() = fx;
}
