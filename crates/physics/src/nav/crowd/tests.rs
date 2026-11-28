use mudwright_core::math::Vec3;

use crate::nav::tests::{
    SHORE_EAST, SHORE_WEST, TICK, block, ground, lake_and_water, water, world,
};
use crate::{
    ARRIVAL_DISTANCE, BodyDesc, BodyId, BodyKind, CharacterDesc, CharacterSettings, Layer,
    MovementIntent, MovementMode, NavAgent, NavState, Owner, PLANS_PER_TICK, PhysicsWorld, Pose,
    Shape, TILE_SIZE, TileCoord,
};

/// Ticks in a second.
pub(in crate::nav) const SECOND: usize = 60;

pub(in crate::nav) fn tile(x: i32, z: i32) -> TileCoord {
    TileCoord { x, z }
}

/// Builds `coords` from the static collision there and adds them to the navmesh, as frame
/// step 2 would once their jobs finish.
pub(in crate::nav) fn build(w: &mut PhysicsWorld, coords: &[TileCoord]) {
    for &c in coords {
        let built = w.tile_input(c, NavAgent::default()).build().unwrap();
        w.insert_tile(built).unwrap();
    }
}

/// A character with the engine's settings, standing at `at`, persistent ID `id`.
pub(in crate::nav) fn npc(w: &mut PhysicsWorld, id: u64, at: Vec3) -> BodyId {
    w.add_character(CharacterDesc {
        position: at + Vec3::Y * 0.01,
        settings: CharacterSettings::default(),
        owner: Owner::Entity(id),
        persistent_id: id,
    })
}

/// One tick of P2 and P3: the crowd's velocity becomes each navigating character's intent,
/// except while it crosses a link.
pub(in crate::nav) fn step(w: &mut PhysicsWorld) {
    w.navigate();
    for id in w.navigating() {
        let Some(velocity) = w.nav_velocity(id) else {
            continue;
        };
        w.set_intent(
            id,
            MovementIntent {
                velocity,
                ..MovementIntent::default()
            },
        );
    }
    w.move_characters();
}

pub(in crate::nav) fn at(w: &PhysicsWorld, id: BodyId) -> Vec3 {
    w.pose(id).unwrap().position
}

pub(in crate::nav) fn flat(a: Vec3, b: Vec3) -> f32 {
    (a.x - b.x).hypot(a.z - b.z)
}

/// Flat ground over tiles x 0..`tiles` along X, z 0 along Z, and their borders.
fn long_ground(w: &mut PhysicsWorld, tiles: i32) {
    let end = tiles as f32 * TILE_SIZE;
    block(
        w,
        "street",
        Vec3::new(-5.0, -1.0, -5.0),
        Vec3::new(end + 5.0, 0.0, 31.0),
    );
}

// req: ENG-PHYS-068
#[test]
fn thirty_new_targets_are_planned_over_3_ticks_in_persistent_id_order() {
    let mut w = world();
    ground(&mut w, "square");
    build(&mut w, &[tile(0, 0)]);
    let npcs: Vec<BodyId> = (0..30)
        .map(|i| {
            let p = Vec3::new(2.0 + (i % 6) as f32 * 1.5, 0.0, 2.0 + (i / 6) as f32 * 1.5);
            npc(&mut w, 100 + i as u64, p)
        })
        .collect();
    step(&mut w);
    // Targets set in an order unrelated to the persistent IDs.
    for k in 0..30 {
        let i = (k * 7) % 30;
        let p = at(&w, npcs[i]) + Vec3::new(0.0, 0.0, 12.0);
        w.set_nav_target(npcs[i], Some(p));
    }
    for t in 1..=3 {
        step(&mut w);
        for (i, &id) in npcs.iter().enumerate() {
            let planned = w.nav_state(id) != Some(NavState::Planning);
            assert_eq!(planned, i < t * PLANS_PER_TICK, "tick {t}, NPC {i}");
        }
    }
}

/// Two squares joined by a street 4 m wide and 24 m long along X, z 0–4, x 8–32, with the
/// tiles built.
pub(in crate::nav) fn street() -> PhysicsWorld {
    let mut w = world();
    block(
        &mut w,
        "street",
        Vec3::new(-5.0, -1.0, -30.0),
        Vec3::new(45.0, 0.0, 31.0),
    );
    for (z0, z1) in [(-10.0, 0.0), (4.0, 14.0)] {
        block(
            &mut w,
            "street",
            Vec3::new(8.0, 0.0, z0),
            Vec3::new(32.0, 3.0, z1),
        );
    }
    build(
        &mut w,
        &[
            tile(-1, -1),
            tile(-1, 0),
            tile(0, -1),
            tile(0, 0),
            tile(1, -1),
            tile(1, 0),
        ],
    );
    w
}

