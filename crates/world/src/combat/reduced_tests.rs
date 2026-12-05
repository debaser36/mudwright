//! Reduced NPCs in hit tests, in the attack tests' yard: the grid finds them where their last
//! reduced update put them, every kind of hit test hits them, and a hit engages one for a
//! second, which moves it to full simulation unless engaged NPCs nearer the player fill the NPC
//! budget, and keeps it there long enough to fight back.

use std::f32::consts::PI;

use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::Entity;

use super::STRUCK_TIME;
use crate::combat::attack::tests::{Arena, PARK, PLAYER, Recorded, arena, arena_with, placed_as};
use crate::combat::swept::tests::{armed, flat, forward, level, swing_with};
use crate::combat::{
    COMBAT_REASON, CombatSettings, CombatState, HitTarget, HostilityCheck, combat_state,
    known_opponents, opponent,
};
use crate::npc::{Engaged, FullySimulated, SimSettings, engage};
use crate::physics::Physics;

/// A walker's routine: from marker `a` in the morning to marker `b` from noon.
const STROLLER: &str = r#"[[activity]]
id = "stand"
loop = "idle"

[[character]]
id = "stroller"
name = "Stroller"
body = "bodies/dummy"

[[character.plans]]
id = "day"
periods = [
  { at = "06:00", role = "a", activity = "stand" },
  { at = "12:00", role = "b", activity = "stand" },
]

"#;

/// The speed of the test darts, which fly straight, in m/s.
const DART: f32 = 100.0;

fn reduced(a: &Arena, e: Entity) -> bool {
    !a.s.f.world.has::<FullySimulated>(e)
}

fn has_capsule(a: &Arena, e: Entity) -> bool {
    a.s.f.world.resource::<Physics>().capsule(e).is_some()
}

fn engaged(a: &Arena, e: Entity) -> bool {
    a.s.f
        .world
        .get::<Engaged>(e)
        .is_some_and(|en| en.reasons.contains(COMBAT_REASON))
}

/// Puts every NPC on the reduced update from the next selection on, and runs to it.
fn all_reduced(a: &mut Arena) {
    a.s.f.world.resource_mut::<SimSettings>().budget = 0;
    a.s.ticks(16);
}

/// Launches a dart from the player at `from` toward `to`.
fn dart(a: &mut Arena, from: Vec3, to: Vec3) {
    a.launch("dart", from, (to - from).normalize() * DART);
}

/// Ticks until an entity is hit, at most `limit` ticks; the tick of the hit and its target.
fn next_hit(a: &mut Arena, limit: usize) -> Option<(u64, u64)> {
    a.s.f.world.resource_mut::<Recorded>().0.clear();
    for _ in 0..limit {
        a.s.tick();
        let recorded = a.s.f.world.resource::<Recorded>();
        let hit = recorded.0.iter().find_map(|(t, h)| match h.target {
            HitTarget::Entity(id) => Some((*t, id)),
            _ => None,
        });
        if hit.is_some() {
            return hit;
        }
    }
    None
}

// req: ENG-CMB-083
#[test]
fn a_dart_at_a_reduced_walkers_last_update_hits_it_and_one_1_m_beside_misses() {
    let entities = [
        "{ id = \"ma\", position = [-10, 0, -15] }".to_owned(),
        "{ id = \"mb\", position = [10, 0, -15] }".to_owned(),
        placed_as(
            "w",
            "stroller",
            Vec3::new(-10.0, 0.0, -15.0),
            ", roles = { a = \"ma\", b = \"mb\" }",
        ),
    ];
    let mut a = arena_with(
        STROLLER,
        &entities,
        false,
        |_| {},
        None,
        CombatSettings::default(),
    );
    let w = a.dummy("w");
    let id = a.id(w);
    a.s.f.world.resource_mut::<SimSettings>().radius = 5.0;
    a.s.set_time(13, 0);
    a.s.ticks(30);
    assert!(reduced(&a, w) && !has_capsule(&a, w));
    // Right after one of its reduced updates, which come every 15 ticks.
    let mut last = a.feet(w);
    for _ in 0..16 {
        a.s.tick();
        if a.feet(w) != last {
            break;
        }
    }
    assert_ne!(a.feet(w), last, "it walks");
    last = a.feet(w);
    let center = last + Vec3::Y * 0.9;
    let from = center + Vec3::new(0.0, 0.0, 6.0);
    // Beside it, along its walk, which doesn't reach the line before the dart passes.
    dart(&mut a, from, center + Vec3::X);
    assert_eq!(next_hit(&mut a, 5), None);
    for _ in 0..16 {
        a.s.tick();
        if a.feet(w) != last {
            break;
        }
    }
    last = a.feet(w);
    let center = last + Vec3::Y * 0.9;
    dart(&mut a, center + Vec3::new(0.0, 0.0, 6.0), center);
    a.s.ticks(2);
    assert_eq!(a.feet(w), last, "no update before the dart arrives");
    assert!(reduced(&a, w));
    let (_, target) = next_hit(&mut a, 3).expect("the dart hits");
    assert_eq!(target, id);
}

