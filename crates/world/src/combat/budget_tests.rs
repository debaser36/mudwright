//! Combat's share of the AI and NPCs budget (ENG-CMB, Budget), in a scene that stands in for
//! the benchmark scene until it exists: 50 fully simulated NPCs perceiving, 10 of them
//! fighting the player, and 20 projectiles in flight.

use std::f32::consts::PI;
use std::time::Duration;

use mudwright_core::BudgetRow;
use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::Entity;

use super::attack::tests::{Arena, PLAYER, arena_cast};
use super::behavior::tests::{face, hostility, navmesh};
use super::{Combat, CombatSettings, CombatState, CombatTimes, Projectile, combat_state};
use crate::npc::FullySimulated;
use crate::testkit::within_budget;

/// The ticks measured, after the fight has begun.
const TICKS: u32 = 600;
/// The brutes fighting the player, in a ring 3.6 m around it.
const BRUTES: usize = 10;
/// The bystanders, in a grid of 8 by 5, 4 m apart, in front of the player and facing it.
const BYSTANDERS: usize = 40;
/// The bystanders that shoot flares into the sky, one every half second each, staggered.
const ARCHERS: usize = 5;
/// Ticks between an archer's flares.
const VOLLEY: u64 = 30;

/// The scene, with the brutes and the archers among the bystanders.
fn scene() -> (Arena, Vec<Entity>, Vec<Entity>) {
    let brutes: Vec<String> = (0..BRUTES).map(|i| format!("b{i}")).collect();
    let others: Vec<String> = (0..BYSTANDERS).map(|i| format!("o{i}")).collect();
    let yaw = |i: usize| i as f32 / BRUTES as f32 * 2.0 * PI;
    let mut cast: Vec<(&str, &str, Vec3)> = brutes
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let at = Quat::from_rotation_y(yaw(i)) * Vec3::new(0.0, 0.0, -3.6);
            (name.as_str(), "brute", at)
        })
        .collect();
    cast.extend(others.iter().enumerate().map(|(i, name)| {
        let at = Vec3::new((i % 8) as f32 * 4.0 - 14.0, 0.0, (i / 8) as f32 * 4.0 + 8.0);
        (name.as_str(), "dummy", at)
    }));
    let mut a = arena_cast(&cast, false, |_| {}, None, CombatSettings::default());
    let brutes: Vec<Entity> = brutes.iter().map(|n| a.dummy(n)).collect();
    for (i, &b) in brutes.iter().enumerate() {
        a.arm(b);
        face(&mut a, b, yaw(i) + PI);
    }
    let archers: Vec<Entity> = others[..ARCHERS].iter().map(|n| a.dummy(n)).collect();
    for &e in &archers {
        a.arm(e);
        a.bowman(e);
    }
    let fighters: Vec<u64> = brutes.iter().map(|&b| a.id(b)).collect();
    hostility(&mut a, move |from, to| {
        to == PLAYER && fighters.contains(&from)
    });
    a.s.tick();
    navmesh(&mut a);
    (a, brutes, archers)
}

/// One tick of the scene: archer `k` shoots a flare up and away in the ticks where
/// `tick` is `k` times 6 past a multiple of [`VOLLEY`].
fn step(a: &mut Arena, archers: &[Entity], tick: u64) {
    for (k, &e) in (0u64..).zip(archers) {
        if tick % VOLLEY == k * 6 {
            let at = a.feet(e);
            a.aim(e, "flare_shot", at + Vec3::new(0.0, 100.0, -100.0));
        }
    }
    a.s.tick();
}

// req: ENG-CMB-036
#[test]
fn combat_stays_within_its_share_of_the_ai_and_npcs_budget() {
    let (mut a, brutes, archers) = scene();
    for t in 0..120 {
        step(&mut a, &archers, t);
    }
    let _ = a.s.f.world.resource_mut::<Combat>().take_times();
    let _ = a.s.take_row_times();
    let mut most_flying = 0;
    for t in 120..120 + u64::from(TICKS) {
        step(&mut a, &archers, t);
        let flying = a.s.f.world.query::<&Projectile>().count();
        most_flying = most_flying.max(flying);
    }
    let times = a.s.f.world.resource_mut::<Combat>().take_times();
    let ai =
        a.s.take_row_times()
            .into_iter()
            .find(|(row, _)| *row == BudgetRow::Ai)
            .map(|(_, d)| d)
            .unwrap();
    // The scene did its work: 50 NPCs fully simulated and perceiving, the 10 brutes
    // fighting the player and hitting it, and 20 flares in flight.
    let w = &a.s.f.world;
    assert_eq!(w.query::<&FullySimulated>().count(), BRUTES + BYSTANDERS);
    for &b in &brutes {
        assert_eq!(combat_state(w, b), CombatState::Fighting);
    }
    assert!(a.targets().contains(&PLAYER), "no brute hit the player");
    assert_eq!(most_flying, 20);
    // Perception and the three combat AI systems ran for each of the 50 in every tick.
    assert_eq!(times.npc_runs, 4 * 50 * u64::from(TICKS));
    for (name, d) in times.parts() {
        assert!(!d.is_zero(), "{name} took no time");
    }
    assert!(times.total() <= ai, "{times:?} over {ai:?}");
    let shares = times.parts().into_iter().zip(CombatTimes::BUDGET.parts());
    for ((name, d), (_, share)) in shares {
        eprintln!("{name}: {:?} per tick (share {share:?})", d / TICKS);
    }
    within_budget(
        "combat per tick",
        times.total() / TICKS,
        Duration::from_micros(900),
    );
    within_budget(
        "AI and NPCs per tick",
        ai / TICKS,
        Duration::from_micros(1500),
    );
}
