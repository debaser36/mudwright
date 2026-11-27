//! The physics budget per tick (ENG-PHYS, Budget), in a crowded scene that stands in for the
//! benchmark scene until it exists: 50 fully simulated NPCs walking between targets around
//! each other, the player walking by the player-movement system, loose objects, and triggers.

use std::time::Duration;

use mudwright_core::BudgetRow;

use super::*;
use crate::testkit::within_budget;
use crate::trigger::Trigger;

/// The ticks measured, after the scene has settled for a second.
const TICKS: u32 = 600;

/// The scene's NPCs, in a grid of 10 by 5, 4 m apart.
const NPCS: u64 = 50;

/// Where NPC `i` walks in round `round`: across the grid to the mirrored spot, shifted a
/// little each round, so every NPC plans a new path every 2 s and the crowd meets itself in
/// the middle.
fn target(i: u64, round: u32) -> Vec3 {
    let (x, z) = ((i % 10) as f32 * 4.0 - 18.0, (i / 10) as f32 * 4.0 - 8.0);
    let side = if round.is_multiple_of(2) { -1.0 } else { 1.0 };
    Vec3::new(side * x + round as f32 * 0.5, 0.0, side * z)
}

/// A floor of 120 m by 120 m; 30 boxes dropped on it, which the solver moves; the navmesh
/// over its middle; the player and the NPCs; and 10 triggers across the NPCs' paths.
fn scene() -> (World, Schedule, ActionRegistry, PlayerActions, Vec<Entity>) {
    let (r, a) = actions();
    let (mut world, schedule) = sim(
        |w| {
            block(w, Vec3::new(-60.0, -0.2, -60.0), Vec3::new(60.0, 0.0, 60.0));
            for i in 0..30u64 {
                let at = Vec3::new(30.0 + (i % 5) as f32, 0.5 + (i / 5) as f32, 30.0);
                let shape = Shape::Box {
                    half_extents: Vec3::splat(0.3),
                };
                let body = BodyDesc::new(
                    BodyKind::Dynamic,
                    Pose::at(at),
                    shape,
                    Layer::LOOSE_OBJECT,
                    Owner::Entity(u64::MAX - i),
                );
                w.add_body(body).unwrap();
            }
        },
        |_, b| register_player_movement(b, a),
    );
    build_tiles(
        &mut world,
        (-2..2).flat_map(|x| (-2..2).map(move |z| (x, z))),
    );
    let npcs: Vec<Entity> = (0..NPCS)
        .map(|i| {
            let start = target(i, 1);
            let n = npc(&mut world, 10 + i, start.with_y(SKIN), true);
            world.insert(n, NavTarget(target(i, 0)));
            n
        })
        .collect();
    player(&mut world, Vec3::new(0.0, SKIN, 20.0));
    for i in 0..10u64 {
        let t = world.spawn();
        world.insert(t, Persistent(1000 + i));
        let at = Vec3::new(i as f32 * 4.0 - 18.0, 1.5, 0.0);
        world.insert(t, Transform::from_translation(at));
        world.insert(
            t,
            Trigger {
                shape: "box".to_owned(),
                size: Vec3::new(3.0, 3.0, 3.0),
                ..Trigger::default()
            },
        );
    }
    (world, schedule, r, a, npcs)
}

/// One tick of the scene: the player walks along X, turning every 4 s, and the NPCs get new
/// targets every 2 s.
fn step(
    world: &mut World,
    schedule: &mut Schedule,
    r: &ActionRegistry,
    a: &PlayerActions,
    npcs: &[Entity],
    t: u32,
) {
    if t.is_multiple_of(120) {
        for (i, &n) in (0u64..).zip(npcs) {
            world.insert(n, NavTarget(target(i, t / 120)));
        }
    }
    let mut input = InputSnapshot::at_rest(r);
    let side = if (t / 240).is_multiple_of(2) {
        1.0
    } else {
        -1.0
    };
    input.set(a.movement, ActionValue::Axis2(Vec2::new(side, 0.0)));
    world.insert_resource(TickInput(input));
    tick(world, schedule);
}

// req: ENG-PHYS-037
#[test]
fn physics_and_movement_stay_within_their_budget_and_each_part_within_its_share() {
    let (mut world, mut schedule, r, a, npcs) = scene();
    for t in 0..60 {
        step(&mut world, &mut schedule, &r, &a, &npcs, t);
    }
    let _ = world.resource_mut::<Physics>().take_times();
    let _ = schedule.take_row_times().count();
    // How far each NPC walked during the measured ticks.
    let mut last: Vec<Vec3> = npcs.iter().map(|&n| at(&world, n)).collect();
    let mut walked = vec![0.0f32; npcs.len()];
    for t in 60..60 + TICKS {
        step(&mut world, &mut schedule, &r, &a, &npcs, t);
        for ((&n, last), walked) in npcs.iter().zip(&mut last).zip(&mut walked) {
            let now = at(&world, n);
            *walked += now.with_y(0.0).distance(last.with_y(0.0));
            *last = now;
        }
    }
    let times = world.resource_mut::<Physics>().take_times();
    let total = schedule
        .take_row_times()
        .find(|(row, _)| *row == BudgetRow::Physics)
        .map(|(_, d)| d)
        .unwrap();
    // The scene did its work: every NPC walked over half of the 14 m that 10 s at walking
    // speed allow, and every part took time.
    assert!(walked.iter().all(|&w| w > 7.0), "{walked:?}");
    for (name, d) in times.parts() {
        assert!(!d.is_zero(), "{name} took no time");
    }
    // The parts are within the physics systems' time, which also holds the player-movement
    // system.
    assert!(times.total() <= total, "{times:?} over {total:?}");
    let shares = times.parts().into_iter().zip(PhysicsTimes::BUDGET.parts());
    for ((name, d), (_, share)) in shares.clone() {
        eprintln!("{name}: {:?} per tick (share {share:?})", d / TICKS);
    }
    within_budget(
        "physics and movement per tick",
        total / TICKS,
        Duration::from_micros(1500),
    );
    // Each part's share is checked on the reference machine. The dev server's slower cores
    // take about the controllers' whole share, even in an optimized build.
    if std::env::var_os("MUDWRIGHT_PHYSICS_BENCH").is_some() {
        for ((name, d), (_, share)) in shares {
            assert!(d / TICKS <= share, "{name}: {:?} over {share:?}", d / TICKS);
        }
    }
}
