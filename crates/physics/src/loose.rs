//! Loose objects at rest and on hold (ENG-PHYS, Loose objects): a held loose object, and one
//! put to sleep by the cap on awake loose objects, is frozen: a fixed body the solver neither
//! moves nor simulates, which acts as a static body to whatever touches it. Rapier sleeps
//! whole islands of touching bodies, so a body in a pile can't sleep on its own; freezing it
//! takes it out of the solver whatever touches it.

use std::sync::Mutex;

use mudwright_core::math::Vec3;
use rapier3d::prelude as rp;

use crate::shape::{vec3, vector};
use crate::world::{BodyId, PhysicsWorld, rapier_handle};

/// The most loose objects awake at once (ENG-PHYS-080).
pub const MAX_AWAKE: usize = 200;

/// Why a loose object is frozen.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Frozen {
    /// Held while an area containing it isn't loaded, with the velocity it goes on with once
    /// released.
    Held { linear: Vec3, angular: Vec3 },
    /// Put to sleep by the cap on awake loose objects, until something touches it.
    Capped,
}

/// The pairs of colliders that started touching in a step: how a capped loose object learns
/// that something touched it.
#[derive(Default)]
pub(crate) struct Touches(Mutex<Vec<(rp::ColliderHandle, rp::ColliderHandle)>>);

impl rp::EventHandler for Touches {
    fn handle_collision_event(
        &self,
        _: &rp::RigidBodySet,
        _: &rp::ColliderSet,
        event: rp::CollisionEvent,
        _: Option<&rp::ContactPair>,
    ) {
        if let rp::CollisionEvent::Started(a, b, flags) = event
            && !flags.contains(rp::CollisionEventFlags::SENSOR)
            && let Ok(mut started) = self.0.lock()
        {
            started.push((a, b));
        }
    }

    fn handle_contact_force_event(
        &self,
        _: f32,
        _: &rp::RigidBodySet,
        _: &rp::ColliderSet,
        _: &rp::ContactPair,
        _: f32,
    ) {
    }

    fn handle_soft_body_tear_event(&self, _: &rp::SoftBodySet, _: &rp::SoftBodyTearEvent) {}
}

impl Touches {
    fn take(&self) -> Vec<(rp::ColliderHandle, rp::ColliderHandle)> {
        self.0
            .lock()
            .map(|mut started| std::mem::take(&mut *started))
            .unwrap_or_default()
    }
}

impl PhysicsWorld {
    /// Sets where the player is: the loose objects farthest from it are the first put to sleep
    /// when more than [`MAX_AWAKE`] would be awake.
    pub fn set_focus(&mut self, focus: Vec3) {
        self.focus = focus;
    }

    /// The number of loose objects awake: neither asleep nor frozen.
    pub fn awake_loose_objects(&self) -> usize {
        self.loose
            .iter()
            .filter(|(h, l)| l.frozen.is_none() && self.rapier.bodies.get(**h).is_some_and(awake))
            .count()
    }

    /// Holds or releases a loose object; false if `h` is none. A held one keeps the velocity
    /// it had, and goes on with it once released, awake.
    pub(crate) fn hold_loose(&mut self, h: rp::RigidBodyHandle, held: bool) -> bool {
        let Some(frozen) = self.loose.get(&h).map(|l| l.frozen) else {
            return false;
        };
        match (frozen, held) {
            (Some(Frozen::Held { .. }), true) | (None | Some(Frozen::Capped), false) => {}
            (Some(Frozen::Held { linear, angular }), false) => self.thaw(h, linear, angular),
            (Some(Frozen::Capped), true) => self.freeze(
                h,
                Frozen::Held {
                    linear: Vec3::ZERO,
                    angular: Vec3::ZERO,
                },
            ),
            (None, true) => {
                let (linear, angular) = self
                    .rapier
                    .bodies
                    .get(h)
                    .filter(|b| !b.is_sleeping())
                    .map_or((Vec3::ZERO, Vec3::ZERO), |b| {
                        (vec3(b.linvel()), vec3(b.angvel()))
                    });
                self.freeze(h, Frozen::Held { linear, angular });
            }
        }
        true
    }

