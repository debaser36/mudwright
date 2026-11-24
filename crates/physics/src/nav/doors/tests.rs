use mudwright_core::math::{Quat, Vec3};

use crate::nav::crowd::tests::{npc, step};
use crate::nav::tests::{T00, block, build, crosses, ground, world};
use crate::{Doorway, NavState, PhysicsWorld, Pose};

const DOOR: u64 = 7;
const SOUTH: Vec3 = Vec3::new(10.8, 0.0, 6.0);
const NORTH: Vec3 = Vec3::new(10.8, 0.0, 18.0);

/// Ground under tile (0, 0), and a wall across it along X at z 12–12.2, 3 m high, with a 1.6 m
/// door gap at x 10–11.6 and, if `gap`, an open 2 m gap at x 24–26.
fn walled(gap: bool) -> PhysicsWorld {
    let mut w = world();
    ground(&mut w, "house");
    let pieces: &[(f32, f32)] = if gap {
        &[(-5.0, 10.0), (11.6, 24.0), (26.0, 31.0)]
    } else {
        &[(-5.0, 10.0), (11.6, 31.0)]
    };
    for &(x0, x1) in pieces {
        block(
            &mut w,
            "house",
            Vec3::new(x0, 0.0, 12.0),
            Vec3::new(x1, 3.0, 12.2),
        );
    }
    w
}

/// The door gap's doorway: its 1.6 × 2 × 0.2 m opening, 0.5 m wider on each horizontal side.
fn doorway() -> Doorway {
    Doorway {
        pose: Pose::at(Vec3::new(10.8, 1.0, 12.1)),
        half_extents: Vec3::new(1.3, 1.0, 0.6),
    }
}

fn through_door(w: &mut PhysicsWorld) -> bool {
    let path = w.find_path(SOUTH, NORTH).unwrap();
    assert!(path.complete, "{path:?}");
    let door = crosses(&path, [10.0, 12.0], [11.6, 12.2]);
    let gap = crosses(&path, [24.0, 12.0], [26.0, 12.2]);
    assert!(door != gap, "{path:?}");
    door
}

// req: ENG-PHYS-026
#[test]
fn locking_and_unlocking_a_door_100_times_changes_paths_and_no_tile_input() {
    let mut w = walled(true);
    w.set_nav_door(DOOR, Some(doorway()));
    build(&mut w, T00);
    w.take_nav_changes();
    assert!(through_door(&mut w));
    for _ in 0..100 {
        w.set_door_passable(DOOR, false);
        assert!(
            !through_door(&mut w),
            "locked: the path takes the other gap"
        );
        w.set_door_passable(DOOR, true);
        assert!(through_door(&mut w));
    }
    assert!(w.take_nav_changes().is_empty(), "no tile is built again");
}

#[test]
fn a_doorway_that_appears_changes_its_tiles_and_a_rebuild_finds_its_polygons() {
    let mut w = walled(true);
    build(&mut w, T00);
    w.take_nav_changes();
    w.set_nav_door(DOOR, Some(doorway()));
    assert_eq!(w.take_nav_changes().len(), 1);
    // Blocking takes effect once the rebuilt tile marks the doorway.
    w.set_door_passable(DOOR, false);
    assert!(through_door(&mut w));
    build(&mut w, T00);
    assert!(!through_door(&mut w));
    // Turned a quarter, the doorway's outline moves, and so do its polygons.
    let mut turned = doorway();
    turned.pose.rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
    w.set_nav_door(DOOR, Some(turned));
    assert!(!w.take_nav_changes().is_empty());
    // Gone, its polygons are passable before the rebuild.
    w.set_nav_door(DOOR, None);
    assert!(through_door(&mut w));
}

#[test]
fn an_npc_s_next_door_is_on_its_path_until_it_passes_and_a_lock_plans_it_again() {
    let mut w = walled(true);
    w.set_nav_door(DOOR, Some(doorway()));
    build(&mut w, T00);
    let id = npc(&mut w, 10, SOUTH);
    w.set_nav_target(id, Some(NORTH));
    step(&mut w);
    assert_eq!(w.nav_next_door(id), Some(DOOR));
    // Locked, the path is planned again around the wall's other gap.
    w.set_door_passable(DOOR, false);
    let plans = w.nav_plans(id);
    step(&mut w);
    assert_eq!(w.nav_plans(id), plans + 1);
    assert_eq!(w.nav_next_door(id), None);
    // Unlocked, it isn't: the path reaches its target already.
    w.set_door_passable(DOOR, true);
    step(&mut w);
    assert_eq!(w.nav_plans(id), plans + 1);
}

#[test]
fn a_path_with_no_way_but_a_locked_door_is_planned_again_once_it_unlocks() {
    let mut w = walled(false);
    w.set_nav_door(DOOR, Some(doorway()));
    w.set_door_passable(DOOR, false);
    build(&mut w, T00);
    let id = npc(&mut w, 10, SOUTH);
    w.set_nav_target(id, Some(NORTH));
    step(&mut w);
    assert_eq!(w.nav_next_door(id), None);
    for _ in 0..600 {
        step(&mut w);
    }
    assert_eq!(w.nav_state(id), Some(NavState::Waiting));
    let plans = w.nav_plans(id);
    w.set_door_passable(DOOR, true);
    step(&mut w);
    assert_eq!(w.nav_plans(id), plans + 1);
    assert_eq!(w.nav_next_door(id), Some(DOOR));
    assert_eq!(w.nav_state(id), Some(NavState::Walking));
}
