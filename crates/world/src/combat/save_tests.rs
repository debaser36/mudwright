//! Combat across a save and load (ENG-CMB, Determinism and saves): combat states, known
//! opponents, and search points; an attack in progress with what it hit; cooldowns and
//! timers; and combat's engagement reason, added again on load.

use std::f32::consts::PI;

use log::Level;
use mudwright_core::math::Vec3;
use mudwright_ecs::Entity;
use mudwright_physics::PhysicsWorld;

use super::attack::tests::{Arena, PLAYER, TICK, arena, arena_from, arena_with, placed_as};
use super::behavior::tests::{
    WALKER, corner, face, fighting, flat, hostility, marker, navmesh, reaches, yard,
};
use crate::combat::{
    Attacking, COMBAT_REASON, CombatSettings, CombatState, Combatant, Cooldown, Cooldowns,
    StartError, Window, add_opponent, combat_state, known_opponents, send_noise, set_combat_state,
};
use crate::npc::{Engaged, FullySimulated, SimSettings};
use crate::state::{WorldState, capture, decode_body, encode_body, schema_of};
use crate::testkit::logs;

/// A save of `a`, through its encoding.
fn saved(a: &Arena) -> WorldState {
    let schema = schema_of(&a.s.f.world);
    let state = capture(&a.s.f.world, &a.s.f.streaming, "vale", 0);
    decode_body(&encode_body(&state, &schema).unwrap(), &schema).unwrap()
}

/// `a`'s save loaded into a new yard of [`WALKER`]'s content with `entities` and `scene`, on a
/// navmesh, with no tick run yet.
fn loaded_yard(a: &Arena, entities: &[String], scene: impl FnOnce(&mut PhysicsWorld)) -> Arena {
    let state = saved(a);
    let mut l = arena_with(
        WALKER,
        entities,
        false,
        scene,
        Some(&state),
        CombatSettings::default(),
    );
    navmesh(&mut l);
    l
}

fn combatant(a: &Arena, e: Entity) -> Combatant {
    a.s.f.world.get::<Combatant>(e).unwrap().clone()
}

/// Whether `e` holds combat's engagement reason.
fn engaged(a: &Arena, e: Entity) -> bool {
    a.s.f
        .world
        .get::<Engaged>(e)
        .is_some_and(|en| en.reasons.contains(COMBAT_REASON))
}

// req: ENG-CMB-026
#[test]
fn an_npc_saved_searching_around_a_corner_searches_toward_the_same_point_after_a_load() {
    let entities = [placed_as("s", "seeker", Vec3::new(0.0, 0.0, -12.0), "")];
    let mut a = yard(&entities, corner);
    let s = a.dummy("s");
    face(&mut a, s, PI);
    hostility(&mut a, |_, to| to == PLAYER);
    fighting(&mut a, s);
    // The player walks behind the wall at 3 m/s, and the seeker loses it.
    let player = a.player;
    while a.feet(player).x < 6.0 {
        let p = a.feet(player);
        a.put(player, p.x + 3.0 * TICK, p.z);
        a.s.tick();
    }
    for _ in 0..3 * 60 {
        if combat_state(&a.s.f.world, s) == CombatState::Searching {
            break;
        }
        a.s.tick();
    }
    let before = combatant(&a, s);
    assert_eq!(before.state(), CombatState::Searching);
    let point = before.search_point;
    assert!(point.x < 3.0, "last seen before the wall, at {point}");
    let at = a.feet(s);
    assert!(flat(&a, s, point) > 3.0, "it has yet to walk there");

    let mut l = loaded_yard(&a, &entities, corner);
    hostility(&mut l, |_, to| to == PLAYER);
    let ls = l.dummy("s");
    let after = combatant(&l, ls);
    assert_eq!(after.state(), CombatState::Searching);
    assert!(
        after.search_point.distance(point) < 0.01,
        "{} for {point}",
        after.search_point
    );
    assert_eq!(after, before, "its timers and opponents too");
    assert!((l.feet(ls) - at).length() < 0.01, "at {}", l.feet(ls));
    assert!(reaches(&mut l, ls, point), "at {} for {point}", l.feet(ls));
    assert_eq!(combat_state(&l.s.f.world, ls), CombatState::Searching);
}

