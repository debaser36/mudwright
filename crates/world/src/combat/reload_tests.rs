//! Combat content changed by hot reload (ENG-CMB, Hot reload and failures): a changed attack
//! applies to an attack in progress from the next tick, a removed one ends it with a warning,
//! and a changed combat style applies to the NPCs using it.

use std::f32::consts::PI;
use std::time::{Duration, Instant};

use log::Level;
use mudwright_core::math::Vec3;
use mudwright_ecs::Entity;

use super::attack::tests::{Arena, PLAYER, arena_with, placed_as};
use super::behavior::tests::{face, fighting, hostility, navmesh};
use crate::combat::{Attacking, COMBAT_REASON, CombatSettings, Window, acquire_slot, slot_holders};
use crate::npc::Engaged;
use crate::testkit::{logs, within_budget};

/// A test attack on the `bash` cue, its window 12 ticks from 7 ticks after its start, and its
/// box reaching 2 m in front of the attacker; a test style and a character that uses it.
const EXTRA: &str = r#"[[attack]]
id = "sweep"
cue = "bash"
hit_mode = "volume"
volume = { shape = "box", size = [1.0, 1.8, 2.0], offset = [0.0, 0.9, -1.0] }

[[combat_style]]
id = "wary"
preferred_distance = 2.0
reaction_time = 0.5
memory_time = 10.0
search_time = 10.0

[[character]]
id = "waiter"
name = "Waiter"
body = "bodies/dummy"
attacks = ["punch"]
combat_style = "wary"

"#;

/// The test capsules' radius.
const RADIUS: f32 = 0.3;

/// The yard with [`EXTRA`], the dummies `dummies`, and `settings`.
fn yard(dummies: &[(&str, &str, Vec3)], settings: CombatSettings) -> Arena {
    let entities: Vec<String> = dummies
        .iter()
        .map(|&(id, character, p)| placed_as(id, character, p, ""))
        .collect();
    arena_with(EXTRA, &entities, false, |_| {}, None, settings)
}

/// Ticks until the attacker's hit window is open.
fn into_window(a: &mut Arena, attacker: Entity) {
    for _ in 0..30 {
        if a.window(attacker) == Some(Window::Open) {
            return;
        }
        a.s.tick();
    }
    panic!("the window never opened");
}

/// `a`'s content with `from` replaced by `to`, which it must hold.
fn edited(a: &Arena, from: &str, to: &str) -> String {
    let out = a.content.replace(from, to);
    assert_ne!(out, a.content, "the content holds {from:?}");
    out
}

const SWEEP_VOLUME: &str = "id = \"sweep\"\ncue = \"bash\"\nhit_mode = \"volume\"\nvolume = { shape = \"box\", size = [1.0, 1.8, 2.0], offset = [0.0, 0.9, -1.0] }\n";

// req: ENG-CMB-035
#[test]
fn an_enlarged_volume_hits_a_target_just_outside_the_old_one_and_none_hit_again() {
    // `near` stands in the volume; `far`'s capsule starts 0.2 m beyond its end.
    let mut a = yard(
        &[
            ("near", "dummy", Vec3::new(0.0, 0.0, -1.5)),
            ("far", "dummy", Vec3::new(0.0, 0.0, -2.5)),
        ],
        CombatSettings::default(),
    );
    let (p, near, far) = (a.player, a.dummy("near"), a.dummy("far"));
    let (near_id, far_id) = (a.id(near), a.id(far));
    a.start(p, "sweep").unwrap();
    into_window(&mut a, p);
    a.s.ticks(3);
    assert_eq!(a.targets(), vec![near_id], "only `near` before the change");
    assert_eq!(a.window(p), Some(Window::Open));

    // 3 m deep instead of 2, so it reaches 3 m in front of the player.
    let bigger = edited(
        &a,
        SWEEP_VOLUME,
        &SWEEP_VOLUME.replace(
            "size = [1.0, 1.8, 2.0], offset = [0.0, 0.9, -1.0]",
            "size = [1.0, 1.8, 3.0], offset = [0.0, 0.9, -1.5]",
        ),
    );
    let start = Instant::now();
    a.s.reload(&bigger);
    a.s.tick();
    within_budget(
        "the enlarged volume hitting",
        start.elapsed(),
        Duration::from_secs(2),
    );
    assert_eq!(a.targets(), vec![near_id, far_id], "`far` in the next tick");
    let cue = a.s.f.world.get::<Attacking>(p).unwrap().cue.clone();
    assert_eq!(cue, "bash", "the attack keeps its cue");
    // Through the rest of the window, neither is hit again.
    a.s.ticks(20);
    assert_eq!(a.window(p), None, "the attack ended with its cue");
    assert_eq!(a.targets(), vec![near_id, far_id]);
}