/// A crowd of 80 test NPCs around the player with the NPC budget of 20 full: 30 at 6 m, clear
/// of the line ahead of the player, the target `t` 15 m ahead, facing the player, and 49 at
/// 22 m; the nearest 20 are fully simulated, and the target is on the reduced update.
fn crowd() -> (Arena, Entity, Vec<Entity>) {
    let mut entities = vec![placed_as("t", "dummy", Vec3::new(0.0, 0.0, -15.0), "")];
    let ring = |n: usize, r: f32, from: f32, to: f32| -> Vec<Vec3> {
        (0..n)
            .map(|i| {
                let angle = (from + (to - from) * i as f32 / (n - 1) as f32).to_radians();
                Vec3::new(r * angle.sin(), 0.0, -r * angle.cos())
            })
            .collect()
    };
    let near = ring(30, 6.0, 25.0, 335.0);
    let far = ring(49, 22.0, 0.0, 352.0);
    for (i, p) in near.iter().chain(&far).enumerate() {
        entities.push(placed_as(&format!("c{i}"), "dummy", *p, ""));
    }
    let mut a = arena_with(
        "",
        &entities,
        false,
        |_| {},
        None,
        CombatSettings::default(),
    );
    // Lowered from the default 50 on purpose: the Accepts ask for a full budget, not a size,
    // and 20 fills with fewer NPCs to keep clear of the line to the target.
    a.s.f.world.resource_mut::<SimSettings>().budget = 20;
    a.s.ticks(16);
    let t = a.dummy("t");
    a.s.f
        .world
        .get_mut::<mudwright_ecs::Transform>(t)
        .unwrap()
        .rotation = Quat::from_rotation_y(PI);
    let crowd: Vec<Entity> = (0..near.len() + far.len())
        .map(|i| a.dummy(&format!("c{i}")))
        .collect();
    let full = crowd.iter().filter(|&&c| !reduced(&a, c)).count();
    assert_eq!(full, 20, "the budget is full");
    assert!(reduced(&a, t) && !has_capsule(&a, t));
    (a, t, crowd)
}

// req: ENG-CMB-043
#[test]
fn a_dart_at_a_visible_reduced_npc_in_a_full_crowd_hits_it_and_it_is_fully_simulated_next_tick() {
    let (mut a, t, _) = crowd();
    let id = a.id(t);
    let center = a.feet(t) + Vec3::Y * 0.9;
    dart(&mut a, Vec3::new(0.0, 0.9, -0.5), center);
    let (_, target) = next_hit(&mut a, 20).expect("the dart hits");
    assert_eq!(target, id);
    assert!(reduced(&a, t), "reduced when hit");
    a.s.tick();
    assert!(!reduced(&a, t), "fully simulated in the next tick");
    assert!(has_capsule(&a, t));
}

// req: ENG-CMB-043
#[test]
fn a_hit_reduced_npc_stays_reduced_while_engaged_npcs_nearer_the_player_fill_the_budget() {
    let (mut a, t, crowd) = crowd();
    let id = a.id(t);
    a.s.f
        .world
        .insert_resource(HostilityCheck(Box::new(move |_, from, to| {
            from == id && to == PLAYER
        })));
    let full: Vec<Entity> = crowd.into_iter().filter(|&c| !reduced(&a, c)).collect();
    for &c in &full {
        engage(&mut a.s.f.world, c, "test");
    }
    let center = a.feet(t) + Vec3::Y * 0.9;
    dart(&mut a, Vec3::new(0.0, 0.9, -0.5), center);
    assert_eq!(next_hit(&mut a, 20).map(|h| h.1), Some(id));
    assert!(engaged(&a, t));
    assert_eq!(known_opponents(&a.s.f.world, t)[0].id, PLAYER);
    for _ in 1..60 {
        a.s.tick();
        assert!(reduced(&a, t));
        assert!(engaged(&a, t));
    }
    assert!(full.iter().all(|&c| !reduced(&a, c)));
    // Its second ends on the reduced update, where its reaction time never ran.
    a.s.tick();
    assert!(reduced(&a, t) && !engaged(&a, t));
    assert_eq!(combat_state(&a.s.f.world, t), CombatState::Calm);
    assert!(known_opponents(&a.s.f.world, t).is_empty());
}

