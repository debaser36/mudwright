//! Moving platforms (ENG-PHYS, Moving platforms): kinematic bodies that code or effects move
//! toward a target pose. In P1 a platform sweeps toward its target and its colliders take the
//! pose it reaches, so riders take that pose in P3; the solver moves the body itself in P4,
//! at the speed that carries and pushes loose objects. A platform that meets a character or
//! loose object it doesn't carry stops or crushes, by its blocked mode.

use mudwright_core::math::Vec3;
use parry3d::bounding_volume::BoundingVolume;
use parry3d::query::{
    DefaultQueryDispatcher, NonlinearRigidMotion, PersistentQueryDispatcher, QueryDispatcher,
    ShapeCastOptions,
};
use rapier3d::prelude as rp;

use crate::character::{PROBE, SKIN};
use crate::shape::{Pose, to_pose, vec3};
use crate::world::{BodyId, PhysicsWorld, body_id, rapier_handle};

/// What a platform does when it meets a character or loose object it doesn't carry.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum BlockedMode {
    /// It stops where it would touch, reports blocked, and goes on once clear.
    #[default]
    Stop,
    /// It moves to its target, pushing what it meets, and crushes what is pinned.
    Crush,
}

/// A platform in crush mode pinned a character or loose object against something solid. The
/// two don't collide until they separate.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Crushed {
    /// The platform.
    pub platform: BodyId,
    /// The character or loose object it pinned.
    pub body: BodyId,
}

/// The share of a motion that an obstacle must face to stop it: an obstacle the motion only
/// slides along, such as the floor under a sideways push, doesn't stop it.
const FACING: f32 = 0.25;

#[derive(Default)]
pub(crate) struct Platform {
    mode: BlockedMode,
    target: Option<rp::Pose>,
    blocked: bool,
    /// The pose before and after this tick's P1 move, until the solver step.
    pub(crate) moved: Option<(rp::Pose, rp::Pose)>,
    /// The linear and angular velocity of the last step's move.
    pub(crate) velocity: (Vec3, Vec3),
}

/// Platforms and the bodies they pinned: the pairs that don't collide until they separate.
/// As the solver's hook, it keeps such a pair's contacts out of the solver.
#[derive(Default)]
pub(crate) struct CrushedPairs(Vec<(rp::RigidBodyHandle, rp::RigidBodyHandle)>);

impl CrushedPairs {
    /// Whether `a` and `b` are a crushed pair, in either order.
    pub(crate) fn contains(&self, a: rp::RigidBodyHandle, b: rp::RigidBodyHandle) -> bool {
        self.0
            .iter()
            .any(|&(p, q)| (p == a && q == b) || (p == b && q == a))
    }

