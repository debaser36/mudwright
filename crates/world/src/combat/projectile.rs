//! Projectiles (ENG-CMB, Projectiles): their release at a projectile attack's `release` event,
//! their flight by velocity, gravity scale, and drag, the cast that ends it at the first thing
//! it touches, its area hit on impact, and the item it leaves.

use std::sync::Arc;

use mudwright_core::math::{Quat, Vec3};
use mudwright_core::serial::EntryRef;
use mudwright_ecs::{Entity, Transform, World};
use mudwright_physics::{
    GRAVITY, Layer as BodyLayer, LayerMask, Owner, Pose, QueryFilter, QueryShape,
};

use super::area::{Area, area_hits};
use super::attack::{
    Attacking, Body, HitEvent, HitTarget, body_of, body_part, capsule_center, horizontal,
};
use super::defs::{AttackDef, ProjectileDef};
use super::{Combat, reduced, swept};
use crate::animation::{Animation, socket_transform};
use crate::define::ITEM_KIND;
use crate::entity_logic::with_streaming;
use crate::npc::Inert;
use crate::physics::Physics;
use crate::stream::{Persistent, Streaming};

/// How far from a surface it hit a left item is placed, along the surface's normal, so it
/// doesn't start inside it.
const LEAVE_CLEARANCE: f32 = 0.2;
/// The most entities without a persistent ID one cast passes through before it gives up.
const MAX_SKIPS: usize = 8;

/// A projectile in flight (ENG-CMB, Projectiles): a transient entity, never saved, that
/// combat moves itself. Its position is its entity's transform. A game's homing system
/// steers `velocity` before [`super::HITS`].
#[derive(Clone, Debug, PartialEq)]
pub struct Projectile {
    /// Its projectile entry, looked up in every tick, so a changed entry applies at once.
    pub entry: Arc<str>,
    /// The attack that released it.
    pub attack: Arc<str>,
    /// The attacker, which it never hits.
    pub attacker: Entity,
    /// The attacker's persistent ID.
    pub attacker_id: u64,
    /// The weapon's persistent ID, if any.
    pub weapon: Option<u64>,
    /// Its velocity, in m/s.
    pub velocity: Vec3,
    /// The ticks it has flown.
    pub ticks: u32,
    /// Its place in release order, by combat's release counter.
    pub order: u64,
}

/// The rotation that turns -Z, a mesh's forward, along `direction`.
fn facing(direction: Vec3) -> Quat {
    direction
        .try_normalize()
        .map_or(Quat::IDENTITY, |d| Quat::from_rotation_arc(Vec3::NEG_Z, d))
}

/// Where an attack releases its projectile: its socket, or the attacker's capsule center for
/// an attack without one or an attacker without a skeleton.
fn origin(world: &World, e: Entity, def: &AttackDef) -> Vec3 {
    let t = world.get::<Transform>(e).map(|t| *t).unwrap_or_default();
    let socket = def.socket.as_deref().and_then(|name| {
        let mut anim = world.try_resource_mut::<Animation>()?;
        socket_transform(world, &mut anim, e, name)
    });
    match socket {
        Some(local) => t.compose(&local).translation,
        None => world
            .try_resource::<Physics>()
            .map_or(t.translation, |p| capsule_center(&p, e, &t)),
    }
}

/// Releases a projectile attack's projectile at its cue's `release` event: one `ammo` item is
/// removed, and the projectile starts at the attack's socket toward the aim point, or straight
/// ahead without one. An attacker that no longer carries the ammo releases nothing.
pub(super) fn release(world: &mut World, e: Entity, id: u64, def: &AttackDef, a: &Attacking) {
    let entry = def.projectile.as_deref().and_then(|p| {
        let s = world.try_resource::<Streaming>()?;
        s.definitions().combat().projectile(p).cloned()
    });
    let Some(entry) = entry else {
        return;
    };
    if let Some(ammo) = &def.ammo {
        let taken = with_streaming(world, |w, s| s.take(w, id, ammo, 1).unwrap_or(0));
        if taken.unwrap_or(0) == 0 {
            return;
        }
    }
    let from = origin(world, e, def);
    let ahead = world
        .get::<Transform>(e)
        .and_then(|t| horizontal(t.rotation * Vec3::NEG_Z))
        .unwrap_or(Vec3::NEG_Z);
    let direction = a
        .aimed
        .then(|| (a.aim - from).try_normalize())
        .flatten()
        .unwrap_or(ahead);
    let weapon = (a.weapon != 0).then_some(a.weapon);
    launch(
        world,
        (e, id),
        &def.id,
        &entry,
        weapon,
        from,
        direction * entry.speed,
    );
}