// req: ENG-CMB-026
#[test]
fn a_routine_npc_saved_alerted_off_its_route_spawns_where_it_was_saved() {
    let entities = [
        marker("ma", Vec3::new(0.0, 0.0, -8.0)),
        marker("mb", Vec3::new(10.0, 0.0, -8.0)),
        placed_as(
            "w",
            "walker",
            Vec3::new(0.0, 0.0, -8.0),
            ", roles = { a = \"ma\", b = \"mb\" }",
        ),
    ];
    let mut a = yard(&entities, |_| {});
    let w = a.dummy("w");
    hostility(&mut a, |_, to| to == PLAYER);
    let noise = Vec3::new(-4.0, 0.0, -13.0);
    send_noise(&a.s.f.world, noise, 20.0, PLAYER);
    a.s.tick();
    assert_eq!(combat_state(&a.s.f.world, w), CombatState::Alerted);
    a.s.ticks(90);
    let at = a.feet(w);
    for m in [Vec3::new(0.0, 0.0, -8.0), Vec3::new(10.0, 0.0, -8.0)] {
        assert!(flat(&a, w, m) > 1.0, "it left its route, at {at}");
    }
    let before = combatant(&a, w);

    let mut l = loaded_yard(&a, &entities, |_| {});
    hostility(&mut l, |_, to| to == PLAYER);
    let lw = l.dummy("w");
    assert!(
        (l.feet(lw) - at).length() < 0.01,
        "at {} for {at}",
        l.feet(lw)
    );
    assert_eq!(combatant(&l, lw), before);
    let far = flat(&l, lw, noise);
    l.s.ticks(30);
    assert_eq!(combat_state(&l.s.f.world, lw), CombatState::Alerted);
    assert!(flat(&l, lw, noise) < far - 0.2, "it walks on to the noise");
}

// req: ENG-CMB-026
#[test]
fn a_known_opponent_that_no_longer_exists_after_a_load_is_dropped_with_a_warning() {
    const GHOST: u64 = 2_000_000;
    logs::start();
    let dummies = [("d", Vec3::new(0.0, 0.0, -4.0))];
    let mut a = arena(&dummies, |_| {});
    let d = a.dummy("d");
    let seen = Vec3::new(0.5, 0.0, 0.25);
    add_opponent(&mut a.s.f.world, d, PLAYER, seen);
    add_opponent(&mut a.s.f.world, d, GHOST, Vec3::new(3.0, 0.0, -2.0));

    let l = arena_from(&dummies, false, |_| {}, Some(&saved(&a)));
    let ld = l.dummy("d");
    let known = known_opponents(&l.s.f.world, ld);
    assert_eq!(known.len(), 1, "{known:?}");
    assert_eq!(known[0].id, PLAYER);
    assert!(known[0].position.distance(seen) < 0.01);
    let warnings: Vec<String> = logs::at(Level::Warn)
        .into_iter()
        .filter(|w| w.contains("known opponent"))
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains(&format!("{GHOST:#x}")),
        "{}",
        warnings[0]
    );
}

// req: ENG-CMB-066
#[test]
fn a_volume_saved_in_its_window_after_hitting_a_target_doesnt_hit_it_again_after_a_load() {
    let dummies = [("d", Vec3::new(0.0, 0.0, -1.5))];
    let mut a = arena(&dummies, |_| {});
    let p = a.player;
    let d = a.id(a.dummy("d"));
    a.start(p, "bash").unwrap();
    for _ in 0..60 {
        if !a.targets().is_empty() {
            break;
        }
        a.s.tick();
    }
    assert_eq!(a.targets(), vec![d]);
    assert_eq!(a.window(p), Some(Window::Open));

    let mut l = arena_from(&dummies, false, |_| {}, Some(&saved(&a)));
    let lp = l.player;
    assert_eq!(l.s.f.world.get::<Attacking>(lp).unwrap().hit, vec![d]);
    // The window runs on for as many ticks as it does unsaved, and the target stays in it.
    let open = |a: &mut Arena, p: Entity| {
        let mut n = 0;
        for _ in 0..60 {
            a.s.tick();
            match a.window(p) {
                Some(Window::Open) => n += 1,
                None => break,
                _ => {}
            }
        }
        n
    };
    let left = open(&mut l, lp);
    assert!(left >= 5, "{left} ticks of the window were left");
    assert_eq!(left, open(&mut a, p));
    assert!(l.targets().is_empty(), "{:?}", l.hits());
    assert_eq!(a.targets(), vec![d], "nor unsaved");
}