/// Where walker `j` of a group of 10 starts, in two files 1.2 m apart along the street, or
/// ends, spread over a square: on the west side, or mirrored on the east.
fn group_start(j: usize, east: bool) -> Vec3 {
    let p = Vec3::new(6.8 - (j / 2) as f32 * 1.2, 0.0, [1.2, 2.8][j % 2]);
    if east {
        Vec3::new(40.0 - p.x, 0.0, p.z)
    } else {
        p
    }
}

fn group_end(j: usize, east: bool) -> Vec3 {
    let p = Vec3::new(3.0 - (j % 2) as f32 * 2.5, 0.0, -5.0 + (j / 2) as f32 * 3.0);
    if east {
        Vec3::new(40.0 - p.x, 0.0, p.z)
    } else {
        p
    }
}

/// Two groups of 10 walk through each other in the street and past a standing player at
/// `player`, each walker starting up to `jitter` meters along each axis from its place in its
/// group, by `seed`. Asserts ENG-PHYS-029's gap and speed in every tick.
fn cross_the_street(player: Vec3, jitter: f32, mut seed: u64) {
    let mut w = street();
    let mut shift = || {
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
        };
        Vec3::new(next(), 0.0, next()) * jitter
    };
    let mut walkers = Vec::new();
    for j in 0..10 {
        let east = npc(&mut w, 10 + j as u64, group_start(j, false) + shift());
        walkers.push((east, group_end(j, true)));
        let west = npc(&mut w, 30 + j as u64, group_start(j, true) + shift());
        walkers.push((west, group_end(j, false)));
    }
    let player_id = npc(&mut w, 1, player);
    w.set_nav_fixed(player_id, true);
    for &(id, target) in &walkers {
        w.set_nav_target(id, Some(target));
    }
    let mut all: Vec<BodyId> = walkers.iter().map(|&(id, _)| id).collect();
    all.push(player_id);
    let radius = CharacterSettings::default().radius;
    let mut distance: Vec<f32> = walkers.iter().map(|&(id, t)| flat(at(&w, id), t)).collect();
    let mut slow = vec![0usize; walkers.len()];
    let mut ticks = 0;
    while walkers
        .iter()
        .any(|&(id, _)| w.nav_state(id) != Some(NavState::Arrived))
    {
        ticks += 1;
        assert!(ticks < 60 * SECOND, "player at {player}: not all arrived");
        step(&mut w);
        for (i, &a) in all.iter().enumerate() {
            for &b in &all[i + 1..] {
                let gap = flat(at(&w, a), at(&w, b)) - 2.0 * radius;
                assert!(
                    gap >= 0.05,
                    "player at {player}, tick {ticks}: a gap of {gap} m"
                );
            }
        }
        for (i, &(id, target)) in walkers.iter().enumerate() {
            let d = flat(at(&w, id), target);
            let toward = (distance[i] - d) / TICK;
            distance[i] = d;
            if d <= ARRIVAL_DISTANCE {
                slow[i] = 0;
                continue;
            }
            slow[i] = if toward < 0.1 { slow[i] + 1 } else { 0 };
            assert!(
                slow[i] <= 2 * SECOND,
                "player at {player}, tick {ticks}: NPC {i} slow for 2 s"
            );
        }
    }
    assert_eq!(at(&w, player_id).with_y(0.0), player);
}

// req: ENG-PHYS-029
#[test]
fn two_groups_walk_through_each_other_and_past_a_standing_player_without_touching() {
    cross_the_street(Vec3::new(20.0, 0.0, 2.0), 0.0, 1);
}

// Avoidance that passes the test only by chance fails some of these: the player a little off
// the middle, and the walkers a little out of their files.
// req: ENG-PHYS-029
#[test]
fn the_street_crossing_holds_with_the_player_and_the_walkers_moved_a_little() {
    for player in [
        Vec3::new(19.5, 0.0, 2.3),
        Vec3::new(21.0, 0.0, 1.8),
        Vec3::new(18.0, 0.0, 2.1),
    ] {
        cross_the_street(player, 0.0, 1);
    }
    for seed in [0x9e37_79b9, 0x2545_f491] {
        cross_the_street(Vec3::new(20.0, 0.0, 2.0), 0.15, seed);
    }
}