/// Puts a projectile of `entry` in flight at `from` with `velocity`, released by `attacker`'s
/// attack `attack`, and gives it the next release counter. It first moves in the next tick.
pub(crate) fn launch(
    world: &mut World,
    (attacker, attacker_id): (Entity, u64),
    attack: &str,
    entry: &ProjectileDef,
    weapon: Option<u64>,
    from: Vec3,
    velocity: Vec3,
) -> Entity {
    let order = world.try_resource_mut::<Combat>().map_or(0, |mut c| {
        c.released += 1;
        c.released
    });
    let at = Transform {
        translation: from,
        rotation: facing(velocity),
        scale: 1.0,
    };
    let p = world.spawn();
    world.insert(p, at);
    world.teleport(p, at);
    world.insert(
        p,
        Projectile {
            entry: Arc::clone(&entry.id),
            attack: Arc::from(attack),
            attacker,
            attacker_id,
            weapon,
            velocity,
            ticks: 0,
            order,
        },
    );
    p
}

/// Moves every projectile in flight, in release order, and sends their hits.
pub(super) fn fly(world: &mut World, tick: f32, sent: &mut Vec<HitEvent>) {
    let mut flying: Vec<(u64, Entity)> = world
        .query::<(Entity, &Projectile)>()
        .map(|(e, p)| (p.order, e))
        .collect();
    flying.sort_unstable();
    for (_, e) in flying {
        step(world, e, tick, sent);
    }
}

/// What a projectile's cast hit.
enum Struck {
    /// An entity, by persistent ID and handle, with its body.
    Entity { id: u64, e: Entity, body: Body },
    /// A world target.
    World(HitTarget),
}

/// Where a projectile's cast first touched something: the contact point, the surface normal
/// there, and what it hit.
struct Impact {
    point: Vec3,
    normal: Vec3,
    struck: Struck,
}

/// The first thing the segment from `from` to `to` touches: a character, reduced NPCs
/// included, a loose object, or the world layer, never the attacker, an inert character, or an
/// entity without a persistent ID. A radius of 0 casts a ray, any other a sphere.
fn cast(
    world: &World,
    physics: &Physics,
    p: &Projectile,
    radius: f32,
    from: Vec3,
    to: Vec3,
) -> Option<Impact> {
    let d = to - from;
    let length = d.length();
    if length <= f32::EPSILON {
        return None;
    }
    let direction = d / length;
    let layers = LayerMask::of(&[
        BodyLayer::CHARACTER,
        BodyLayer::LOOSE_OBJECT,
        BodyLayer::WORLD,
    ]);
    let mut exclude = vec![p.attacker.to_bits()];
    let mut first: Option<(f32, Impact)> = None;
    for _ in 0..MAX_SKIPS {
        let filter = QueryFilter {
            layers,
            exclude: &exclude,
        };
        let hit = if radius > 0.0 {
            let shape = QueryShape::Sphere { radius };
            physics
                .world
                .cast_shape(shape, Pose::at(from), direction, length, filter)
        } else {
            physics.world.cast_ray(from, direction, length, filter)
        };
        let Some(hit) = hit else {
            break;
        };
        let struck = match hit.owner {
            Owner::Entity(bits) => {
                let target = Entity::from_bits(bits);
                let id = world.get::<Persistent>(target).map(|p| p.0);
                match (id, body_of(physics, hit.body)) {
                    (Some(id), Some(body)) if !world.has::<Inert>(target) => Struck::Entity {
                        id,
                        e: target,
                        body,
                    },
                    _ => {
                        exclude.push(bits);
                        continue;
                    }
                }
            }
            _ => match swept::world_target(&hit.owner) {
                Some((_, target)) => Struck::World(target),
                None => break,
            },
        };
        let impact = Impact {
            point: hit.point,
            normal: hit.normal,
            struck,
        };
        first = Some((hit.distance, impact));
        break;
    }
    let near = reduced::first_on_segment(world, (from, direction, length), radius, p.attacker);
    let near = near.map(|(proxy, c)| {
        let struck = Struck::Entity {
            id: proxy.id,
            e: proxy.e,
            body: proxy.body(),
        };
        let impact = Impact {
            point: c.point,
            normal: c.normal,
            struck,
        };
        (c.distance, impact)
    });
    match (first, near) {
        (Some(a), Some(b)) if b.0 < a.0 => Some(b.1),
        (a, b) => a.or(b).map(|(_, impact)| impact),
    }
}