    /// Whether the loose object `h` is held; `None` if it is none.
    pub(crate) fn loose_held(&self, h: rp::RigidBodyHandle) -> Option<bool> {
        self.loose
            .get(&h)
            .map(|l| matches!(l.frozen, Some(Frozen::Held { .. })))
    }

    /// Sets the velocity a held loose object goes on with once released; false if `id` is
    /// no held loose object.
    pub(crate) fn set_held_velocity(&mut self, id: BodyId, linear: Vec3, angular: Vec3) -> bool {
        match self.loose.get_mut(&rapier_handle(id)) {
            Some(l) if matches!(l.frozen, Some(Frozen::Held { .. })) => {
                l.frozen = Some(Frozen::Held { linear, angular });
                true
            }
            _ => false,
        }
    }

    /// Wakes a loose object that the cap put to sleep, at rest; anything else stays as it is.
    pub(crate) fn wake_capped(&mut self, h: rp::RigidBodyHandle) {
        if self
            .loose
            .get(&h)
            .is_some_and(|l| l.frozen == Some(Frozen::Capped))
        {
            self.thaw(h, Vec3::ZERO, Vec3::ZERO);
        }
    }

    fn freeze(&mut self, h: rp::RigidBodyHandle, frozen: Frozen) {
        if let Some(b) = self.rapier.bodies.get_mut(h) {
            b.set_body_type(rp::RigidBodyType::Fixed, true);
            b.set_linvel(rp::Vector::ZERO, false);
            b.set_angvel(rp::Vector::ZERO, false);
        }
        if let Some(l) = self.loose.get_mut(&h) {
            l.frozen = Some(frozen);
        }
    }

    fn thaw(&mut self, h: rp::RigidBodyHandle, linear: Vec3, angular: Vec3) {
        if let Some(b) = self.rapier.bodies.get_mut(h) {
            b.set_body_type(rp::RigidBodyType::Dynamic, true);
            b.set_linvel(vector(linear), true);
            b.set_angvel(vector(angular), true);
            b.wake_up(true);
        }
        if let Some(l) = self.loose.get_mut(&h) {
            l.frozen = None;
        }
    }

    /// Wakes each capped loose object that something moving started touching in the last
    /// step.
    pub(crate) fn wake_touched(&mut self) {
        for (a, b) in self.touches.take() {
            let parent = |c| self.rapier.colliders.get(c).and_then(|co| co.parent());
            let (Some(a), Some(b)) = (parent(a), parent(b)) else {
                continue;
            };
            for (this, other) in [(a, b), (b, a)] {
                let moving = self.rapier.bodies.get(other).is_some_and(|o| !o.is_fixed());
                if moving {
                    self.wake_capped(this);
                }
            }
        }
    }

    /// Puts the awake loose objects farthest from the focus to sleep until at most
    /// [`MAX_AWAKE`] are awake; ties go by body order.
    pub(crate) fn cap_awake(&mut self) {
        let mut awake: Vec<(f32, (u32, u32), rp::RigidBodyHandle)> = self
            .loose
            .iter()
            .filter(|(_, l)| l.frozen.is_none())
            .filter_map(|(&h, _)| {
                let b = self.rapier.bodies.get(h).filter(|b| awake(b))?;
                let d = vec3(b.translation()).distance_squared(self.focus);
                Some((d, h.into_raw_parts(), h))
            })
            .collect();
        if awake.len() <= MAX_AWAKE {
            return;
        }
        awake.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (_, _, h) in awake.split_off(MAX_AWAKE) {
            self.freeze(h, Frozen::Capped);
        }
    }
}

/// Whether a body is a dynamic one that is awake.
fn awake(b: &rp::RigidBody) -> bool {
    b.is_dynamic() && !b.is_sleeping()
}

#[cfg(test)]
mod tests;
