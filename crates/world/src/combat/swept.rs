//! Swept attacks (ENG-CMB, Hit windows; Hit targets; Hits): the weapon's hit shape cast from
//! its wielded socket's pose in the last tick to its pose in this one, turning on the way.

use std::sync::Arc;

use mudwright_core::math::Vec3;
use mudwright_ecs::{Entity, Transform, World};
use mudwright_physics::{
    BodyId, Layer as BodyLayer, LayerMask, Owner, Pose, QueryFilter, QueryShape,
};

use super::attack::{
    Attacking, CLOSED, Found, HitEvent, HitTarget, OPEN, body_part, capsule_center, horizontal,
    overlap_hits, send_found, target_of,
};
use super::defs::{AttackDef, Volume};
use super::reduced;
use crate::animation::{Animation, socket_transform};
use crate::physics::Physics;
use crate::stream::Streaming;

/// The farthest any point of a hit shape moves along one leg of its cast, in meters.
const SWEEP_STEP: f32 = 0.02;
/// The most legs a cast has in one tick; a faster swing takes longer legs.
const MAX_LEGS: usize = 64;
/// The most entities one cast tests in a tick.
const MAX_TARGETS: usize = 32;

/// The wielded weapon's socket in region space, and the weapon's hit shape; `None` without a
/// weapon with a hit shape at a socket of the attacker's skeleton.
fn socket(world: &World, e: Entity, weapon: u64) -> Option<(Transform, Volume)> {
    let (name, shape) = {
        let s = world.try_resource::<Streaming>()?;
        let entry = s.item_entry(weapon)?;
        let shape = s.definitions().combat().weapon(&entry)?.hit_shape?;
        (s.wielded_socket(world, weapon)?, shape)
    };
    let local = {
        let mut anim = world.try_resource_mut::<Animation>()?;
        socket_transform(world, &mut anim, e, &name)?
    };
    Some((world.get::<Transform>(e)?.compose(&local), shape))
}

/// Where a point of the hit shape, in the shape's own space, lies with its socket at `at`.
fn point_at(at: &Transform, shape: &Volume, local: Vec3) -> Vec3 {
    at.translation + at.rotation * (shape.offset * at.scale + local)
}

/// The hit shape's pose with its socket at `at`.
fn placed(at: &Transform, shape: &Volume) -> Pose {
    Pose {
        position: point_at(at, shape, Vec3::ZERO),
        rotation: at.rotation,
    }
}

/// How far a shape's farthest point lies from its center.
pub(super) fn extent(shape: QueryShape) -> f32 {
    match shape {
        QueryShape::Sphere { radius } => radius,
        QueryShape::Capsule {
            half_height,
            radius,
        } => half_height + radius,
        QueryShape::Box { half_extents } => half_extents.length(),
    }
}

/// The hit shape's poses as its socket moves from `from` to `to`, turning about the socket,
/// in legs along which no point of the shape moves more than [`SWEEP_STEP`].
fn path(from: &Transform, to: &Transform, shape: &Volume) -> Vec<Pose> {
    let lever = shape.offset.length() * to.scale + extent(shape.shape);
    let moved = from.translation.distance(to.translation)
        + from.rotation.angle_between(to.rotation) * lever;
    let legs = ((moved / SWEEP_STEP).ceil() as usize).clamp(1, MAX_LEGS);
    (0..=legs)
        .map(|i| {
            let t = i as f32 / legs as f32;
            let at = Transform {
                translation: from.translation.lerp(to.translation, t),
                rotation: from.rotation.slerp(to.rotation, t),
                scale: to.scale,
            };
            placed(&at, shape)
        })
        .collect()
}

/// The world target a body makes, with its key in [`Attacking::world_hit`]; `None` for an
/// entity's body.
pub(super) fn world_target(owner: &Owner) -> Option<(String, HitTarget)> {
    match owner {
        Owner::Terrain => Some(("terrain".to_owned(), HitTarget::Terrain)),
        Owner::Scenery { area, item, .. } => Some((
            format!("{area}#{item}"),
            HitTarget::Scenery {
                area: Arc::clone(area),
                item: *item,
            },
        )),
        Owner::Entity(_) => None,
    }
}