/// One projectile's tick: gravity times its gravity scale is added to its velocity, the
/// velocity loses the fraction drag times the tick length, and it moves by the result, casting
/// along the way. The first thing the cast hits ends its flight with a hit event, then the
/// events of its entry's area hit, which skips that target, and leaves its entry's item;
/// otherwise it despawns without a hit once it has flown its longest flight time.
fn step(world: &mut World, e: Entity, tick: f32, sent: &mut Vec<HitEvent>) {
    let Some(mut p) = world.get::<Projectile>(e).map(|p| p.clone()) else {
        return;
    };
    let def = world.try_resource::<Streaming>().and_then(|s| {
        let def = s.definitions().combat().projectile(&p.entry)?;
        Some(Arc::clone(def))
    });
    let (Some(def), Some(t)) = (def, world.get::<Transform>(e).map(|t| *t)) else {
        world.despawn(e);
        return;
    };
    p.ticks += 1;
    p.velocity += Vec3::NEG_Y * (GRAVITY * def.gravity_scale * tick);
    p.velocity *= (1.0 - def.drag * tick).max(0.0);
    let from = t.translation;
    let to = from + p.velocity * tick;
    let struck = world.try_resource::<Physics>().and_then(|physics| {
        let hit = cast(world, &physics, &p, def.radius, from, to)?;
        let direction = p.velocity.try_normalize().unwrap_or(Vec3::NEG_Z);
        let event = HitEvent {
            attacker: p.attacker_id,
            target: HitTarget::Terrain,
            attack: Some(Arc::clone(&p.attack)),
            projectile: Some(Arc::clone(&def.id)),
            weapon: p.weapon,
            point: hit.point,
            direction,
            body_part: None,
            area_distance: None,
        };
        let (event, carrier, skip) = match &hit.struck {
            Struck::Entity { id, e, body } => (
                HitEvent {
                    target: HitTarget::Entity(*id),
                    body_part: Some(body_part(world, *e, *id, body, hit.point)),
                    ..event
                },
                body.is_character().then_some(*id),
                vec![*id],
            ),
            Struck::World(target) => (
                HitEvent {
                    target: target.clone(),
                    ..event
                },
                None,
                Vec::new(),
            ),
        };
        let areas = def.impact_area.map_or_else(Vec::new, |radius| {
            let area = Area {
                center: hit.point + hit.normal * def.radius,
                radius,
                attacker: p.attacker,
                hits_attacker: def.hits_attacker,
                skip: &skip,
            };
            area_hits(world, &physics, &area, &event)
        });
        Some((
            event,
            areas,
            carrier,
            hit.point + hit.normal * LEAVE_CLEARANCE,
        ))
    });
    if let Some((event, areas, carrier, place)) = struck {
        world.despawn(e);
        if let Some(item) = &def.leaves {
            leave(world, item, carrier, place, event.direction);
        }
        sent.push(event);
        sent.extend(areas);
        return;
    }
    if p.ticks >= (def.flight_time / tick).round().max(1.0) as u32 {
        world.despawn(e);
        return;
    }
    if let Some(mut at) = world.get_mut::<Transform>(e) {
        at.translation = to;
        at.rotation = facing(p.velocity);
    }
    world.insert(e, p);
}

/// Leaves one stack of `item` on impact: carried by the character hit, or, for anything else
/// or a character that can't carry it, as a loose object at `place`, which then falls like any
/// dropped item.
fn leave(world: &mut World, item: &str, carrier: Option<u64>, place: Vec3, direction: Vec3) {
    with_streaming(world, |w, s| {
        let mut next = s.counter();
        let mut ids = || {
            let id = next;
            next += 1;
            id
        };
        let carried = carrier.is_some_and(|c| s.give(w, &mut ids, c, item, 1).is_ok());
        if !carried {
            let entry = EntryRef {
                kind: ITEM_KIND.to_owned(),
                id: item.to_owned(),
            };
            let at = Transform {
                translation: place,
                rotation: facing(direction),
                scale: 1.0,
            };
            if s.spawn_defined(w, &mut ids, &entry, at).is_none() {
                log::warn!("the projectile's left item `{item}` isn't an entry; nothing is left");
            }
        }
        s.set_counter(next);
    });
}

#[cfg(test)]
#[path = "projectile_tests.rs"]
pub(super) mod tests;
