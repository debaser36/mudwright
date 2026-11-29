//! The lift out of ground that rose around a character (ENG-PHYS, Overlap and push-out). The
//! terrain's height field is a surface, not a solid, so a capsule wholly beneath it touches
//! nothing, and one partly beneath it could be pushed out downward. When a hot reload raises
//! the terrain around a character (ENG-TER, Hot reload), the world layer names the characters
//! now inside the ground, and each rises straight up onto the new surface at the push-out's
//! speed, taking no gravity and no intent until it is there.

use mudwright_core::math::Vec3;
use rapier3d::prelude as rp;

use super::{MAX_PUSH_OUT_SPEED, MovementMode, SKIN};
use crate::shape::vec3;
use crate::world::{BodyId, PhysicsWorld, rapier_handle};

impl PhysicsWorld {
    /// Raises a character out of ground that rose around it: from its next move, its feet rise
    /// straight up until they are the controller's skin above `height`, at most [`MAX_PUSH_OUT_SPEED`],
    /// with no gravity and no intent, and it stands there once they are. Its moves count as
    /// overlapping until then, so one buried too deep for 2 s is reported stuck; a teleport
    /// ends the lift.
    pub fn lift_character(&mut self, id: BodyId, height: f32) {
        if let Some(c) = self.characters.get_mut(&rapier_handle(id)) {
            c.lift = Some(height + SKIN);
        }
    }

    /// Whether the character is being lifted.
    pub(super) fn lifting(&self, h: rp::RigidBodyHandle) -> bool {
        self.characters.get(&h).is_some_and(|c| c.lift.is_some())
    }

    /// This tick's push of a lifted character: up to its lift's height, at most the push-out's
    /// speed.
    pub(super) fn lift_push(&self, h: rp::RigidBodyHandle) -> Option<Vec3> {
        let target = self.characters.get(&h)?.lift?;
        let feet = vec3(self.rapier.bodies.get(h)?.translation());
        let limit = MAX_PUSH_OUT_SPEED * self.rapier.integration_parameters.dt;
        Some(Vec3::Y * (target - feet.y).clamp(0.0, limit))
    }

    /// Moves a lifted character by its push alone; once its feet reach the lift's height, it
    /// stands on the ground beneath them, if there is any, or falls.
    pub(super) fn rise(&mut self, h: rp::RigidBodyHandle, push: Vec3) {
        let Some(body) = self.rapier.bodies.get(h) else {
            return;
        };
        let (feet, facing) = (vec3(body.translation()) + push, *body.rotation());
        self.set_feet(h, feet, facing);
        let reached = self
            .characters
            .get(&h)
            .and_then(|c| c.lift)
            .is_none_or(|target| feet.y >= target - 1.0e-4);
        let ground = if reached { self.ground(h, feet) } else { None };
        let Some(c) = self.characters.get_mut(&h) else {
            return;
        };
        c.state.vertical_speed = 0.0;
        c.state.mode = MovementMode::Falling;
        c.state.ground = None;
        if reached {
            c.lift = None;
            if ground.is_some() {
                c.state.mode = MovementMode::Grounded;
                c.state.ground = ground;
            }
        }
    }
}
