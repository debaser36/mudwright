//! Swept attacks in a world with physics and animation: a blade swung by turning its wielder,
//! what its cast hits between ticks, where it stops on the ground, and the engagement it holds.

use std::f32::consts::FRAC_PI_2;
use std::sync::Arc;

use mudwright_core::math::{Quat, Vec2, Vec3};
use mudwright_ecs::Entity;
use mudwright_render::{Bone, Camera, Scene, Skeleton, Socket};

use super::super::attack::tests::{Arena, PARK, PLAYER, Recorded, arena, arena_on, window_ticks};
use crate::animation::AnimatedSkeleton;
use crate::combat::{COMBAT_REASON, HitEvent, HitTarget, Window};
use crate::npc::Engaged;

/// The height of the hand socket above the feet.
const HAND: f32 = 1.2;
/// The sword's blade, along the radius from the wielder's axis: its axis from 0.42 m to
/// 1.38 m, with a radius of 0.02 m, so its tip lies 1.4 m out.
const BLADE: (f32, f32, f32) = (0.42, 1.38, 0.02);
/// A dummy's capsule radius.
const BODY: f32 = 0.3;
/// The turn per tick that moves the sword's tip 0.5 m.
pub(crate) const STEP: f32 = 0.5 / 1.4;

/// The test skeleton: one bone at the feet, and the hand socket on it, `HAND` m up, turned by
/// `turn` from pointing its +Y, along which a hit shape lies, to the wielder's forward, -Z.
fn skeleton(turn: Quat) -> Skeleton {
    Skeleton {
        mesh: Arc::from("humanoid.glb"),
        bones: vec![Bone {
            name: "root".to_owned(),
            parent: None,
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            inverse_bind: Default::default(),
        }]
        .into(),
        sockets: vec![Socket {
            name: "hand".to_owned(),
            bone: "root".to_owned(),
            translation: Vec3::new(0.0, HAND, 0.0),
            rotation: turn * Quat::from_rotation_x(-FRAC_PI_2),
        }]
        .into(),
    }
}

/// Gives the player the test skeleton and wields `item`, returning its persistent ID.
pub(crate) fn armed(a: &mut Arena, item: &str) -> u64 {
    let p = a.player;
    a.s.f
        .world
        .insert(p, AnimatedSkeleton(skeleton(Quat::IDENTITY)));
    a.wield(item)
}

/// The wielder's forward, turned by `yaw`, in the horizontal plane as (x, z).
pub(crate) fn forward(yaw: f32) -> Vec2 {
    Vec2::new(-yaw.sin(), -yaw.cos())
}

/// The player's turn in tick `k` of a level swing, counted from 1: `STEP` a tick.
pub(crate) fn level(k: usize) -> f32 {
    (k as f32 - 1.0) * STEP
}

/// Turns the player's hand socket by `turn`.
fn hand(a: &mut Arena, turn: Quat) {
    let p = a.player;
    a.s.f.world.insert(p, AnimatedSkeleton(skeleton(turn)));
}

/// Starts `slash` for the player and runs it, its hand socket turned by `turn(k)` before tick
/// `k` of the attack, counted from 1, as a swing animation would turn it; the hits, with the
/// attack's tick that sent each.
fn swing(a: &mut Arena, turn: impl Fn(usize) -> Quat) -> Vec<(usize, HitEvent)> {
    swing_with(a, "slash", turn)
}

/// [`swing`] with the swept attack `attack`.
pub(crate) fn swing_with(
    a: &mut Arena,
    attack: &str,
    turn: impl Fn(usize) -> Quat,
) -> Vec<(usize, HitEvent)> {
    let p = a.player;
    a.s.f.world.resource_mut::<Recorded>().0.clear();
    let base = a.s.f.world.tick();
    a.start(p, attack).unwrap();
    for k in 1..=30 {
        hand(a, turn(k));
        a.s.tick();
        if a.window(p).is_none() {
            break;
        }
    }
    assert!(a.window(p).is_none(), "the attack ends with its cue");
    let recorded = a.s.f.world.resource::<Recorded>();
    recorded
        .0
        .iter()
        .map(|(t, h)| ((t - base + 1) as usize, h.clone()))
        .collect()
}

/// How far the level blade, turned by `yaw` about the player's axis at `origin`, stays from a
/// dummy whose axis stands at `c`: negative where they overlap.
fn gap(origin: Vec2, c: Vec2, yaw: f32) -> f32 {
    let u = forward(yaw);
    let along = (c - origin).dot(u).clamp(BLADE.0, BLADE.1);
    (origin + u * along).distance(c) - BLADE.2 - BODY
}

pub(crate) fn flat(v: Vec3) -> Vec2 {
    Vec2::new(v.x, v.z)
}

