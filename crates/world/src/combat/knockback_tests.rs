//! Knockback in the attack tests' yard: its decay through the controller, a wall, a root-motion
//! lunge, a fight without knockback calls, the effect type, and a knockback on an NPC on the
//! reduced update.

use mudwright_content::RunValue;
use mudwright_core::math::Vec3;
use mudwright_ecs::Entity;
use mudwright_physics::{MovementIntent, PhysicsWorld};

use super::*;
use crate::animation::system_tests::humanoid_set;
use crate::animation::tests::humanoid;
use crate::animation::{AnimatedSkeleton, Animation, Animator, Layer, Priority, Request};
use crate::combat::attack::tests::{Arena, PLAYER, TICK, arena, arena_cast, block};
use crate::combat::{CombatSettings, HostilityCheck, add_opponent};
use crate::npc::{SimSettings, engage};

/// The test capsules' radius.
const RADIUS: f32 = 0.3;

/// The distance a knockback of `speed` moves a character by a tick-by-tick integration of its
/// decay, linear over the spec's 0.3 s: the midpoint rule over each tick. That is exact for a
/// linear decay, so it must come to the area under it, half of `speed` times 0.3 s.
fn predicted(speed: f32) -> f32 {
    let time = 0.3;
    let ticks = (time / TICK).round() as usize;
    let sum: f32 = (0..ticks)
        .map(|k| speed * (1.0 - (k as f32 + 0.5) * TICK / time) * TICK)
        .sum();
    assert!((sum - 0.5 * speed * time).abs() < 1.0e-4, "{sum}");
    sum
}

/// The external velocity of `e`'s movement intent.
fn external(a: &Arena, e: Entity) -> Vec3 {
    a.s.f
        .world
        .get::<MovementIntent>(e)
        .map_or(Vec3::ZERO, |i| i.external)
}

fn full(a: &Arena, e: Entity) -> bool {
    a.s.f.world.has::<FullySimulated>(e)
}

// req: ENG-CMB-028
#[test]
fn an_8_m_s_knockback_moves_as_far_as_its_decay_predicts_and_is_0_after_0_3_s() {
    let mut a = arena(&[], |_| {});
    let p = a.player;
    let start = a.feet(p);
    knockback(&mut a.s.f.world, p, Vec3::new(8.0, 0.0, 0.0));
    let mut last = f32::INFINITY;
    for tick in 1..=30 {
        a.s.tick();
        let v = external(&a, p);
        if tick <= 18 {
            assert!(v.x > 0.0 && v.x < last, "tick {tick}: {v}");
            last = v.x;
        } else {
            // 18 ticks are 0.3 s.
            assert_eq!(v, Vec3::ZERO, "tick {tick}");
        }
    }
    assert!(!a.s.f.world.has::<Knockback>(p));
    let moved = a.feet(p) - start;
    let want = predicted(8.0);
    assert!((moved.x - want).abs() < 0.01, "{moved} vs {want}");
    assert!(moved.z.abs() < 1.0e-3, "{moved}");
}

// req: ENG-CMB-028
#[test]
fn a_knockback_toward_a_wall_0_5_m_away_stops_the_character_at_the_wall() {
    let wall = |w: &mut PhysicsWorld| {
        let face = RADIUS + 0.5;
        block(
            w,
            Vec3::new(face, -0.1, -3.0),
            Vec3::new(face + 1.0, 3.0, 3.0),
        );
    };
    let mut a = arena(&[], wall);
    let p = a.player;
    knockback(&mut a.s.f.world, p, Vec3::new(8.0, 0.0, 0.0));
    a.s.ticks(30);
    let x = a.feet(p).x;
    assert!((0.48..=0.5).contains(&x), "{x}");
}

/// How far the yard's player moves in a 2 m root-motion lunge, knocked back sideways (+X) at
/// `speed` 10 ticks into it, if `speed` is above 0.
fn lunge(speed: f32) -> Vec3 {
    let mut a = arena(&[], |_| {});
    let p = a.player;
    let world = &mut a.s.f.world;
    world
        .resource_mut::<Animation>()
        .insert_clip_set(humanoid_set(0.0));
    world.insert(p, Animator::new("humanoid"));
    world.insert(p, AnimatedSkeleton(humanoid("humanoid.glb", 1.6)));
    a.s.ticks(10);
    let start = a.feet(p);
    for t in 0..90 {
        a.s.f
            .world
            .get_mut::<Animator>(p)
            .unwrap()
            .request(Layer::Base, Request::cue("lunge", Priority::HIGH));
        if t == 10 && speed > 0.0 {
            knockback(&mut a.s.f.world, p, Vec3::new(speed, 0.0, 0.0));
        }
        a.s.tick();
    }
    a.feet(p) - start
}

