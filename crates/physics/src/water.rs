//! Water bodies (ENG-PHYS, Water and swimming): sensor volumes with a surface height, the
//! depth characters wade and swim in, and the buoyancy that floats loose objects.

use mudwright_core::math::Vec3;
use rapier3d::prelude as rp;

use crate::layers::Layer;
use crate::loose::Frozen;
use crate::shape::{Pose, Shape, ShapeError, vector};
use crate::world::{BodyDesc, BodyId, BodyKind, DEFAULT_MASS, Owner, PhysicsWorld, rapier_handle};

/// The density of water, in kg/m³.
pub const WATER_DENSITY: f32 = 1000.0;

/// A character swims once the surface is above this share of its standing capsule height,
/// measured from the capsule's lowest point: the swim depth.
pub const SWIM_DEPTH: f32 = 0.7;

/// How far a swimmer's capsule top floats above the surface, at most, in meters.
pub const FLOAT_HEIGHT: f32 = 0.2;

/// The linear and angular damping of a fully submerged loose object, in 1/s; a partly
/// submerged one gets its submerged share of it. A dense crate sinks at a few m/s.
const WATER_DRAG: f32 = 2.0;

/// The damping that an object floating half under water gets from the waves it makes, in
/// 1/s; less at other shares. It settles a floating object within seconds.
const SURFACE_DRAG: f32 = 6.0;

/// How far above a capsule's lowest point, and below a surface, water is looked for, in
/// meters: a floor and the bottom of a water body's shape often meet at the feet.
const WET: f32 = 0.05;

/// Everything a new water body needs.
#[derive(Clone, PartialEq, Debug)]
pub struct WaterDesc {
    /// Where it is.
    pub pose: Pose,
    /// Its shapes, each placed in the body's space: primitives or convex hulls
    /// (ENG-PHYS-065). The water fills them up to the surface.
    pub parts: Vec<(Pose, Shape)>,
    /// The uniform scale of its world transform.
    pub scale: f32,
    /// The height of its surface, in region space.
    pub surface: f32,
    /// What query hits on it name.
    pub owner: Owner,
}

/// A loose object's volume per collider, which buoyancy needs (ENG-PHYS, Water and swimming),
/// and why it is frozen, if it is (ENG-PHYS, Loose objects).
pub(crate) struct Loose {
    pub(crate) mass: f32,
    volume: f32,
    parts: Vec<(rp::ColliderHandle, f32)>,
    pub(crate) frozen: Option<Frozen>,
}

impl Loose {
    /// The loose object of `mass` whose colliders are `colliders`.
    pub(crate) fn new(
        world: &rp::PhysicsWorld,
        mass: f32,
        colliders: &[rp::ColliderHandle],
    ) -> Self {
        let parts: Vec<_> = colliders
            .iter()
            .filter_map(|&c| {
                let co = world.colliders.get(c)?;
                Some((c, co.shape().mass_properties(1.0).mass()))
            })
            .collect();
        Loose {
            mass,
            volume: parts.iter().map(|(_, v)| v).sum(),
            parts,
            frozen: None,
        }
    }
}

impl PhysicsWorld {
    /// Adds a water body: a static sensor on the water layer, filled up to `desc.surface`.
    pub fn add_water(&mut self, desc: WaterDesc) -> Result<BodyId, ShapeError> {
        let id = self.add_body(BodyDesc {
            kind: BodyKind::Static,
            pose: desc.pose,
            parts: desc.parts,
            scale: desc.scale,
            layer: Layer::WATER,
            owner: desc.owner,
            mass: DEFAULT_MASS,
        })?;
        self.waters.insert(rapier_handle(id), desc.surface);
        self.note_nav_change(rapier_handle(id));
        Ok(id)
    }