// req: ENG-CMB-067
#[test]
fn an_npc_saved_with_3_s_of_cooldown_and_10_s_of_search_left_keeps_both_after_a_load() {
    let dummies = [("d", Vec3::new(0.0, 0.0, -4.0))];
    let mut a = arena(&dummies, |_| {});
    let d = a.dummy("d");
    a.arm(d);
    set_combat_state(&mut a.s.f.world, d, CombatState::Searching);
    let here = a.feet(d);
    {
        let mut c = a.s.f.world.get_mut::<Combatant>(d).unwrap();
        c.search = 10 * 60;
        c.search_point = here;
    }
    a.s.f.world.insert(
        d,
        Cooldowns {
            left: vec![Cooldown {
                attack: "cooling".to_owned(),
                ticks: 3 * 60,
            }],
        },
    );

    let mut l = arena_from(&dummies, false, |_| {}, Some(&saved(&a)));
    let ld = l.dummy("d");
    let mut started = None;
    let mut calm = None;
    for tick in 1usize..=12 * 60 {
        l.s.tick();
        if started.is_none() {
            match l.start(ld, "cooling") {
                Ok(()) => started = Some(tick),
                Err(e) => assert_eq!(e, StartError::CoolingDown, "tick {tick}"),
            }
        }
        if combat_state(&l.s.f.world, ld) == CombatState::Calm {
            calm = Some(tick);
            break;
        }
    }
    let started = started.unwrap();
    assert!(started.abs_diff(3 * 60) <= 1, "started in tick {started}");
    let calm = calm.unwrap();
    assert!(calm.abs_diff(10 * 60) <= 1, "Calm in tick {calm}");
}

// req: ENG-CMB-068, ENG-CMB-026
#[test]
fn after_a_load_3_fighting_npcs_and_1_searching_are_engaged_in_the_first_tick() {
    let fighters = [
        ("f1", Vec3::new(-2.0, 0.0, -3.0)),
        ("f2", Vec3::new(0.0, 0.0, -3.0)),
        ("f3", Vec3::new(2.0, 0.0, -3.0)),
    ];
    let mut dummies = fighters.to_vec();
    // The searcher, and two bystanders nearer the player, which face away from it.
    dummies.extend([
        ("s", Vec3::new(0.0, 0.0, -10.0)),
        ("b1", Vec3::new(-1.0, 0.0, 2.0)),
        ("b2", Vec3::new(1.0, 0.0, 2.0)),
    ]);
    let mut a = arena(&dummies, |_| {});
    let names = ["f1", "f2", "f3", "s"];
    let ids: Vec<u64> = fighters.iter().map(|(n, _)| a.id(a.dummy(n))).collect();
    let hostile = move |from: u64, to: u64| to == PLAYER && ids.contains(&from);
    for (n, _) in fighters {
        let f = a.dummy(n);
        face(&mut a, f, PI);
    }
    for n in ["b1", "b2"] {
        let b = a.dummy(n);
        face(&mut a, b, PI);
    }
    hostility(&mut a, hostile.clone());
    for (n, _) in fighters {
        let f = a.dummy(n);
        fighting(&mut a, f);
    }
    let s = a.dummy("s");
    set_combat_state(&mut a.s.f.world, s, CombatState::Searching);
    let before: Vec<Combatant> = names.iter().map(|n| combatant(&a, a.dummy(n))).collect();
    for c in &before[..3] {
        assert_eq!(c.state(), CombatState::Fighting);
        assert_eq!(c.opponents.len(), 1);
    }

    let mut l = arena_from(&dummies, false, |_| {}, Some(&saved(&a)));
    hostility(&mut l, hostile);
    // The budget holds only 4: the bystanders are nearer, so without combat's reason one of
    // the 4 would wait.
    l.s.f.world.resource_mut::<SimSettings>().budget = 4;
    for (n, c) in names.iter().zip(&before) {
        let e = l.dummy(n);
        assert_eq!(&combatant(&l, e), c, "{n}");
    }
    l.s.tick();
    for n in names {
        let e = l.dummy(n);
        assert!(engaged(&l, e), "{n} is engaged");
        assert!(
            l.s.f.world.has::<FullySimulated>(e),
            "{n} is fully simulated"
        );
    }
    for n in ["b1", "b2"] {
        assert!(!l.s.f.world.has::<FullySimulated>(l.dummy(n)), "{n}");
    }
}
