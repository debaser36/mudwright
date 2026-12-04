//! Combat behavior in the attack tests' yard: the opponent a Fighting NPC keeps, attack slots,
//! the attacks it starts, its movement, and fleeing.

use std::f32::consts::PI;

use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{Entity, Transform};
use mudwright_physics::{NavAgent, TileCoord};

use super::{draw, start_chance};
use crate::combat::attack::tests::{Arena, PLAYER, Stagger, TICK, arena, arena_cast};
use crate::combat::{
    Attacking, CombatSettings, CombatState, FleeCheck, HostilityCheck, SightCheck, combat_state,
    opponent, slot_holders,
};
use crate::npc::Inert;
use crate::physics::Physics;
use crate::random::SimRandom;

/// Ticks in 0.5 s, the test styles' reaction time.
const REACTION: usize = 30;
/// The test capsules' radius.
const RADIUS: f32 = 0.3;

/// Makes `from` hostile to `to` exactly where `check` says so.
fn hostility(a: &mut Arena, check: impl Fn(u64, u64) -> bool + 'static) {
    a.s.f
        .world
        .insert_resource(HostilityCheck(Box::new(move |_, from, to| check(from, to))));
}

/// Turns `e` to face `yaw` radians from -Z, counterclockwise seen from above.
fn face(a: &mut Arena, e: Entity, yaw: f32) {
    a.s.f.world.get_mut::<Transform>(e).unwrap().rotation = Quat::from_rotation_y(yaw);
}

/// Builds the navmesh tiles around the origin, as frame step 2 would.
fn navmesh(a: &mut Arena) {
    let mut p = a.s.f.world.resource_mut::<Physics>();
    for (x, z) in [(-1, -1), (-1, 0), (0, -1), (0, 0)] {
        let input = p.world.tile_input(TileCoord { x, z }, NavAgent::default());
        p.world.insert_tile(input.build().unwrap()).unwrap();
    }
}

/// The horizontal distance between the capsule surfaces of `e` and the player.
fn gap(a: &Arena, e: Entity) -> f32 {
    (a.feet(e) - a.feet(a.player)).with_y(0.0).length() - 2.0 * RADIUS
}

/// The attack `e` makes, if any.
fn attacking(a: &Arena, e: Entity) -> Option<String> {
    a.s.f.world.get::<Attacking>(e).map(|at| at.attack.clone())
}

/// Ticks until `e` is Fighting, at most a second past its reaction time.
fn fighting(a: &mut Arena, e: Entity) {
    for _ in 0..REACTION + 60 {
        if combat_state(&a.s.f.world, e) == CombatState::Fighting {
            return;
        }
        a.s.tick();
    }
    panic!("never Fighting");
}

/// The attacks `e` starts over `ticks` ticks, with the tick each started in.
fn starts(a: &mut Arena, e: Entity, ticks: usize) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut last = attacking(a, e);
    for tick in 0..ticks {
        a.s.tick();
        let now = attacking(a, e);
        if let Some(at) = &now
            && last.as_ref() != Some(at)
        {
            out.push((tick, at.clone()));
        }
        last = now;
    }
    out
}

/// An NPC at `gap` from the player between capsule surfaces, in front of it and facing it,
/// hostile to it and Fighting it; `character` places it.
fn facing_player(character: &str, gap: f32) -> (Arena, Entity) {
    let at = Vec3::new(0.0, 0.0, -(gap + 2.0 * RADIUS));
    let mut a = arena_cast(
        &[("f", character, at)],
        false,
        |_| {},
        None,
        CombatSettings::default(),
    );
    let f = a.dummy("f");
    a.arm(f);
    face(&mut a, f, PI);
    hostility(&mut a, |_, to| to == PLAYER);
    fighting(&mut a, f);
    (a, f)
}

// req: ENG-CMB-049
#[test]
fn with_aggression_one_half_half_of_runs_start_an_attack_within_a_second() {
    let chance = start_chance(0.5, TICK);
    let runs = 1000;
    let started = (0..runs)
        .filter(|&seed| {
            let mut rng = SimRandom::seeded(seed);
            (0..60).any(|_| draw(&mut rng, chance, &[1.0]).is_some())
        })
        .count();
    let share = started as f64 / f64::from(runs as u32);
    assert!((0.45..=0.55).contains(&share), "{share}");
    // Aggression 1 starts in the first tick, and 0 never.
    assert_eq!(start_chance(1.0, TICK), 1.0);
    assert_eq!(start_chance(0.0, TICK), 0.0);
}

// req: ENG-CMB-049
#[test]
fn a_fighting_npc_whose_attack_fits_starts_one() {
    let (mut a, f) = facing_player("brute", 0.5);
    let started = starts(&mut a, f, 60);
    assert_eq!(started.first().map(|s| s.1.as_str()), Some("punch"));
}