/// Every tick's pose, velocity, steering velocity, and navigation state of two groups crossing
/// the street and a standing player, for 30 s.
fn crossing_trace() -> Vec<String> {
    let mut w = street();
    let mut ids = Vec::new();
    for j in 0..10 {
        let east = npc(&mut w, 10 + j as u64, group_start(j, false));
        w.set_nav_target(east, Some(group_end(j, true)));
        let west = npc(&mut w, 30 + j as u64, group_start(j, true));
        w.set_nav_target(west, Some(group_end(j, false)));
        ids.extend([east, west]);
    }
    let player = npc(&mut w, 1, Vec3::new(20.0, 0.0, 2.0));
    w.set_nav_fixed(player, true);
    ids.push(player);
    let mut trace = Vec::new();
    for _ in 0..30 * SECOND {
        step(&mut w);
        for &id in &ids {
            trace.push(format!(
                "{:?} {:?} {:?} {:?}",
                w.pose(id),
                w.linear_velocity(id),
                w.nav_velocity(id),
                w.nav_state(id)
            ));
        }
    }
    trace
}

// req: ENG-PHYS-033
#[test]
fn two_runs_of_the_street_crossing_give_identical_poses_velocities_and_steering() {
    let (a, b) = (crossing_trace(), crossing_trace());
    assert_eq!(a.len(), b.len());
    for (i, (a, b)) in a.iter().zip(&b).enumerate() {
        assert_eq!(a, b, "tick {}, body {}", i / 21, i % 21);
    }
    // The crowd moved: the first walker's last tick differs from its first.
    assert_ne!(a[0], a[a.len() - 21]);
}

/// Ground under tiles x 0–2, with (0, 0) and (2, 0) built and (1, 0) held back.
fn three_tiles() -> PhysicsWorld {
    let mut w = world();
    long_ground(&mut w, 3);
    build(&mut w, &[tile(0, 0), tile(2, 0)]);
    w
}

// req: ENG-PHYS-047
#[test]
fn a_lone_npc_waits_at_the_edge_of_an_unbuilt_tile_and_walks_on_when_it_arrives() {
    let mut w = three_tiles();
    let id = npc(&mut w, 10, Vec3::new(21.0, 0.0, 12.0));
    let target = Vec3::new(70.0, 0.0, 12.0);
    w.set_nav_target(id, Some(target));
    // The tile's build is delayed by 5 s.
    for _ in 0..5 * SECOND {
        step(&mut w);
        assert!(
            at(&w, id).x <= TILE_SIZE + 0.05,
            "walked onto the unbuilt tile"
        );
    }
    assert_eq!(w.nav_state(id), Some(NavState::Waiting));
    let x = at(&w, id).x;
    assert!(x > TILE_SIZE - 1.0, "stopped at {x}, short of the edge");
    build(&mut w, &[tile(1, 0)]);
    step(&mut w);
    assert_eq!(w.nav_state(id), Some(NavState::Walking));
    assert!(at(&w, id).x > x, "didn't walk on within 1 tick");
    for _ in 0..60 * SECOND {
        if w.nav_state(id) == Some(NavState::Arrived) {
            break;
        }
        step(&mut w);
    }
    assert!(flat(at(&w, id), target) <= ARRIVAL_DISTANCE);
}

// req: ENG-PHYS-047, ENG-PHYS-068
#[test]
fn thirty_npcs_waiting_on_a_tile_walk_on_as_the_plan_limit_allows() {
    let mut w = three_tiles();
    let npcs: Vec<BodyId> = (0..30)
        .map(|i| {
            let p = Vec3::new(23.5 - (i % 3) as f32 * 1.2, 0.0, 1.0 + (i / 3) as f32 * 2.4);
            let id = npc(&mut w, 100 + i as u64, p);
            w.set_nav_target(id, Some(Vec3::new(60.0, 0.0, p.z)));
            id
        })
        .collect();
    for _ in 0..5 * SECOND {
        step(&mut w);
    }
    let far = npcs.iter().map(|&id| at(&w, id).x).fold(f32::MIN, f32::max);
    // Jostling at the edge may carry one a little over it, never onto the tile.
    assert!(
        far <= TILE_SIZE + CharacterSettings::default().radius,
        "walked to {far}"
    );
    build(&mut w, &[tile(1, 0)]);
    for t in 1..=3 {
        step(&mut w);
        for (i, &id) in npcs.iter().enumerate() {
            let planned = w.nav_state(id) != Some(NavState::Planning);
            assert_eq!(planned, i < t * PLANS_PER_TICK, "tick {t}, NPC {i}");
        }
    }
}