/// The player and `x`, facing each other 1.5 m apart, both making the test attack into their
/// windows, where each hits the other; `y` parked out of reach. With `remove`, the attack's
/// entry is then removed. Then `y` steps into the player's volume for the rest of the window.
/// Returns the targets hit after that point, and the warnings logged.
fn removal(remove: bool) -> (Vec<u64>, Vec<String>, Arena) {
    logs::start();
    let mut a = yard(
        &[
            ("x", "dummy", Vec3::new(0.0, 0.0, -1.5)),
            ("y", "dummy", Vec3::new(8.0, 0.0, 8.0)),
        ],
        CombatSettings::default(),
    );
    let (p, x, y) = (a.player, a.dummy("x"), a.dummy("y"));
    a.arm(x);
    face(&mut a, x, PI);
    a.s.ticks(2);
    a.start(p, "sweep").unwrap();
    a.start(x, "sweep").unwrap();
    into_window(&mut a, p);
    a.s.tick();
    assert_eq!(a.window(x), Some(Window::Open));
    let mut hit = a.targets();
    hit.sort_unstable();
    assert_eq!(hit, vec![PLAYER, a.id(x)], "each hit the other");
    if remove {
        let gone = edited(&a, &format!("[[attack]]\n{SWEEP_VOLUME}"), "");
        a.s.reload(&gone);
    }
    // Clear of both capsules, inside the player's volume.
    a.put(y, 0.45, -0.75);
    let before = a.targets().len();
    a.s.ticks(20);
    let after = a.targets().split_off(before);
    let warnings = logs::at(Level::Warn)
        .into_iter()
        .filter(|w| w.contains("removed"))
        .collect();
    (after, warnings, a)
}

// req: ENG-CMB-062
#[test]
fn removing_an_attack_in_its_window_ends_its_attacks_with_one_warning() {
    let (after, warnings, a) = removal(true);
    assert!(after.is_empty(), "{after:?}");
    assert_eq!(a.window(a.player), None, "the player's attack ended");
    assert_eq!(a.window(a.dummy("x")), None, "`x`'s attack ended");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("`sweep`"), "{}", warnings[0]);
    // Unchanged, both attacks hit `y` in their windows.
    let (after, warnings, a) = removal(false);
    let y = a.id(a.dummy("y"));
    assert_eq!(after, vec![y, y]);
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn an_attack_changed_to_swept_engages_its_npc_from_the_next_tick() {
    let mut a = yard(
        &[("x", "dummy", Vec3::new(0.0, 0.0, -1.5))],
        CombatSettings::default(),
    );
    let x = a.dummy("x");
    a.arm(x);
    a.start(x, "sweep").unwrap();
    let engaged = |a: &Arena| {
        a.s.f
            .world
            .get::<Engaged>(x)
            .is_some_and(|e| e.reasons.contains(COMBAT_REASON))
    };
    a.s.ticks(2);
    assert!(!engaged(&a), "a volume attack doesn't engage");
    let swept = edited(
        &a,
        SWEEP_VOLUME,
        &SWEEP_VOLUME.replace("hit_mode = \"volume\"", "hit_mode = \"swept\""),
    );
    a.s.reload(&swept);
    a.s.tick();
    assert!(engaged(&a), "a swept one does");
    a.s.ticks(30);
    assert!(a.window(x).is_none() && !engaged(&a), "until it ends");
}

/// The horizontal distance between the capsule surfaces of `e` and the player.
fn gap(a: &Arena, e: Entity) -> f32 {
    (a.feet(e) - a.feet(a.player)).with_y(0.0).length() - 2.0 * RADIUS
}

// req: ENG-CMB-061
#[test]
fn doubling_a_styles_preferred_distance_moves_a_waiting_npc_out_to_it() {
    // A slot limit of 1, which a bystander holds on the player, so the waiter waits for it.
    let settings = CombatSettings {
        slot_limit: 1,
        ..CombatSettings::default()
    };
    let mut a = yard(
        &[
            ("w", "waiter", Vec3::new(0.0, 0.0, -(2.0 + 2.0 * RADIUS))),
            ("h", "dummy", Vec3::new(8.0, 0.0, 8.0)),
        ],
        settings,
    );
    let (w, h) = (a.dummy("w"), a.dummy("h"));
    let wid = a.id(w);
    assert!(acquire_slot(&mut a.s.f.world, h, PLAYER));
    a.arm(w);
    face(&mut a, w, PI);
    hostility(&mut a, move |from, to| from == wid && to == PLAYER);
    navmesh(&mut a);
    fighting(&mut a, w);
    let waiting = |a: &Arena| {
        !a.s.f.world.has::<Attacking>(w) && slot_holders(&a.s.f.world, PLAYER) == vec![a.id(h)]
    };
    for tick in 0..3 * 60 {
        a.s.tick();
        assert!(waiting(&a), "tick {tick}");
    }
    let d = gap(&a, w);
    assert!((d - 2.0).abs() <= 0.5, "{d} m at the old distance");

    let doubled = edited(
        &a,
        "id = \"wary\"\npreferred_distance = 2.0",
        "id = \"wary\"\npreferred_distance = 4.0",
    );
    a.s.reload(&doubled);
    let reached = (1..=5 * 60).find(|_| {
        a.s.tick();
        assert!(waiting(&a));
        (gap(&a, w) - 4.0).abs() <= 0.5
    });
    assert!(reached.is_some(), "{} m after 5 s", gap(&a, w));
}