    /// Moves a water body's surface to `surface`, in region space, waking the loose objects in
    /// it. Characters follow from the next move.
    pub fn set_water_surface(&mut self, id: BodyId, surface: f32) {
        let Some(s) = self.waters.get_mut(&rapier_handle(id)) else {
            return;
        };
        *s = surface;
        self.note_nav_change(rapier_handle(id));
        for (body, _) in self.detected(id) {
            let h = rapier_handle(body);
            if self.loose.get(&h).is_some_and(|l| l.frozen.is_none())
                && let Some(b) = self.rapier.bodies.get_mut(h)
            {
                b.wake_up(true);
            }
        }
    }

    /// The height of a water body's surface; `None` if `id` is no water body.
    pub fn water_surface(&self, id: BodyId) -> Option<f32> {
        self.waters.get(&rapier_handle(id)).copied()
    }

    /// The surface of the water `point` lies in: the highest surface of the water bodies that
    /// hold it below their surfaces; `None` out of water.
    pub fn water_over(&self, point: Vec3) -> Option<f32> {
        self.surface_at(point).filter(|&surface| surface > point.y)
    }

    /// The highest surface of the water bodies whose water lies at or below `point`: the
    /// point itself, or for a point above a surface, the point just below it.
    pub(crate) fn surface_at(&self, point: Vec3) -> Option<f32> {
        let mut highest: Option<f32> = None;
        for (&h, &surface) in &self.waters {
            let Some(body) = self.rapier.bodies.get(h) else {
                continue;
            };
            let probe = vector(Vec3::new(point.x, point.y.min(surface - WET), point.z));
            let inside = body
                .colliders()
                .iter()
                .filter_map(|&c| self.rapier.colliders.get(c))
                .any(|co| co.shape().contains_point(co.position(), probe));
            if inside {
                highest = Some(highest.map_or(surface, |s| s.max(surface)));
            }
        }
        highest
    }

    /// The surface of the water around a capsule's lowest point at `feet`, or below it.
    pub(crate) fn surface_over(&self, feet: Vec3) -> Option<f32> {
        self.surface_at(feet + Vec3::Y * WET)
    }

    /// How deep the water is over a capsule's lowest point at `feet`; zero out of water.
    pub(crate) fn depth(&self, feet: Vec3) -> f32 {
        self.surface_over(feet)
            .map_or(0.0, |s| (s - feet.y).max(0.0))
    }

    /// Gives each awake loose object in water the lift of the water it displaces, and the
    /// water's drag: physics step P4, before the solver. A loose object less dense than water
    /// floats (ENG-PHYS-055).
    pub(crate) fn float_loose_objects(&mut self) {
        let dt = self.rapier.integration_parameters.dt;
        let gravity = -self.rapier.gravity.y;
        let mut changes = Vec::new();
        for (&h, loose) in &self.loose {
            let Some(body) = self.rapier.bodies.get(h) else {
                continue;
            };
            if body.is_sleeping()
                || loose.frozen.is_some()
                || loose.volume <= 0.0
                || loose.mass <= 0.0
            {
                continue;
            }
            let mut submerged = 0.0;
            for &(c, volume) in &loose.parts {
                let Some(co) = self.rapier.colliders.get(c) else {
                    continue;
                };
                let aabb = co.compute_aabb();
                let center = (aabb.mins + aabb.maxs) * 0.5;
                let Some(surface) = self.surface_at(Vec3::new(center.x, center.y, center.z)) else {
                    continue;
                };
                let height = aabb.maxs.y - aabb.mins.y;
                if height > 0.0 {
                    submerged += volume * ((surface - aabb.mins.y) / height).clamp(0.0, 1.0);
                }
            }
            let lift = WATER_DENSITY * gravity * submerged / loose.mass * dt;
            let share = (submerged / loose.volume).clamp(0.0, 1.0);
            let drag = WATER_DRAG * share + SURFACE_DRAG * 4.0 * share * (1.0 - share);
            changes.push((h, lift, drag));
        }
        for (h, lift, drag) in changes {
            if let Some(b) = self.rapier.bodies.get_mut(h) {
                if lift > 0.0 {
                    b.set_linvel(b.linvel() + rp::Vector::Y * lift, false);
                }
                b.set_linear_damping(drag);
                b.set_angular_damping(drag);
            }
        }
    }
}

#[cfg(test)]
mod tests;