/// The 2D distance from `p` to the rectangle from `min` to `max` seen from above.
fn to_rect(p: Vec3, min: Vec3, max: Vec3) -> f32 {
    let dx = (min.x - p.x).max(p.x - max.x).max(0.0);
    let dz = (min.z - p.z).max(p.z - max.z).max(0.0);
    dx.hypot(dz)
}

// req: ENG-PHYS-046
#[test]
fn a_barricade_spawned_on_a_path_turns_the_npc_another_way_without_touching_it() {
    let mut w = world();
    ground(&mut w, "yard");
    build(&mut w, &[tile(0, 0)]);
    let id = npc(&mut w, 10, Vec3::new(3.0, 0.0, 12.8));
    let target = Vec3::new(23.0, 0.0, 12.8);
    w.set_nav_target(id, Some(target));
    for _ in 0..SECOND {
        step(&mut w);
    }
    let (min, max) = (Vec3::new(12.0, 0.0, 4.0), Vec3::new(13.0, 2.0, 22.0));
    block(&mut w, "yard", min, max);
    let radius = CharacterSettings::default().radius;
    let mut widest = 0.0f32;
    for t in 0..40 * SECOND {
        // The rebuilt tile arrives half a second after the barricade.
        if t == SECOND / 2 {
            build(&mut w, &[tile(0, 0)]);
        }
        step(&mut w);
        let p = at(&w, id);
        assert!(
            to_rect(p, min, max) >= radius,
            "walked into the barricade at {p}"
        );
        widest = widest.max((p.z - 12.8).abs());
        if w.nav_state(id) == Some(NavState::Arrived) {
            break;
        }
    }
    assert_eq!(w.nav_state(id), Some(NavState::Arrived));
    assert!(widest > 9.0, "never went around: {widest} m");
}

// req: ENG-PHYS-093
#[test]
fn a_ferry_is_no_way_across_a_river() {
    let mut w = world();
    ground(&mut w, "river");
    for (x0, x1) in [(-5.0, 10.0), (16.0, 31.0)] {
        block(
            &mut w,
            "river",
            Vec3::new(x0, 0.0, -5.0),
            Vec3::new(x1, 1.4, 31.0),
        );
    }
    water(
        &mut w,
        Vec3::new(10.0, -0.5, -5.0),
        Vec3::new(16.0, 1.6, 31.0),
        1.5,
    );
    let half = Vec3::new(2.8, 0.1, 2.0);
    let ferry = w
        .add_body(BodyDesc::new(
            BodyKind::Kinematic,
            Pose::at(Vec3::new(13.0, 1.3, 12.0)),
            Shape::Box { half_extents: half },
            Layer::WORLD,
            Owner::Entity(99),
        ))
        .unwrap();
    build(&mut w, &[tile(0, 0)]);
    let id = npc(&mut w, 10, Vec3::new(3.0, 1.4, 12.0));
    w.set_nav_target(id, Some(Vec3::new(25.0, 1.4, 12.0)));
    let mut east = f32::MIN;
    for _ in 0..20 * SECOND {
        step(&mut w);
        east = east.max(at(&w, id).x);
    }
    assert!(w.pose(ferry).is_some());
    assert_eq!(w.nav_state(id), Some(NavState::Waiting));
    assert!(east < 10.0, "stepped off the bank to {east}");
    assert!(
        at(&w, id).x > 8.0,
        "waits {} m from the bank",
        10.0 - at(&w, id).x
    );
}