// req: ENG-CMB-064
#[test]
fn a_hostile_reduced_npc_hit_by_the_players_arrow_is_still_fully_simulated_and_fighting_2_s_later()
{
    let (mut a, t, _) = crowd();
    let id = a.id(t);
    a.s.f
        .world
        .insert_resource(HostilityCheck(Box::new(move |_, from, to| {
            from == id && to == PLAYER
        })));
    let p = a.player;
    a.bowman(p);
    a.give(PLAYER, "arrow", 1);
    a.s.tick();
    let aim = a.feet(t) + Vec3::Y * 0.9;
    a.aim(p, "shoot", aim);
    let (_, target) = next_hit(&mut a, 60).expect("the arrow hits");
    assert_eq!(target, id);
    assert_eq!(known_opponents(&a.s.f.world, t)[0].id, PLAYER);
    a.s.ticks(120);
    assert!(!reduced(&a, t));
    assert_eq!(combat_state(&a.s.f.world, t), CombatState::Fighting);
    assert_eq!(opponent(&a.s.f.world, t), Some(PLAYER));
}

/// The yard with a dummy `d` parked away from the player, on the reduced update.
fn parked() -> (Arena, Entity) {
    let mut a = arena(&[("d", Vec3::new(PARK, 0.0, 0.0))], |_| {});
    all_reduced(&mut a);
    let d = a.dummy("d");
    assert!(reduced(&a, d) && !has_capsule(&a, d));
    (a, d)
}

/// Runs the player's `attack` to its end; the persistent IDs of the entities it hit.
fn run(a: &mut Arena, attack: &str) -> Vec<u64> {
    let p = a.player;
    a.s.f.world.resource_mut::<Recorded>().0.clear();
    a.start(p, attack).unwrap();
    for _ in 0..60 {
        a.s.tick();
        if a.window(p).is_none() {
            break;
        }
    }
    a.targets()
}

// req: ENG-CMB-043
#[test]
fn volumes_area_hits_and_swept_blades_hit_reduced_npcs() {
    let (mut a, d) = parked();
    let id = a.id(d);
    a.put(d, 0.0, -1.5);
    assert_eq!(run(&mut a, "bash"), vec![id]);
    a.put(d, 2.0, 0.0);
    assert_eq!(run(&mut a, "slam"), vec![id]);
    let (mut a, d) = parked();
    armed(&mut a, "sword");
    let c = flat(a.feet(a.player)) + forward(level(6)) * 1.0;
    a.put(d, c.x, c.y);
    let hits = swing_with(&mut a, "slash", |k| Quat::from_rotation_y(level(k)));
    let targets: Vec<&HitTarget> = hits.iter().map(|(_, h)| &h.target).collect();
    assert_eq!(targets, vec![&HitTarget::Entity(id)]);
    assert!(reduced(&a, d), "the budget is 0");
}

// req: ENG-CMB-021
#[test]
fn a_hit_on_a_reduced_npc_holds_the_combat_reason_for_60_ticks() {
    let (mut a, d) = parked();
    let ticks = (STRUCK_TIME * 60.0) as usize;
    assert_eq!(ticks, 60);
    a.s.f.world.resource_mut::<SimSettings>().budget = 50;
    let center = a.feet(d) + Vec3::Y * 0.9;
    dart(&mut a, center + Vec3::new(0.0, 0.0, 5.0), center);
    next_hit(&mut a, 5).expect("the dart hits");
    // No opponent and Calm: the hit alone holds the reason, in its tick and the 59 after.
    assert!(engaged(&a, d));
    assert!(known_opponents(&a.s.f.world, d).is_empty());
    for _ in 1..ticks {
        a.s.tick();
        assert!(engaged(&a, d));
        assert_eq!(combat_state(&a.s.f.world, d), CombatState::Calm);
    }
    a.s.tick();
    assert!(!engaged(&a, d));
}
