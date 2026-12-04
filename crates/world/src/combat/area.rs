//! Area hits (ENG-CMB, Area hits): everything within a sphere, made by a projectile's impact or
//! at an attack's clip event, each target once, with the point of its body nearest the center.

use std::sync::Arc;

use mudwright_core::math::Vec3;
use mudwright_ecs::{Entity, Transform, World};
use mudwright_physics::{Layer as BodyLayer, LayerMask, Pose, QueryFilter, QueryShape};

use super::attack::{Attacking, Body, HitEvent, HitTarget, body_part, target_of};
use super::defs::AttackDef;
use super::reduced;
use crate::physics::Physics;

/// How far along the line from an area's center to a target the world-layer test starts, so
/// a center that lies on a surface, such as a ray projectile's contact point or a ground slam's
/// center on the floor, isn't blocked by that surface where the line leaves it.
const LINE_CLEARANCE: f32 = 0.01;

/// An area hit about to be made.
pub(super) struct Area<'a> {
    /// Its center, in region space.
    pub(super) center: Vec3,
    /// Its radius.
    pub(super) radius: f32,
    /// The attacker, which it hits only with `hits_attacker`.
    pub(super) attacker: Entity,
    /// Whether it can hit the attacker.
    pub(super) hits_attacker: bool,
    /// The entities, by persistent ID, that it doesn't hit: those the attack or projectile has
    /// hit directly.
    pub(super) skip: &'a [u64],
}

/// Whether the world layer blocks the line from an area's center to `to`, past the first
/// [`LINE_CLEARANCE`] of it.
fn blocked(physics: &Physics, center: Vec3, to: Vec3) -> bool {
    let d = to - center;
    let length = d.length();
    if length <= LINE_CLEARANCE {
        return false;
    }
    let direction = d / length;
    let filter = QueryFilter::layers(BodyLayer::WORLD.mask());
    physics
        .world
        .cast_ray(
            center + direction * LINE_CLEARANCE,
            direction,
            length - LINE_CLEARANCE,
            filter,
        )
        .is_some()
}

/// The hit events of an area hit, by target persistent ID: one per character and loose object,
/// reduced NPCs included, whose body overlaps the sphere and whose center has a line from the
/// sphere's center clear of the world layer, each copied from `like`, which names the attacker,
/// attack, projectile, and weapon.
pub(super) fn area_hits(
    world: &World,
    physics: &Physics,
    area: &Area<'_>,
    like: &HitEvent,
) -> Vec<HitEvent> {
    let exclude = [area.attacker.to_bits()];
    let filter = QueryFilter {
        layers: LayerMask::of(&[BodyLayer::CHARACTER, BodyLayer::LOOSE_OBJECT]),
        exclude: if area.hits_attacker { &[] } else { &exclude },
    };
    let shape = QueryShape::Sphere {
        radius: area.radius,
    };
    let mut targets: Vec<(u64, Entity, Body, Vec3)> = Vec::new();
    for (b, owner) in physics.world.overlap(shape, Pose::at(area.center), filter) {
        let Some((tid, target, body)) = target_of(world, physics, (b, &owner), area.skip, &[])
        else {
            continue;
        };
        if let Some(point) = physics.world.nearest_point(b, area.center) {
            targets.push((tid, target, body, point));
        }
    }
    let except = (!area.hits_attacker).then_some(area.attacker);
    for p in reduced::overlapping(world, shape, Pose::at(area.center), except) {
        if !area.skip.contains(&p.id) {
            targets.push((p.id, p.e, p.body(), p.nearest_point(area.center)));
        }
    }
    let mut found: Vec<(u64, HitEvent)> = Vec::new();
    for (tid, target, body, point) in targets {
        if found.iter().any(|f| f.0 == tid) || blocked(physics, area.center, body.center) {
            continue;
        }
        let direction = (point - area.center)
            .try_normalize()
            .or_else(|| (body.center - area.center).try_normalize())
            .unwrap_or(Vec3::Y);
        let event = HitEvent {
            target: HitTarget::Entity(tid),
            point,
            direction,
            body_part: Some(body_part(world, target, tid, &body, point)),
            area_distance: Some(point.distance(area.center)),
            ..like.clone()
        };
        found.push((tid, event));
    }
    found.sort_by_key(|f| f.0);
    found.into_iter().map(|(_, event)| event).collect()
}

/// An attack's area hit at its `area_event`, centered on the bottom point of the attacker's
/// capsule: it hits none of the entities the attack has hit, and marks those it hits.
pub(super) fn attack_area(
    world: &World,
    e: Entity,
    id: u64,
    def: &AttackDef,
    a: &mut Attacking,
    sent: &mut Vec<HitEvent>,
) {
    let (Some((radius, _)), Some(physics)) = (&def.area, world.try_resource::<Physics>()) else {
        return;
    };
    let feet = world
        .get::<Transform>(e)
        .map_or(Vec3::ZERO, |t| t.translation);
    let center = physics
        .capsule(e)
        .and_then(|b| physics.world.pose(b))
        .map_or(feet, |p| p.position);
    let area = Area {
        center,
        radius: *radius,
        attacker: e,
        hits_attacker: def.hits_attacker,
        skip: &a.hit,
    };
    let like = HitEvent {
        attacker: id,
        target: HitTarget::Terrain,
        attack: Some(Arc::clone(&def.id)),
        projectile: None,
        weapon: (a.weapon != 0).then_some(a.weapon),
        point: center,
        direction: Vec3::Y,
        body_part: None,
        area_distance: None,
    };
    let events = area_hits(world, &physics, &area, &like);
    for event in events {
        if let HitTarget::Entity(tid) = event.target {
            a.hit.push(tid);
        }
        sent.push(event);
    }
}

#[cfg(test)]
#[path = "area_tests.rs"]
mod tests;