// req: ENG-SIM-033
#[test]
fn an_npc_with_no_way_to_its_marker_waits_at_the_reachable_point_closest_to_it() {
    let mut w = world();
    ground(&mut w, "house");
    // A closed room, x 14–20, z 8–16: its doorway in the west wall is walled up.
    for (min, max) in [
        (Vec3::new(14.0, 0.0, 8.0), Vec3::new(20.0, 3.0, 8.5)),
        (Vec3::new(14.0, 0.0, 15.5), Vec3::new(20.0, 3.0, 16.0)),
        (Vec3::new(19.5, 0.0, 8.0), Vec3::new(20.0, 3.0, 16.0)),
        (Vec3::new(14.0, 0.0, 8.0), Vec3::new(14.5, 3.0, 16.0)),
    ] {
        block(&mut w, "house", min, max);
    }
    build(&mut w, &[tile(0, 0)]);
    let id = npc(&mut w, 10, Vec3::new(3.0, 0.0, 12.0));
    let marker = Vec3::new(15.5, 0.0, 12.0);
    w.set_nav_target(id, Some(marker));
    let mut east = f32::MIN;
    for _ in 0..20 * SECOND {
        step(&mut w);
        east = east.max(at(&w, id).x);
    }
    assert_eq!(w.nav_state(id), Some(NavState::Waiting));
    assert!(east < 14.0, "passed the wall: {east}");
    let p = at(&w, id);
    assert!(flat(p, Vec3::new(14.0, 0.0, 12.0)) <= 2.0, "waits at {p}");
}

/// Runs `step` until the character arrives at its target, at most `seconds`; whether it did.
fn walk_to_target(w: &mut PhysicsWorld, id: BodyId, seconds: usize) -> bool {
    for _ in 0..seconds * SECOND {
        if w.nav_state(id) == Some(NavState::Arrived) {
            return true;
        }
        step(w);
    }
    false
}

fn swims(w: &PhysicsWorld, id: BodyId) -> bool {
    w.character(id).unwrap().mode == MovementMode::Swimming
}

// req: ENG-PHYS-028
#[test]
fn an_npc_with_a_target_across_a_lake_walks_over_the_bridge() {
    let (mut w, _) = lake_and_water(1.5);
    build(&mut w, &[tile(0, 0)]);
    let id = npc(&mut w, 10, SHORE_WEST);
    w.set_nav_target(id, Some(SHORE_EAST));
    let mut ticks = 0;
    while w.nav_state(id) != Some(NavState::Arrived) {
        step(&mut w);
        ticks += 1;
        assert!(ticks < 120 * SECOND, "never arrived");
        let p = at(&w, id);
        assert!(!swims(&w, id), "tick {ticks}: swims at {p}");
        // Over the lake's footprint, x 10–16, only on the bridge, z 18–20.
        if p.x > 10.0 && p.x < 16.0 {
            assert!(p.z > 18.0 && p.z < 20.0, "tick {ticks}: in the lake at {p}");
        }
    }
    assert!(flat(at(&w, id), SHORE_EAST) <= ARRIVAL_DISTANCE);
}

// req: ENG-PHYS-028
#[test]
fn an_npc_placed_in_deep_water_swims_to_the_nearest_navmesh_point() {
    let (mut w, _) = lake_and_water(1.5);
    build(&mut w, &[tile(0, 0)]);
    // 1.5 m from the western shore, 4.5 m from the eastern one.
    let start = Vec3::new(11.5, 0.0, 5.0);
    let shore = w
        .nearest_navmesh_point(start + Vec3::Y * 0.5, Vec3::new(10.0, 4.0, 10.0))
        .unwrap();
    let id = npc(&mut w, 10, start);
    w.set_nav_target(id, Some(SHORE_EAST));
    assert!(swims(&w, id));
    let mut ticks = 0;
    while swims(&w, id) {
        step(&mut w);
        ticks += 1;
        assert!(ticks < 10 * SECOND, "still swimming");
        let p = at(&w, id);
        assert_eq!(w.nav_state(id), Some(NavState::Walking), "tick {ticks}");
        // Straight toward the nearest navmesh point, never toward the target.
        assert!(p.x <= start.x + 1.0e-3, "tick {ticks}: swam east to {p}");
        assert!(
            (p.z - start.z).abs() <= 0.25,
            "tick {ticks}: left the line at {p}"
        );
    }
    let out = at(&w, id);
    assert!(
        flat(out, shore) <= 0.5,
        "left the water at {out}, not at the nearest navmesh point {shore}"
    );
    // From there it walks to its target over the bridge.
    assert!(walk_to_target(&mut w, id, 120));
    assert!(flat(at(&w, id), SHORE_EAST) <= ARRIVAL_DISTANCE);
}
