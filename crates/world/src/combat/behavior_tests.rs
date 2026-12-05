//! Combat behavior in the attack tests' yard: the opponent a Fighting NPC keeps, attack slots,
//! the attacks it starts, its movement, and fleeing.

use std::f32::consts::PI;

use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{Entity, Transform};
use mudwright_physics::{NavAgent, PhysicsWorld, TileCoord};

use super::start_chance;
use crate::combat::attack::tests::{
    Arena, PLAYER, Stagger, TICK, arena, arena_cast, arena_with, block, placed_as,
};
use crate::combat::{
    Attacking, CombatSettings, CombatState, Combatant, FleeCheck, HostilityCheck, SightCheck,
    combat_state, known_opponents, opponent, send_noise, slot_holders,
};
use crate::npc::{FullySimulated, Inert, SimSettings};
use crate::physics::Physics;
use crate::random::SimRandom;

/// Ticks in 0.5 s, the test styles' reaction time.
const REACTION: usize = 30;
/// The test capsules' radius.
const RADIUS: f32 = 0.3;

/// Makes `from` hostile to `to` exactly where `check` says so.
pub(crate) fn hostility(a: &mut Arena, check: impl Fn(u64, u64) -> bool + 'static) {
    a.s.f
        .world
        .insert_resource(HostilityCheck(Box::new(move |_, from, to| check(from, to))));
}

/// Turns `e` to face `yaw` radians from -Z, counterclockwise seen from above.
pub(crate) fn face(a: &mut Arena, e: Entity, yaw: f32) {
    a.s.f.world.get_mut::<Transform>(e).unwrap().rotation = Quat::from_rotation_y(yaw);
}

