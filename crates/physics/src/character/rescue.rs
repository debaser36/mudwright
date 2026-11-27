//! Where a stuck character goes (ENG-PHYS, Overlap and push-out): the nearest navmesh point
//! within reach where its capsule fits.

use mudwright_core::math::Vec3;
use rapier3d::prelude as rp;

use super::{CharacterSettings, RESCUE_REACH};
use crate::shape::{vec3, vector};
use crate::world::{BodyId, PhysicsWorld, rapier_handle};

/// The radius of the slim capsule along a character's axis that must be clear of static and
/// moving geometry at a rescue point, in meters.
const AXIS_RADIUS: f32 = 0.05;

impl PhysicsWorld {
    /// The navmesh point nearest the character's feet, at most [`RESCUE_REACH`] from them,
    /// where the axis of its capsule, above its step height, is clear of what is solid to it
    /// other than characters, which the push-out separates. That leaves out the navmesh that
    /// Recast builds on the floor inside thick solid boxes. `None` if there is none, or if
    /// `id` is no character.
    pub fn rescue_point(&mut self, id: BodyId) -> Option<Vec3> {
        let h = rapier_handle(id);
        let feet = vec3(self.rapier.bodies.get(h)?.translation());
        let settings = *self.characters.get(&h)?.settings();
        let mut points: Vec<(f32, Vec3)> = self
            .closest_navmesh_points(feet, Vec3::splat(RESCUE_REACH))
            .into_iter()
            .map(|q| (q.distance(feet), q))
            .filter(|(d, _)| *d <= RESCUE_REACH)
            .collect();
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        points
            .into_iter()
            .map(|(_, q)| q)
            .find(|&q| self.fits(h, q, &settings))
    }

    /// Whether a slim capsule along the axis of the character's standing capsule, with its
    /// feet at `feet`, from its step height up, is clear of what is solid to it other than
    /// characters.
    fn fits(&self, h: rp::RigidBodyHandle, feet: Vec3, s: &CharacterSettings) -> bool {
        let (bottom, top) = (s.step_height + AXIS_RADIUS, s.height - AXIS_RADIUS);
        let shape = rp::SharedShape::capsule_y(((top - bottom) * 0.5).max(0.0), AXIS_RADIUS);
        let pose = rp::Pose::from_translation(vector(feet + Vec3::Y * ((bottom + top) * 0.5)));
        let solid = |_: rp::ColliderHandle, co: &rp::Collider| {
            self.touches(h, co)
                && co
                    .parent()
                    .is_none_or(|p| !self.characters.contains_key(&p))
        };
        let queries = self
            .rapier
            .query_pipeline_with_filter(self.solid(h).predicate(&solid));
        queries.intersect_shape(pose, &*shape.0).next().is_none()
    }
}