// req: ENG-CMB-023
#[test]
fn an_npc_starts_only_attacks_whose_range_fits_and_whose_cooldown_passed() {
    let (mut a, f) = facing_player("dummy", 4.0);
    let fid = a.id(f);
    a.wield_on(fid, "pike");
    let far = starts(&mut a, f, 600);
    assert!(far.iter().all(|s| s.1 == "lunge"), "{far:?}");
    assert!(!far.is_empty(), "the lunge fits at 4 m");
    a.put(f, 0.0, -(2.0 + 2.0 * RADIUS));
    let near = starts(&mut a, f, 20 * 60);
    let thrusts: Vec<usize> = near
        .iter()
        .filter(|s| s.1 == "thrust")
        .map(|s| s.0)
        .collect();
    assert!(thrusts.len() >= 3, "{near:?}");
    for pair in thrusts.windows(2) {
        assert!(pair[1] - pair[0] >= 300, "{thrusts:?}");
    }
    assert!(
        near.iter().all(|s| s.1 == "thrust"),
        "the lunge doesn't fit at 2 m"
    );
}

// req: ENG-CMB-040
#[test]
fn an_npc_without_arrows_never_starts_its_bow_attack() {
    let (mut a, f) = facing_player("dummy", 10.0);
    let fid = a.id(f);
    a.wield_on(fid, "longbow");
    assert!(starts(&mut a, f, 60 * 60).is_empty());
}

// req: ENG-CMB-022
#[test]
fn an_npc_keeps_its_opponent_until_another_is_nearer_by_the_margin() {
    let mut a = arena(
        &[
            ("w", Vec3::new(0.0, 0.0, -10.0)),
            ("t1", Vec3::new(-2.0, 0.0, -15.0)),
            ("t2", Vec3::new(2.0, 0.0, -15.0)),
        ],
        |_| {},
    );
    let (w, t1, t2) = (a.dummy("w"), a.dummy("t1"), a.dummy("t2"));
    let (wid, ids) = (a.id(w), [a.id(t1), a.id(t2)]);
    hostility(&mut a, move |from, to| from == wid && ids.contains(&to));
    fighting(&mut a, w);
    a.s.ticks(8);
    let mut chosen = opponent(&a.s.f.world, w).unwrap();
    let mut changes = 0;
    // Their distances swing 0.5 m either side of 5 m, opposite to each other.
    for tick in 0..30 * 60 {
        let swing = 0.5 * (tick as f32 * TICK * PI).sin();
        let at = a.feet(w);
        a.put(t1, at.x - 2.0, at.z - (5.0f32.powi(2) - 4.0).sqrt() - swing);
        a.put(t2, at.x + 2.0, at.z - (5.0f32.powi(2) - 4.0).sqrt() + swing);
        a.s.tick();
        let now = opponent(&a.s.f.world, w).unwrap();
        assert_eq!(now, chosen, "tick {tick}");
    }
    // The other comes 3 m nearer than the opponent.
    let other = if chosen == ids[0] { t2 } else { t1 };
    let at = a.feet(w);
    // Straight ahead of the watcher, so it stays in its view cone.
    a.put(other, at.x, at.z - 2.0);
    for _ in 0..120 {
        a.s.tick();
        let now = opponent(&a.s.f.world, w).unwrap();
        if now != chosen {
            changes += 1;
            chosen = now;
        }
    }
    assert_eq!(changes, 1);
    assert_eq!(chosen, a.id(other));
}

// req: ENG-CMB-081
#[test]
fn a_fighting_npc_with_no_attack_keeps_its_preferred_distance_and_never_attacks() {
    let (mut a, f) = facing_player("dummy", 8.0);
    navmesh(&mut a);
    // The engine's default preferred distance.
    let preferred = 3.0;
    let mut there = false;
    for tick in 0..30 * 60 {
        a.s.tick();
        let d = gap(&a, f);
        there |= (d - preferred).abs() <= 1.0;
        if there {
            assert!((d - preferred).abs() <= 1.0, "{d} m at tick {tick}");
        }
        assert!(attacking(&a, f).is_none());
    }
    assert!(there, "it came to its preferred distance");
}

// req: ENG-CMB-024
#[test]
fn a_fleeing_npc_moves_away_from_its_opponent_and_starts_no_attack() {
    let (mut a, f) = facing_player("brute", 0.5);
    navmesh(&mut a);
    a.s.f
        .world
        .insert_resource(SightCheck(Box::new(|_, _, to| to == PLAYER)));
    a.s.f
        .world
        .insert_resource(FleeCheck(Box::new(|_, _, _| true)));
    let mut last = gap(&a, f);
    for second in 0..10 {
        for _ in 0..60 {
            a.s.tick();
            assert!(attacking(&a, f).is_none() || second == 0);
        }
        let d = gap(&a, f);
        assert!(d > last, "{d} m after {last} m in second {second}");
        last = d;
    }
}