/// Builds the navmesh tiles around the origin, as frame step 2 would.
pub(crate) fn navmesh(a: &mut Arena) {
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
pub(crate) fn fighting(a: &mut Arena, e: Entity) {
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
    facing_player_in("", character, gap, |_| {})
}

/// [`facing_player`], with the content `extra`, and `before` run on the yard before the NPC
/// turns hostile.
fn facing_player_in(
    extra: &str,
    character: &str,
    gap: f32,
    before: impl FnOnce(&mut Arena),
) -> (Arena, Entity) {
    let at = Vec3::new(0.0, 0.0, -(gap + 2.0 * RADIUS));
    let mut a = arena_with(
        extra,
        &[placed_as("f", character, at, "")],
        false,
        |_| {},
        None,
        CombatSettings::default(),
    );
    let f = a.dummy("f");
    a.arm(f);
    face(&mut a, f, PI);
    before(&mut a);
    hostility(&mut a, |_, to| to == PLAYER);
    fighting(&mut a, f);
    (a, f)
}

/// A test character with the engine's default aggression, 0.5, and a punch.
const SPARRER: &str = r#"
[[character]]
id = "sparrer"
name = "Sparrer"
body = "bodies/dummy"
attacks = ["punch"]
combat_style = "brawler"
"#;

// req: ENG-CMB-049
#[test]
fn with_aggression_one_half_half_of_runs_start_an_attack_within_a_second() {
    // Tick 0 is the first tick after the NPC turns Fighting with its punch in range:
    // aggression 1 starts the punch in it.
    let (mut a, f) = facing_player("brute", 0.5);
    assert_eq!(attacking(&a, f), None);
    assert_eq!(starts(&mut a, f, 1), vec![(0, "punch".to_string())]);
    let runs: u64 = 1000;
    let started = (0..runs)
        .filter(|&seed| {
            let reseed = |a: &mut Arena| {
                a.s.f.world.insert_resource(SimRandom::seeded(seed));
            };
            let (mut a, f) = facing_player_in(SPARRER, "sparrer", 0.5, reseed);
            !starts(&mut a, f, 60).is_empty()
        })
        .count();
    let share = started as f64 / runs as f64;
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

#[test]
fn an_npc_whose_opponent_steps_back_while_it_approaches_still_comes_within_range() {
    let (mut a, f) = facing_player("brute", 4.0);
    navmesh(&mut a);
    while gap(&a, f) > 2.0 {
        a.s.tick();
    }
    // The player steps back by less than the distance at which its target moves, so the
    // target it walks to lies outside its punch's range.
    let p = a.player;
    a.put(p, 0.0, 0.4);
    let started = starts(&mut a, f, 3 * 60);
    assert_eq!(started.first().map(|s| s.1.as_str()), Some("punch"));
}

// req: ENG-CMB-024
#[test]
fn a_fleeing_npc_moves_away_from_its_opponent_and_starts_no_attack() {
    let yard = || {
        let (mut a, f) = facing_player("brute", 0.5);
        navmesh(&mut a);
        a.s.f
            .world
            .insert_resource(SightCheck(Box::new(|_, _, to| to == PLAYER)));
        (a, f)
    };
    // Without the flee check, it punches.
    let (mut a, f) = yard();
    assert!(!starts(&mut a, f, 60).is_empty(), "it punches");
    let (mut a, f) = yard();
    a.s.f
        .world
        .insert_resource(FleeCheck(Box::new(|_, _, _| true)));
    let mut last = gap(&a, f);
    for second in 0..10 {
        let started = starts(&mut a, f, 60);
        assert!(started.is_empty(), "{started:?} in second {second}");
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

/// A walker whose routine takes it to its marker `a` from 06:00 and to `b` from 12:00, and
/// which reacts in 1 s, forgets an opponent unseen for 1 s, and searches for 5 s.
pub(crate) const WALKER: &str = r#"[[activity]]
id = "stand"
loop = "idle"

[[combat_style]]
id = "watchful"
reaction_time = 1.0
memory_time = 1.0
search_time = 5.0

[[character]]
id = "walker"
name = "Walker"
body = "bodies/dummy"
combat_style = "watchful"

[[character.plans]]
id = "day"
periods = [
  { at = "06:00", role = "a", activity = "stand" },
  { at = "12:00", role = "b", activity = "stand" },
]

[[combat_style]]
id = "seeking"
reaction_time = 0.5
memory_time = 1.0
search_time = 20.0

[[character]]
id = "seeker"
name = "Seeker"
body = "bodies/dummy"
combat_style = "seeking"

"#;

/// A marker of the yard at `p`.
pub(crate) fn marker(id: &str, p: Vec3) -> String {
    format!("{{ id = \"{id}\", position = [{}, 0, {}] }}", p.x, p.z)
}

/// The yard with [`WALKER`]'s content, `entities`, and the scenery `scene`, on a navmesh.
pub(crate) fn yard(entities: &[String], scene: impl FnOnce(&mut PhysicsWorld)) -> Arena {
    let mut a = arena_with(
        WALKER,
        entities,
        false,
        scene,
        None,
        CombatSettings::default(),
    );
    navmesh(&mut a);
    a
}

/// The angle between where `e` faces and the direction to `p`, in degrees.
fn off_facing(a: &Arena, e: Entity, p: Vec3) -> f32 {
    let t = *a.s.f.world.get::<Transform>(e).unwrap();
    let forward = (t.rotation * Vec3::NEG_Z).with_y(0.0).normalize();
    let to = (p - t.translation).with_y(0.0).normalize();
    forward.dot(to).clamp(-1.0, 1.0).acos().to_degrees()
}

/// The horizontal distance between `e` and `p`.
pub(crate) fn flat(a: &Arena, e: Entity, p: Vec3) -> f32 {
    (a.feet(e) - p).with_y(0.0).length()
}

// req: ENG-CMB-065
#[test]
fn a_walking_npc_that_sees_a_hostile_target_stops_and_turns_to_face_it() {
    // Its routine walks it along z = 3 toward +x, past the player at the origin.
    let (ma, mb) = (Vec3::new(-12.0, 0.0, 3.0), Vec3::new(12.0, 0.0, 3.0));
    let mut a = yard(
        &[
            marker("ma", ma),
            marker("mb", mb),
            placed_as("w", "walker", ma, ", roles = { a = \"ma\", b = \"mb\" }"),
        ],
        |_| {},
    );
    let w = a.dummy("w");
    face(&mut a, w, -PI / 2.0);
    a.s.set_time(13, 0);
    for _ in 0..10 * 60 {
        a.s.tick();
        if a.feet(w).x > -7.0 {
            break;
        }
    }
    let before = a.feet(w);
    a.s.tick();
    assert!(
        (a.feet(w) - before).length() > 0.01,
        "it walks: {before} {}",
        a.feet(w)
    );
    hostility(&mut a, |_, to| to == PLAYER);
    let mut ticks = 0;
    while known_opponents(&a.s.f.world, w).is_empty() {
        a.s.tick();
        ticks += 1;
        assert!(ticks <= 8, "it saw the player");
    }
    let start = a.feet(w);
    let target = a.feet(a.player);
    assert!(
        off_facing(&a, w, target) > 20.0,
        "it doesn't face the player yet"
    );
    // Its reaction time of 1 s.
    for tick in 0..60 {
        a.s.tick();
        let moved = (a.feet(w) - start).length();
        assert!(moved < 0.1, "moved {moved} m by tick {tick}");
        if combat_state(&a.s.f.world, w) == CombatState::Fighting {
            assert!(tick >= 58, "Fighting after {tick} ticks");
            break;
        }
    }
    assert_eq!(combat_state(&a.s.f.world, w), CombatState::Fighting);
    let off = off_facing(&a, w, target);
    assert!(off <= 10.0, "{off}° off the target");
}

// req: ENG-CMB-020
#[test]
fn an_npc_whose_period_changes_in_a_fight_fights_on_and_then_walks_to_the_new_position() {
    let (ma, mb) = (Vec3::new(0.0, 0.0, -6.0), Vec3::new(15.0, 0.0, -6.0));
    let mut a = yard(
        &[
            marker("ma", ma),
            marker("mb", mb),
            placed_as("w", "walker", ma, ", roles = { a = \"ma\", b = \"mb\" }"),
        ],
        |_| {},
    );
    let w = a.dummy("w");
    face(&mut a, w, PI);
    // Two clock minutes, at 2 ticks a clock second, before 12:00.
    a.s.set_time(11, 58);
    a.s.ticks(10);
    assert!(flat(&a, w, ma) < 0.5, "at rest at its marker");
    hostility(&mut a, |_, to| to == PLAYER);
    fighting(&mut a, w);
    // Through 12:00 and 5 s beyond, it fights on, and doesn't walk off to its new marker.
    let ticks = (2 * 60 * 2 + 5 * 60) as usize;
    for tick in 0..ticks {
        a.s.tick();
        assert_eq!(
            combat_state(&a.s.f.world, w),
            CombatState::Fighting,
            "tick {tick}"
        );
        assert!(flat(&a, w, mb) > 14.0, "at {}", a.feet(w));
    }
    assert!(gap(&a, w) < 4.0, "{} m from the player", gap(&a, w));
    assert!(
        a.s.f
            .world
            .resource::<crate::clock::Clock>()
            .minutes_of_day()
            >= 12 * 60
    );
    // Forgiven, it searches and then calms down.
    hostility(&mut a, |_, _| false);
    for _ in 0..10 * 60 {
        a.s.tick();
        if combat_state(&a.s.f.world, w) == CombatState::Calm {
            break;
        }
    }
    assert_eq!(combat_state(&a.s.f.world, w), CombatState::Calm);
    let mut arrived = false;
    for _ in 0..60 * 60 {
        a.s.tick();
        if flat(&a, w, mb) <= 2.0 {
            arrived = true;
            break;
        }
    }
    assert!(arrived, "at {} after 60 s", a.feet(w));
}

/// Ticks until `e` comes within 2 m of `p`, at most 10 s; true if it does.
pub(crate) fn reaches(a: &mut Arena, e: Entity, p: Vec3) -> bool {
    (0..10 * 60).any(|_| {
        a.s.tick();
        flat(a, e, p) <= 2.0
    })
}

// req: ENG-CMB-052
#[test]
fn an_npc_that_hears_a_hostile_noise_15_m_away_walks_to_it() {
    let at = Vec3::new(0.0, 0.0, -10.0);
    let mut a = yard(&[placed_as("s", "seeker", at, "")], |_| {});
    let s = a.dummy("s");
    hostility(&mut a, |_, to| to == PLAYER);
    let noise = at + Vec3::new(15.0, 0.0, 0.0);
    send_noise(&a.s.f.world, noise, 20.0, PLAYER);
    a.s.tick();
    assert_eq!(combat_state(&a.s.f.world, s), CombatState::Alerted);
    assert!(reaches(&mut a, s, noise), "at {}", a.feet(s));
}

/// A wall from x = 1.5 to 3 between z = -8 and 2, which the player goes behind.
pub(crate) fn corner(w: &mut PhysicsWorld) {
    block(w, Vec3::new(1.5, 0.0, -8.0), Vec3::new(3.0, 3.0, 2.0));
}

// req: ENG-CMB-052
#[test]
fn an_npc_whose_opponent_disappears_around_a_corner_searches_where_it_was_last_seen() {
    let mut a = yard(
        &[placed_as("s", "seeker", Vec3::new(0.0, 0.0, -12.0), "")],
        corner,
    );
    let s = a.dummy("s");
    face(&mut a, s, PI);
    hostility(&mut a, |_, to| to == PLAYER);
    fighting(&mut a, s);
    // The player walks behind the wall at 3 m/s.
    let player = a.player;
    while a.feet(player).x < 6.0 {
        let p = a.feet(player);
        a.put(player, p.x + 3.0 * TICK, p.z);
        a.s.tick();
    }
    let gone = a.s.f.world.tick();
    let mut lost = None;
    while lost.is_none() {
        a.s.tick();
        if combat_state(&a.s.f.world, s) == CombatState::Searching {
            lost = a.s.f.world.get::<Combatant>(s).map(|c| c.search_point);
        }
        assert!(a.s.f.world.tick() - gone <= 3 * 60, "it lost the player");
    }
    let point = lost.unwrap();
    assert!(point.x < 3.0, "last seen before the wall, at {point}");
    let mut came = false;
    while a.s.f.world.tick() - gone < 10 * 60 {
        a.s.tick();
        if flat(&a, s, point) <= 2.0 {
            came = true;
            break;
        }
    }
    assert!(came, "at {} for {point}", a.feet(s));
    // A hostile noise during the search sends it there and restarts its search time.
    a.s.ticks(60);
    let noise = a.feet(s).with_y(0.0) + Vec3::new(-6.0, 0.0, -4.0);
    send_noise(&a.s.f.world, noise, 30.0, PLAYER);
    a.s.tick();
    let c = a.s.f.world.get::<Combatant>(s).unwrap().clone();
    assert_eq!(c.state(), CombatState::Searching);
    assert!(
        c.search_point.distance(noise) < 1.0e-4,
        "{}",
        c.search_point
    );
    assert_eq!(c.search, 20 * 60, "its search time restarted");
    assert!(reaches(&mut a, s, noise), "at {}", a.feet(s));
}

// req: ENG-CMB-046
#[test]
fn the_farthest_fighting_npc_that_loses_its_place_is_calm_and_its_routine_moves_it() {
    let mut a = yard(
        &[
            placed_as("d1", "dummy", Vec3::new(0.0, 0.0, -4.0), ""),
            placed_as("d2", "dummy", Vec3::new(0.0, 0.0, -6.0), ""),
            marker("ma", Vec3::new(0.0, 0.0, -8.0)),
            marker("mb", Vec3::new(10.0, 0.0, -8.0)),
            placed_as(
                "w",
                "walker",
                Vec3::new(0.0, 0.0, -8.0),
                ", roles = { a = \"ma\", b = \"mb\" }",
            ),
            placed_as("late", "dummy", Vec3::new(20.0, 0.0, 20.0), ""),
        ],
        |_| {},
    );
    let names = ["d1", "d2", "w"];
    let fighters: Vec<Entity> = names.iter().map(|n| a.dummy(n)).collect();
    let (w, late) = (a.dummy("w"), a.dummy("late"));
    for &f in &fighters {
        face(&mut a, f, PI);
    }
    a.s.f.world.resource_mut::<SimSettings>().budget = 3;
    a.s.ticks(20);
    assert!(!a.s.f.world.has::<FullySimulated>(late));
    let late_id = a.id(late);
    hostility(&mut a, move |_, to| to == PLAYER);
    for &f in &fighters {
        fighting(&mut a, f);
    }
    // Its period changes in the fight, so its routine would take it elsewhere.
    a.s.set_time(13, 0);
    a.s.tick();
    let at = a.feet(w);
    // A nearer NPC is engaged, so the budget is full of engaged NPCs and the farthest
    // Fighting one loses its place.
    a.put(late, 2.0, -2.0);
    crate::npc::engage(&mut a.s.f.world, late, "test");
    a.s.tick();
    assert_eq!(a.id(late), late_id);
    assert!(a.s.f.world.has::<FullySimulated>(late));
    assert!(!a.s.f.world.has::<FullySimulated>(w));
    assert_eq!(combat_state(&a.s.f.world, w), CombatState::Calm);
    assert!(known_opponents(&a.s.f.world, w).is_empty());
    for d in [fighters[0], fighters[1]] {
        assert_eq!(combat_state(&a.s.f.world, d), CombatState::Fighting);
    }
    let moved = (0..60).any(|_| {
        a.s.tick();
        flat(&a, w, at) > 0.01
    });
    assert!(moved, "its routine moved it within 1 s");
}

// req: ENG-CMB-046
#[test]
fn an_npc_that_unloads_with_its_area_is_stored_calm_with_no_known_opponents() {
    use mudwright_core::serial::Serial;
    let (mut a, f) = facing_player("brute", 2.0);
    let id = a.id(f);
    assert!(!known_opponents(&a.s.f.world, f).is_empty());
    a.s.f.update(1000.0);
    a.s.f.settle();
    assert!(
        matches!(
            a.s.f.streaming.resolve(id),
            crate::stream::Resolved::NotLoaded
        ),
        "the yard unloaded"
    );
    let stored =
        a.s.f
            .streaming
            .stored_component(id, "combatant")
            .and_then(|v| Combatant::from_value(&v))
            .unwrap_or_default();
    assert_eq!(stored.state(), CombatState::Calm);
    assert!(stored.opponents.is_empty());
}

// req: ENG-WORLD-007
#[test]
fn a_scripted_fight_within_10_m_of_the_bound_never_fires_the_bound_rules() {
    use crate::bound::BoundCheck;
    use crate::bounds::BOUND;
    use crate::combat::attack::tests::arena_at;

    // Four brutes around the player, who stands 5 m inside the bound, on a floor that ends
    // half a meter inside it.
    let origin = BOUND - 5.0;
    let names = ["b0", "b1", "b2", "b3"];
    let yaw = |i: usize| i as f32 * 0.5 * PI;
    let entities: Vec<String> = (0..names.len())
        .map(|i| {
            let at = Vec3::new(origin, 0.0, 0.0)
                + Quat::from_rotation_y(yaw(i)) * Vec3::new(0.0, 0.0, -3.6);
            placed_as(names[i], "brute", at, "")
        })
        .collect();
    let floor = move |p: &mut PhysicsWorld| {
        block(
            p,
            Vec3::new(origin - 30.0, -0.2, -30.0),
            Vec3::new(BOUND - 0.5, 0.0, 30.0),
        );
    };
    let mut a = arena_at(origin, &entities, floor, |_, _| {});
    let brutes: Vec<Entity> = names.iter().map(|n| a.dummy(n)).collect();
    for (i, &b) in brutes.iter().enumerate() {
        a.arm(b);
        face(&mut a, b, yaw(i) + PI);
    }
    hostility(&mut a, |_, to| to == PLAYER);
    a.s.tick();
    {
        let mut p = a.s.f.world.resource_mut::<Physics>();
        let (min, max) = (
            Vec3::new(origin - 15.0, -1.0, -15.0),
            Vec3::new(BOUND, 1.0, 15.0),
        );
        for c in TileCoord::under(min, max) {
            let input = p.world.tile_input(c, NavAgent::default());
            p.world.insert_tile(input.build().unwrap()).unwrap();
        }
    }
    // 30 s of the fight, the player swinging every 40 ticks, with the bound rules checked
    // after every tick.
    let mut bound = BoundCheck::new();
    for tick in 0..30 * 60 {
        if tick % 40 == 0 && a.window(a.player).is_none() {
            a.start(a.player, "bash").unwrap();
        }
        a.s.tick();
        let fired = bound.check(&mut a.s.f.world, &mut a.s.f.streaming, a.player);
        assert!(fired.is_empty(), "{fired:?} at tick {tick}");
        let x = a.feet(a.player).x;
        assert!((BOUND - 10.0..BOUND).contains(&x), "the player at x = {x}");
    }
    for &b in &brutes {
        assert_eq!(combat_state(&a.s.f.world, b), CombatState::Fighting);
    }
    let hits = a.hits();
    assert!(a.targets().contains(&PLAYER), "no brute hit the player");
    assert!(
        hits.iter().any(|h| h.attacker == PLAYER),
        "the player never hit"
    );
}