// req: ENG-CMB-006
#[test]
fn a_blade_that_passes_a_target_between_two_ticks_hits_it_in_100_of_100_placements() {
    let mut a = arena(&[("d", Vec3::new(PARK, 0.0, 0.0))], |_| {});
    armed(&mut a, "sword");
    let d = a.dummy("d");
    let id = a.id(d);
    let origin = flat(a.feet(a.player));
    let mut hit = 0;
    for i in 0..100 {
        // Just beyond the tip's arc, between its places in ticks 6 and 7 of the swing.
        let f = 0.44 + 0.12 * (i % 10) as f32 / 9.0;
        let reach = 1.63 + 0.04 * (i / 10) as f32 / 9.0;
        let yaw = level(6) + f * STEP;
        let c = origin + forward(yaw) * reach;
        assert!(gap(origin, c, level(6)) > 0.0, "{i}: touched in tick 6");
        assert!(gap(origin, c, level(7)) > 0.0, "{i}: touched in tick 7");
        assert!(
            gap(origin, c, yaw) < 0.0,
            "{i}: the blade passes through it"
        );
        a.put(d, c.x, c.y);
        let hits = swing(&mut a, |k| Quat::from_rotation_y(level(k)));
        let ticks: Vec<usize> = hits.iter().map(|(t, _)| *t).collect();
        let targets: Vec<&HitTarget> = hits.iter().map(|(_, h)| &h.target).collect();
        assert_eq!(targets, [&HitTarget::Entity(id)], "{i}");
        assert_eq!(ticks, [7], "{i}");
        hit += 1;
    }
    assert_eq!(hit, 100);
}

// req: ENG-CMB-002
#[test]
fn a_swept_hits_event_gives_the_casts_contact_point_and_its_movement() {
    // The blade's side first touches the dummy halfway between ticks 6 and 7.
    let (reach, touch) = (1.0, BODY + BLADE.2);
    let contact = level(6) + 0.5 * STEP;
    let yaw = contact + (touch / reach).asin();
    let mut a = arena(&[("d", Vec3::new(PARK, 0.0, 0.0))], |_| {});
    let sword = armed(&mut a, "sword");
    let d = a.dummy("d");
    let feet = a.feet(a.player);
    let origin = flat(feet);
    let c = origin + forward(yaw) * reach;
    a.put(d, c.x, c.y);
    let hits = swing(&mut a, |k| Quat::from_rotation_y(level(k)));
    assert_eq!(hits.len(), 1, "{hits:?}");
    let (tick, h) = &hits[0];
    assert_eq!(*tick, 7);
    assert_eq!(h.attacker, PLAYER);
    assert_eq!(h.target, HitTarget::Entity(a.id(d)));
    assert_eq!(h.attack.as_deref(), Some("slash"));
    assert_eq!(h.projectile, None);
    assert_eq!(h.weapon, Some(sword));
    assert_eq!(h.body_part.as_deref(), Some("body"));
    assert_eq!(h.area_distance, None);
    // The contact point: where the blade's line, at the contact turn, passes the dummy's axis
    // at the blade's radius plus the dummy's.
    let u = forward(contact);
    let foot = origin + u * (c - origin).dot(u);
    let point = c + (foot - c).normalize() * BODY;
    let want = Vec3::new(point.x, a.feet(d).y + HAND, point.y);
    assert!(h.point.distance(want) < 0.01, "{} vs {want}", h.point);
    // Its movement: that point of the blade, from its place in tick 6 to its place in tick 7.
    let at = |turn: f32| {
        let r = Quat::from_rotation_y(turn - contact);
        r * Vec3::new(point.x - origin.x, 0.0, point.y - origin.y)
    };
    let moved = (at(level(7)) - at(level(6))).normalize();
    let angle = h.direction.angle_between(moved).to_degrees();
    assert!(angle < 1.0, "{angle}°: {} vs {moved}", h.direction);
}

// req: ENG-CMB-076
#[test]
fn a_swing_that_starts_inside_the_attackers_capsule_never_hits_it() {
    // The dagger's blade runs from the wielder's axis to 0.6 m out; the dummy stands beside.
    let mut a = arena(&[("d", Vec3::new(0.65, 0.0, 0.0))], |_| {});
    armed(&mut a, "dagger");
    let d = a.id(a.dummy("d"));
    for i in 0..100 {
        let start = -FRAC_PI_2 - 1.4 + 1.0 * i as f32 / 99.0;
        let hits = swing(&mut a, |k| {
            Quat::from_rotation_y(start + (k as f32 - 1.0) * 0.15)
        });
        let targets: Vec<&HitTarget> = hits.iter().map(|(_, h)| &h.target).collect();
        assert_eq!(targets, [&HitTarget::Entity(d)], "{i}");
    }
}

/// A swing on the terrain: the player turns by 0.15 rad a tick, its blade tilted down by
/// `tilt(k)` in tick `k`.
fn tilted(a: &mut Arena, tilt: impl Fn(usize) -> f32) -> Vec<(usize, HitEvent)> {
    swing(a, |k| {
        Quat::from_rotation_y((k as f32 - 1.0) * 0.15) * Quat::from_rotation_x(-tilt(k))
    })
}