/// One tick of a swept attack: keeps its weapon socket's pose in every tick of the attack, and
/// in every tick of its window casts its hit shape from the last tick's pose to this tick's.
/// The cast hits each character and loose object it passes through before it moves into the
/// world layer, reduced NPCs included, ignoring any world overlap it starts in; moving into the world layer sends one
/// world hit and closes the window, as the blade has stopped. In the window's first tick,
/// without a last pose, the shape is only overlap-tested against characters and loose objects.
pub(super) fn swept_hits(
    world: &World,
    e: Entity,
    id: u64,
    def: &AttackDef,
    a: &mut Attacking,
    sent: &mut Vec<HitEvent>,
) {
    let Some((now, shape)) = socket(world, e, a.weapon) else {
        a.posed = false;
        return;
    };
    let last = a.posed.then_some(Transform {
        translation: a.socket_at,
        rotation: a.socket_turn,
        scale: now.scale,
    });
    a.posed = true;
    a.socket_at = now.translation;
    a.socket_turn = now.rotation;
    let (Some(physics), Some(t)) = (
        world.try_resource::<Physics>(),
        world.get::<Transform>(e).map(|t| *t),
    ) else {
        return;
    };
    if a.window != OPEN {
        return;
    }
    let Some(last) = last else {
        let found = overlap_hits(
            world,
            &physics,
            e,
            &t,
            shape.shape,
            placed(&now, &shape),
            a,
            false,
        );
        send_found(id, def, a, found, sent);
        return;
    };
    let path = path(&last, &now, &shape);
    let moved = |local: Vec3| {
        (point_at(&now, &shape, local) - point_at(&last, &shape, local)).try_normalize()
    };
    let walls = QueryFilter::layers(BodyLayer::WORLD.mask());
    let start: Vec<BodyId> = physics
        .world
        .overlap(shape.shape, path[0], walls)
        .into_iter()
        .map(|(b, _)| b)
        .collect();
    let wall = physics.world.sweep_shape(shape.shape, &path, walls, &start);
    let until = wall.as_ref().map_or(f32::INFINITY, |w| w.at);
    let exclude = [e.to_bits()];
    let targets = QueryFilter {
        layers: LayerMask::of(&[BodyLayer::CHARACTER, BodyLayer::LOOSE_OBJECT]),
        exclude: &exclude,
    };
    let from = capsule_center(&physics, e, &t);
    let mut found: Vec<Found> = Vec::new();
    let mut ignore = Vec::new();
    let mut hits = wall.iter().cloned().collect::<Vec<_>>();
    for _ in 0..MAX_TARGETS {
        let Some(h) = physics
            .world
            .sweep_shape(shape.shape, &path, targets, &ignore)
        else {
            break;
        };
        if h.at > until {
            break;
        }
        ignore.push(h.hit.body);
        hits.push(h);
    }
    let mut world_hits = Vec::new();
    for h in hits {
        let direction = moved(h.local);
        if let Some((key, target)) = world_target(&h.hit.owner) {
            if !a.world_hit.contains(&key) {
                world_hits.push((key, target, h.hit.point, direction));
            }
            continue;
        }
        let Some((tid, target, body)) =
            target_of(world, &physics, (h.hit.body, &h.hit.owner), &a.hit, &found)
        else {
            continue;
        };
        let direction = direction
            .or_else(|| horizontal(body.center - from))
            .unwrap_or(Vec3::NEG_Z);
        let part = body_part(world, target, tid, &body, h.hit.point);
        found.push((tid, h.hit.point, direction, part));
    }
    for (at, p, c) in reduced::swept(world, shape.shape, &path, e) {
        if at > until || a.hit.contains(&p.id) || found.iter().any(|f| f.0 == p.id) {
            continue;
        }
        let body = p.body();
        let direction = moved(c.local)
            .or_else(|| horizontal(body.center - from))
            .unwrap_or(Vec3::NEG_Z);
        let part = body_part(world, p.e, p.id, &body, c.point);
        found.push((p.id, c.point, direction, part));
    }
    send_found(id, def, a, found, sent);
    if wall.is_some() {
        a.window = CLOSED;
    }
    for (key, target, point, direction) in world_hits {
        a.world_hit.push(key);
        sent.push(HitEvent {
            attacker: id,
            target,
            attack: Some(Arc::clone(&def.id)),
            projectile: None,
            weapon: (a.weapon != 0).then_some(a.weapon),
            point,
            direction: direction.unwrap_or(Vec3::NEG_Y),
            body_part: None,
            area_distance: None,
        });
    }
}

#[cfg(test)]
#[path = "swept_tests.rs"]
pub(super) mod tests;