    /// Drops every pair with `h`.
    pub(crate) fn forget(&mut self, h: rp::RigidBodyHandle) {
        self.0.retain(|&(p, q)| p != h && q != h);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl rp::PhysicsHooks for CrushedPairs {
    fn filter_contact_pair(&self, context: &rp::PairFilterContext) -> Option<rp::SolverFlags> {
        match (context.rigid_body1, context.rigid_body2) {
            (Some(a), Some(b)) if self.contains(a, b) => None,
            _ => Some(rp::SolverFlags::default()),
        }
    }
}

impl PhysicsWorld {
    /// Sets the blocked mode of the platform `id`, a kinematic body; [`BlockedMode::Stop`]
    /// until set.
    pub fn set_blocked_mode(&mut self, id: BodyId, mode: BlockedMode) {
        if let Some(p) = self.platforms.get_mut(&rapier_handle(id)) {
            p.mode = mode;
        }
    }

    /// Gives the platform `id`, a kinematic body, the pose to move to in the next
    /// [`Self::move_platforms`]. It keeps moving toward it until it gets there.
    pub fn set_platform_target(&mut self, id: BodyId, target: Pose) {
        if let Some(p) = self.platforms.get_mut(&rapier_handle(id)) {
            p.target = Some(to_pose(target));
        }
    }

    /// Whether the platform stopped short of its target in the last [`Self::move_platforms`],
    /// at a character or loose object it doesn't carry; `None` if `id` is no platform.
    pub fn platform_blocked(&self, id: BodyId) -> Option<bool> {
        self.platforms.get(&rapier_handle(id)).map(|p| p.blocked)
    }

    /// The crushed events since the last call, in the order they happened.
    pub fn take_crushed(&mut self) -> Vec<Crushed> {
        std::mem::take(&mut self.crushes)
    }

    /// Moves each platform toward its target: the platform part of physics step P1. One in
    /// stop mode stops where it would touch a character or loose object it doesn't carry; one
    /// in crush mode moves to its target, and crushes the loose objects it would push into
    /// something solid. Queries see each platform at its new pose from here on.
    pub fn move_platforms(&mut self) {
        let pairs = std::mem::take(&mut self.crushed.0);
        self.crushed.0 = pairs
            .into_iter()
            .filter(|&(p, b)| self.overlapping(p, b))
            .collect();
        let mut order: Vec<_> = self.platforms.keys().copied().collect();
        order.sort_unstable_by_key(|h| h.into_raw_parts());
        for h in order {
            let (Some(p), Some(body)) = (self.platforms.get(&h), self.rapier.bodies.get(h)) else {
                continue;
            };
            let Some(target) = p.target else {
                continue;
            };
            let (from, mode) = (*body.position(), p.mode);
            // The loose objects resting on it that the cap put to sleep go with it.
            for o in self.carried(h) {
                self.wake_capped(o);
            }
            let (to, blocked) = match mode {
                BlockedMode::Crush => (target, false),
                BlockedMode::Stop => match self.sweep(h, &from, &target) {
                    Some(t) => (motion(&from, &target).position_at_time(t), true),
                    None => (target, false),
                },
            };
            if let Some(b) = self.rapier.bodies.get_mut(h) {
                b.set_next_kinematic_position(to);
            }
            if let Some(p) = self.platforms.get_mut(&h) {
                p.blocked = blocked;
                p.moved = Some((from, to));
                if !blocked {
                    p.target = None;
                }
            }
            self.place_colliders(h, to);
            if mode == BlockedMode::Crush {
                self.crush_loose_objects(h, &from, &to);
            }
        }
    }

    /// The platform's move this tick, between P1 and the solver step, and its blocked mode.
    pub(crate) fn platform_move(
        &self,
        h: rp::RigidBodyHandle,
    ) -> Option<(rp::Pose, rp::Pose, BlockedMode)> {
        let p = self.platforms.get(&h)?;
        p.moved.map(|(from, to)| (from, to, p.mode))
    }

    /// The platforms in crush mode that moved this tick, in body order.
    pub(crate) fn crushing(&self) -> Vec<rp::RigidBodyHandle> {
        let mut out: Vec<_> = self
            .platforms
            .iter()
            .filter(|(_, p)| p.mode == BlockedMode::Crush && p.moved.is_some())
            .map(|(&h, _)| h)
            .collect();
        out.sort_unstable_by_key(|h| h.into_raw_parts());
        out
    }

    /// Records that the platform `p` pinned `body`, once per pair.
    pub(crate) fn crush(&mut self, p: rp::RigidBodyHandle, body: rp::RigidBodyHandle) {
        if !self.crushed.contains(p, body) {
            self.crushed.0.push((p, body));
            self.crushes.push(Crushed {
                platform: body_id(p),
                body: body_id(body),
            });
        }
    }

    /// Whether any collider of `a` overlaps any collider of `b`, where their colliders are.
    pub(crate) fn overlapping(&self, a: rp::RigidBodyHandle, b: rp::RigidBodyHandle) -> bool {
        let (Some(a), Some(b)) = (self.rapier.bodies.get(a), self.rapier.bodies.get(b)) else {
            return false;
        };
        a.colliders().iter().any(|&ca| {
            b.colliders().iter().any(|&cb| {
                let (Some(ca), Some(cb)) =
                    (self.rapier.colliders.get(ca), self.rapier.colliders.get(cb))
                else {
                    return false;
                };
                let pos12 = ca.position().inv_mul(cb.position());
                DefaultQueryDispatcher
                    .intersection_test(&pos12, ca.shape(), cb.shape())
                    .is_ok_and(|i| i.intersecting)
            })
        })
    }

    /// What the platform `h` carries: the characters standing on it, and the loose objects
    /// resting on it.
    fn carried(&self, h: rp::RigidBodyHandle) -> Vec<rp::RigidBodyHandle> {
        let mut out: Vec<_> = self
            .characters
            .iter()
            .filter(|(_, c)| c.stands_on() == Some(h))
            .map(|(&c, _)| c)
            .collect();
        let Some(body) = self.rapier.bodies.get(h) else {
            return out;
        };
        let loose = |_: rp::ColliderHandle, co: &rp::Collider| {
            co.parent().is_some_and(|o| self.loose.contains_key(&o))
        };
        let queries = self
            .rapier
            .query_pipeline_with_filter(rp::QueryFilter::new().predicate(&loose));
        let mut manifolds = Vec::new();
        for &c in body.colliders() {
            let Some(co) = self.rapier.colliders.get(c) else {
                continue;
            };
            let aabb = co.compute_aabb().loosened(PROBE);
            for (_, other) in queries.intersect_aabb_conservative(aabb) {
                let Some(o) = other.parent() else {
                    continue;
                };
                manifolds.clear();
                let pos12 = co.position().inv_mul(other.position());
                let found = DefaultQueryDispatcher.contact_manifolds(
                    &pos12,
                    co.shape(),
                    other.shape(),
                    PROBE,
                    &mut manifolds,
                    &mut None,
                );
                // Resting on it: touching it from above.
                let above = found.is_ok()
                    && manifolds
                        .iter()
                        .any(|m: &parry3d::query::ContactManifold<(), ()>| {
                            !m.points.is_empty() && (co.position().rotation * m.local_n1).y > 0.5
                        });
                if above && !out.contains(&o) {
                    out.push(o);
                }
            }
        }
        out
    }

    /// Sweeps the platform `h` from `from` toward `to`: the share of the motion it makes
    /// before it would touch a character or loose object it doesn't carry, stopping
    /// [`SKIN`] short; `None` if nothing is in the way.
    fn sweep(&self, h: rp::RigidBodyHandle, from: &rp::Pose, to: &rp::Pose) -> Option<f32> {
        let carried = self.carried(h);
        let body = self.rapier.bodies.get(h)?;
        let motion = motion(from, to);
        let blocking = |_: rp::ColliderHandle, co: &rp::Collider| {
            co.parent().is_some_and(|o| {
                (self.characters.contains_key(&o) || self.loose.contains_key(&o))
                    && !carried.contains(&o)
                    && !self.crushed.contains(h, o)
            })
        };
        let mut first: Option<f32> = None;
        // The farthest any point of the platform moves, at most.
        let mut reach = motion.linvel.length();
        for &c in body.colliders() {
            let Some(co) = self.rapier.colliders.get(c) else {
                continue;
            };
            let local = co.position_wrt_parent().copied().unwrap_or_default();
            let sphere = co.shape().compute_local_bounding_sphere();
            let radius = (local * sphere.center).length() + sphere.radius;
            reach = reach.max(motion.linvel.length() + motion.angvel.length() * radius);
            let aabb = co
                .shape()
                .compute_aabb(&(*from * local))
                .merged(&co.shape().compute_aabb(&(*to * local)))
                .loosened(SKIN);
            let filter = rp::QueryFilter::new()
                .exclude_sensors()
                .exclude_rigid_body(h)
                .groups(co.collision_groups())
                .predicate(&blocking);
            let queries = self.rapier.query_pipeline_with_filter(filter);
            let moving = motion.prepend(local);
            for (_, other) in queries.intersect_aabb_conservative(aabb) {
                let still = NonlinearRigidMotion::constant_position(*other.position());
                let Ok(Some(hit)) = DefaultQueryDispatcher.cast_shapes_nonlinear(
                    &moving,
                    co.shape(),
                    &still,
                    other.shape(),
                    0.0,
                    1.0,
                    false,
                ) else {
                    continue;
                };
                // The witness point's motion must run into the obstacle.
                let at = moving.position_at_time(hit.time_of_impact);
                let point = at * hit.witness1;
                let center = from.translation + motion.linvel * hit.time_of_impact;
                let velocity = motion.linvel + motion.angvel.cross(point - center);
                let normal = at.rotation * hit.normal1;
                if normal.dot(velocity) > FACING * velocity.length() {
                    first = Some(first.map_or(hit.time_of_impact, |t| t.min(hit.time_of_impact)));
                }
            }
        }
        first.map(|t| (t - SKIN / reach.max(1.0e-6)).clamp(0.0, 1.0))
    }

    /// Crushes each loose object that the platform `h`, moved from `from` to `to` in crush
    /// mode, would push into something solid. The solver pushes the others.
    fn crush_loose_objects(&mut self, h: rp::RigidBodyHandle, from: &rp::Pose, to: &rp::Pose) {
        let Some(body) = self.rapier.bodies.get(h) else {
            return;
        };
        let delta = *to * from.inverse();
        let mut pinned = Vec::new();
        for &c in body.colliders() {
            let Some(co) = self.rapier.colliders.get(c) else {
                continue;
            };
            let loose = |_: rp::ColliderHandle, other: &rp::Collider| {
                other
                    .parent()
                    .is_some_and(|o| self.loose.contains_key(&o) && !self.crushed.contains(h, o))
            };
            let filter = rp::QueryFilter::new()
                .exclude_sensors()
                .groups(co.collision_groups())
                .predicate(&loose);
            let queries = self.rapier.query_pipeline_with_filter(filter);
            for (_, other) in queries.intersect_aabb_conservative(co.compute_aabb()) {
                let Some(o) = other.parent() else {
                    continue;
                };
                let pos12 = co.position().inv_mul(other.position());
                let touches = DefaultQueryDispatcher
                    .intersection_test(&pos12, co.shape(), other.shape())
                    .is_ok_and(|i| i.intersecting);
                if touches && !pinned.contains(&o) && self.loose_pinned(o, h, &delta) {
                    pinned.push(o);
                }
            }
        }
        for o in pinned {
            self.crush(h, o);
        }
    }

    /// Whether the loose object `o` can't follow the platform `h`'s motion `delta` because
    /// something solid, which the solver can't push, is in the way.
    fn loose_pinned(
        &self,
        o: rp::RigidBodyHandle,
        h: rp::RigidBodyHandle,
        delta: &rp::Pose,
    ) -> bool {
        let Some(body) = self.rapier.bodies.get(o) else {
            return false;
        };
        let solid = |_: rp::ColliderHandle, other: &rp::Collider| {
            other
                .parent()
                .is_none_or(|p| p != h && !self.crushed.contains(o, p))
        };
        body.colliders().iter().any(|&c| {
            let Some(co) = self.rapier.colliders.get(c) else {
                return false;
            };
            let at = *co.position();
            let wanted = vec3(delta.transform_point(at.translation) - at.translation);
            let filter = rp::QueryFilter::exclude_dynamic()
                .exclude_sensors()
                .groups(co.collision_groups())
                .predicate(&solid);
            let queries = self.rapier.query_pipeline_with_filter(filter);
            let reached = self.free_move(&queries, co.shape(), &at, wanted, 0.0);
            reached < wanted.length() - 1.0e-3
        })
    }

    /// How far `shape` at `pose` gets along `wanted`, stopping `gap` short of what `queries`
    /// see in front of it. Obstacles the motion only slides along don't stop it.
    pub(crate) fn free_move(
        &self,
        queries: &rp::QueryPipeline<'_>,
        shape: &dyn rp::Shape,
        pose: &rp::Pose,
        wanted: Vec3,
        gap: f32,
    ) -> f32 {
        let length = wanted.length();
        if length < 1.0e-6 {
            return 0.0;
        }
        let dir = crate::shape::vector(wanted / length);
        let end = rp::Pose::from_translation(dir * length) * *pose;
        let aabb = shape
            .compute_aabb(pose)
            .merged(&shape.compute_aabb(&end))
            .loosened(gap + SKIN);
        let options = ShapeCastOptions {
            max_time_of_impact: length,
            target_distance: gap,
            stop_at_penetration: false,
            compute_impact_geometry_on_penetration: true,
        };
        let mut reached = length;
        for (_, other) in queries.intersect_aabb_conservative(aabb) {
            let Ok(Some(hit)) = parry3d::query::cast_shapes(
                pose,
                dir,
                shape,
                other.position(),
                rp::Vector::ZERO,
                other.shape(),
                options,
            ) else {
                continue;
            };
            if (pose.rotation * hit.normal1).dot(dir) > FACING {
                reached = reached.min(hit.time_of_impact);
            }
        }
        reached
    }
}

/// The linear and angular velocity of a move from `from` to `to` in `dt` seconds.
pub(crate) fn velocity(from: &rp::Pose, to: &rp::Pose, dt: f32) -> (Vec3, Vec3) {
    let turn = (to.rotation * from.rotation.inverse()).to_scaled_axis();
    (
        vec3(to.translation - from.translation) / dt,
        vec3(turn) / dt,
    )
}

/// The motion from `from` to `to` over one unit of time, turning about the body's origin.
fn motion(from: &rp::Pose, to: &rp::Pose) -> NonlinearRigidMotion {
    NonlinearRigidMotion::new(
        *from,
        rp::Vector::ZERO,
        to.translation - from.translation,
        (to.rotation * from.rotation.inverse()).to_scaled_axis(),
    )
}

/// The turn of `rotation` about the vertical axis: what a rider's facing takes from a
/// platform that turns or tilts.
pub(crate) fn yaw(rotation: rp::Rotation) -> rp::Rotation {
    let twist = rp::Rotation::from_xyzw(0.0, rotation.y, 0.0, rotation.w);
    if twist.length_squared() < 1.0e-12 {
        rp::Rotation::IDENTITY
    } else {
        twist.normalize()
    }
}

#[cfg(test)]
mod tests;