/// `n` brutes around the player 3.6 m away, facing it and hostile to it, with a slot limit of
/// `limit`, on a navmesh.
fn crowd(n: usize, limit: usize) -> (Arena, Vec<Entity>) {
    let names: Vec<String> = (0..n).map(|i| format!("b{i}")).collect();
    let at = |i: usize| {
        let yaw = i as f32 / n as f32 * 2.0 * PI;
        Quat::from_rotation_y(yaw) * Vec3::new(0.0, 0.0, -3.6)
    };
    let cast: Vec<(&str, &str, Vec3)> = names
        .iter()
        .enumerate()
        .map(|(i, name)| (name.as_str(), "brute", at(i)))
        .collect();
    let settings = CombatSettings {
        slot_limit: limit,
        ..CombatSettings::default()
    };
    let mut a = arena_cast(&cast, false, |_| {}, None, settings);
    let brutes: Vec<Entity> = names.iter().map(|n| a.dummy(n)).collect();
    for (i, &b) in brutes.iter().enumerate() {
        a.arm(b);
        face(&mut a, b, i as f32 / n as f32 * 2.0 * PI + PI);
    }
    hostility(&mut a, |_, to| to == PLAYER);
    a.s.tick();
    navmesh(&mut a);
    (a, brutes)
}

// req: ENG-CMB-019
#[test]
fn no_more_npcs_than_the_slot_limit_attack_one_target_and_every_one_gets_its_turn() {
    let (mut a, brutes) = crowd(10, 2);
    let mut attacked = vec![false; brutes.len()];
    for tick in 0..60 * 60 {
        a.s.tick();
        let melee = brutes
            .iter()
            .filter(|b| attacking(&a, **b).is_some())
            .count();
        assert!(melee <= 2, "{melee} attack at tick {tick}");
        assert!(slot_holders(&a.s.f.world, PLAYER).len() <= 2);
        for (i, b) in brutes.iter().enumerate() {
            attacked[i] |= attacking(&a, *b).is_some();
        }
    }
    assert!(attacked.iter().all(|a| *a), "{attacked:?}");
}

/// Two brutes within reach of the player with a slot limit of 1: the one that took the slot
/// in its hit window, and the one waiting for it.
fn waiting_pair() -> (Arena, Entity, Entity) {
    let settings = CombatSettings {
        slot_limit: 1,
        ..CombatSettings::default()
    };
    let mut a = arena_cast(
        &[
            ("b0", "brute", Vec3::new(-0.4, 0.0, -1.0)),
            ("b1", "brute", Vec3::new(0.4, 0.0, -1.0)),
        ],
        false,
        |_| {},
        None,
        settings,
    );
    let (b0, b1) = (a.dummy("b0"), a.dummy("b1"));
    for b in [b0, b1] {
        a.arm(b);
        face(&mut a, b, PI);
    }
    hostility(&mut a, |_, to| to == PLAYER);
    fighting(&mut a, b0);
    fighting(&mut a, b1);
    let holder = (0..120)
        .find_map(|_| {
            a.s.tick();
            let held = slot_holders(&a.s.f.world, PLAYER);
            assert!(held.len() <= 1);
            held.first().copied()
        })
        .expect("a slot is taken");
    let (holder, waiter) = if holder == a.id(b0) {
        (b0, b1)
    } else {
        (b1, b0)
    };
    assert!(attacking(&a, waiter).is_none());
    // Into its hit window.
    while a.window(holder) != Some(crate::combat::Window::Open) {
        a.s.tick();
    }
    (a, holder, waiter)
}

/// Ticks until `waiter` holds the slot on the player, at most 1 s.
fn takes_slot(a: &mut Arena, waiter: Entity) -> bool {
    let id = a.id(waiter);
    (0..60).any(|_| {
        a.s.tick();
        slot_holders(&a.s.f.world, PLAYER) == vec![id]
    })
}

// req: ENG-CMB-042
#[test]
fn a_waiting_npc_takes_the_slot_a_staggered_attacker_freed() {
    let (mut a, holder, waiter) = waiting_pair();
    a.s.f.world.resource_mut::<Stagger>().0 = Some(holder);
    assert!(takes_slot(&mut a, waiter));
}

// req: ENG-CMB-059
#[test]
fn a_waiting_npc_takes_the_slot_an_attacker_marked_inert_freed() {
    let (mut a, holder, waiter) = waiting_pair();
    a.s.f.world.insert(holder, Inert {});
    assert!(takes_slot(&mut a, waiter));
}