/// The dummy's place on the path of a blade tilted down by 50° to 65°, in tick 8 of
/// [`tilted`].
fn later(a: &Arena) -> Vec2 {
    flat(a.feet(a.player)) + forward(7.0 * 0.15) * 0.75
}

// req: ENG-CMB-044
#[test]
fn a_blade_that_enters_the_terrain_sends_one_terrain_hit_and_hits_nothing_after() {
    let mut a = arena_on(&[("d", Vec3::new(PARK, 0.0, 0.0))], true, |_| {});
    armed(&mut a, "sword");
    let d = a.dummy("d");
    let id = a.id(d);
    let c = later(&a);
    a.put(d, c.x, c.y);
    // Tilted down by 50°, the blade stays 0.12 m above the ground and meets the dummy.
    let hits = tilted(&mut a, |_| 50f32.to_radians());
    let targets: Vec<&HitTarget> = hits.iter().map(|(_, h)| &h.target).collect();
    assert_eq!(targets, [&HitTarget::Entity(id)]);
    // Tilted down by 65° from the window's first tick, its tip digs 7 cm into the terrain for
    // the 8 ticks to the window's end.
    let tilt = |k: usize| if k < 3 { 30f32 } else { 65.0 }.to_radians();
    let p = a.player;
    let hits = tilted(&mut a, tilt);
    let targets: Vec<&HitTarget> = hits.iter().map(|(_, h)| &h.target).collect();
    assert_eq!(targets, [&HitTarget::Terrain], "{hits:?}");
    let (tick, h) = &hits[0];
    assert_eq!(*tick, 3);
    assert_eq!(h.body_part, None);
    assert!(h.point.y.abs() < 0.01, "on the ground: {}", h.point);
    assert!(h.direction.y < -0.5, "downward: {}", h.direction);
    // The window closed with the contact.
    a.start(p, "slash").unwrap();
    for k in 1..=3 {
        hand(
            &mut a,
            Quat::from_rotation_y((k as f32 - 1.0) * 0.15) * Quat::from_rotation_x(-tilt(k)),
        );
        a.s.tick();
    }
    assert_eq!(a.window(p), Some(Window::Closed));
}

// req: ENG-CMB-077
#[test]
fn a_blade_resting_in_the_ground_at_hit_start_that_rises_sends_no_terrain_hit() {
    let mut a = arena_on(&[("d", Vec3::new(PARK, 0.0, 0.0))], true, |_| {});
    armed(&mut a, "sword");
    let d = a.dummy("d");
    let feet = a.feet(a.player);
    let c = flat(feet) + forward(7.0 * 0.15) * 1.0;
    a.put(d, c.x, c.y);
    // Its lowest point 2 cm below the ground through the window's first tick, then rising
    // to 10° below level in two ticks.
    let rest = (HAND / BLADE.1).asin();
    let lowest = feet.y + HAND - BLADE.1 * rest.sin() - BLADE.2;
    assert!((lowest - feet.y + 0.02).abs() < 1e-3, "{lowest}");
    let hits = swing(&mut a, |k| {
        let (yaw, tilt) = match k {
            1..=3 => (0.0, rest),
            4 => (0.3, rest * 0.5),
            _ => ((k as f32 - 1.0) * 0.15, 10f32.to_radians()),
        };
        Quat::from_rotation_y(yaw) * Quat::from_rotation_x(-tilt)
    });
    let targets: Vec<&HitTarget> = hits.iter().map(|(_, h)| &h.target).collect();
    assert_eq!(targets, [&HitTarget::Entity(a.id(d))], "{hits:?}");
}

// req: ENG-CMB-063, ENG-CMB-021
#[test]
fn a_swept_attack_engages_its_npc_in_every_tick_until_it_ends() {
    let mut a = arena(&[("npc", Vec3::new(0.0, 0.0, 6.0))], |_| {});
    let npc = a.dummy("npc");
    a.arm(npc);
    // A calm NPC, 60 m from the camera.
    let at = a.feet(npc);
    let mut scene = Scene::default();
    scene.rendered = true;
    scene.camera = Camera {
        position: at + Vec3::new(0.0, 1.6, 60.0),
        ..Camera::default()
    };
    a.s.f.world.insert_resource(scene);
    let engaged = |a: &Arena, e: Entity| {
        a.s.f
            .world
            .get::<Engaged>(e)
            .is_some_and(|en| en.reasons.contains(COMBAT_REASON))
    };
    assert!(!engaged(&a, npc), "a calm NPC isn't engaged");
    // The test game's own system starts it, through the Rust API, before the tick.
    a.start(npc, "slash").unwrap();
    let mut ticks = 0;
    while a.window(npc).is_some() {
        assert!(engaged(&a, npc), "tick {ticks}");
        a.s.tick();
        ticks += 1;
    }
    assert_eq!(ticks, 15, "the attack lasts its cue's 0.25 s");
    assert!(!engaged(&a, npc), "not after it ends");
    a.s.ticks(5);
    assert!(!engaged(&a, npc));
    // A volume attack doesn't engage it.
    window_ticks(&mut a, npc, "bash");
    assert!(!engaged(&a, npc));
}