// req: ENG-CMB-082
#[test]
fn a_sideways_knockback_during_a_root_motion_lunge_adds_to_it() {
    let plain = lunge(0.0);
    assert!((plain.z + 2.0).abs() < 0.02, "{plain}");
    assert!(plain.x.abs() < 1.0e-3, "{plain}");
    let knocked = lunge(5.0);
    let want = predicted(5.0);
    assert!((knocked.x - want).abs() < 0.01, "{knocked} vs {want}");
    assert!((knocked.z - plain.z).abs() < 0.01, "{knocked} vs {plain}");
}

// req: ENG-CMB-029
#[test]
fn a_60_s_fight_without_knockback_calls_gives_no_intent_an_external_velocity() {
    let cast = [
        ("f", "brute", Vec3::new(0.0, 0.0, -1.2)),
        ("g", "brute", Vec3::new(1.2, 0.0, -1.2)),
    ];
    let mut a = arena_cast(&cast, false, |_| {}, None, CombatSettings::default());
    let (f, g) = (a.dummy("f"), a.dummy("g"));
    let (fid, gid) = (a.id(f), a.id(g));
    a.s.f
        .world
        .insert_resource(HostilityCheck(Box::new(|_, from, to| from != to)));
    for (e, other) in [(f, gid), (g, fid)] {
        a.arm(e);
        for to in [PLAYER, other] {
            let at = a.feet(a.s.live(to));
            add_opponent(&mut a.s.f.world, e, to, at);
        }
    }
    for tick in 0..3600 {
        a.s.tick();
        let world = &a.s.f.world;
        let pushed: Vec<Entity> = world
            .query::<(Entity, &MovementIntent)>()
            .filter(|(_, i)| i.external != Vec3::ZERO)
            .map(|(e, _)| e)
            .collect();
        assert!(pushed.is_empty(), "tick {tick}: {pushed:?}");
        assert!(world.query::<(Entity, &Knockback)>().next().is_none());
    }
    let hit = a.targets();
    assert!(hit.contains(&PLAYER), "{hit:?}");
}

#[test]
fn the_knockback_effect_pushes_the_entity_away_from_the_other() {
    let mut a = arena(&[("d", Vec3::new(3.0, 0.0, 0.0))], |_| {});
    let d = a.dummy("d");
    let start = a.feet(d);
    let args = vec![
        RunValue::Entity(a.id(d)),
        RunValue::Entity(PLAYER),
        RunValue::Float(8.0),
    ];
    a.s.effect("knockback", args);
    a.s.ticks(30);
    let moved = a.feet(d) - start;
    // A dummy spawned on the floor is deflected by about 1 cm when it first moves.
    assert!((moved.x - predicted(8.0)).abs() < 0.02, "{moved}");
    assert!(moved.z.abs() < 0.02, "{moved}");
}

#[test]
fn a_knockback_on_a_reduced_npc_waits_two_ticks_for_full_simulation() {
    let mut a = arena(
        &[
            ("d", Vec3::new(3.0, 0.0, -3.0)),
            ("e", Vec3::new(-3.0, 0.0, -3.0)),
        ],
        |_| {},
    );
    let (d, e) = (a.dummy("d"), a.dummy("e"));
    a.s.f.world.resource_mut::<SimSettings>().budget = 0;
    for _ in 0..120 {
        if !full(&a, d) && !full(&a, e) {
            break;
        }
        a.s.tick();
    }
    assert!(!full(&a, d) && !full(&a, e));

    // `d` stays on the reduced update, so its knockback is dropped after 2 ticks.
    let start = a.feet(d);
    knockback(&mut a.s.f.world, d, Vec3::new(8.0, 0.0, 0.0));
    a.s.tick();
    assert!(a.s.f.world.has::<Knockback>(d));
    a.s.tick();
    assert!(!a.s.f.world.has::<Knockback>(d));
    a.s.ticks(20);
    assert_eq!(a.feet(d), start);

    // `e`, engaged, enters full simulation in the next tick, which applies its knockback.
    a.s.f.world.resource_mut::<SimSettings>().budget = 1;
    let start = a.feet(e);
    knockback(&mut a.s.f.world, e, Vec3::new(8.0, 0.0, 0.0));
    engage(&mut a.s.f.world, e, "test");
    a.s.tick();
    assert!(full(&a, e));
    a.s.ticks(30);
    let moved = a.feet(e) - start;
    assert!((moved.x - predicted(8.0)).abs() < 0.01, "{moved}");
    assert!(!full(&a, d));
}
