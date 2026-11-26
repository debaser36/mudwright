use mudwright_core::math::Vec3;

use crate::nav::crowd::tests::{SECOND, at, build, flat, npc};
use crate::nav::tests::{TICK, block, ground, world};
use crate::{
    ARRIVAL_DISTANCE, BodyId, LINK_REACH, MovementIntent, MovementMode, NavLink, NavState,
    PhysicsWorld, TileCoord,
};

const KEY: u64 = 42;
const T00: TileCoord = TileCoord { x: 0, z: 0 };

/// A jump link down the ledge, one-way.
const DOWN: NavLink = NavLink {
    start: Vec3::new(11.8, 3.0, 10.0),
    end: Vec3::new(13.5, 0.0, 10.0),
    bidirectional: false,
};
const TOP: Vec3 = Vec3::new(6.0, 3.0, 10.0);
const BOTTOM: Vec3 = Vec3::new(20.0, 0.0, 10.0);

/// Ground at height 0 under tile (0, 0), with a ledge 3 m high over x below 12.
fn ledge() -> PhysicsWorld {
    let mut w = world();
    ground(&mut w, "cliffs");
    block(
        &mut w,
        "cliffs",
        Vec3::new(-5.0, 0.0, -5.0),
        Vec3::new(12.0, 3.0, 31.0),
    );
    w
}

fn complete(w: &mut PhysicsWorld, from: Vec3, to: Vec3) -> bool {
    w.find_path(from, to).is_some_and(|p| p.complete)
}

/// Whether the tile inputs changed under a point since the last call.
fn changed_at(w: &mut PhysicsWorld, p: Vec3) -> bool {
    w.take_nav_changes()
        .iter()
        .any(|r| r[0] <= p.x && p.x <= r[2] && r[1] <= p.z && p.z <= r[3])
}

#[test]
fn a_link_joins_the_build_of_the_tile_it_starts_in_and_changes_its_inputs() {
    let mut w = ledge();
    build(&mut w, &[T00]);
    assert!(
        !complete(&mut w, TOP, BOTTOM),
        "no way down without the link"
    );
    w.take_nav_changes();
    w.set_nav_link(KEY, Some(DOWN));
    assert!(changed_at(&mut w, DOWN.start));
    build(&mut w, &[T00]);
    assert!(complete(&mut w, TOP, BOTTOM));
    assert!(!complete(&mut w, BOTTOM, TOP), "one-way");
    // Setting it again changes nothing; made two-way, it is built again.
    w.set_nav_link(KEY, Some(DOWN));
    assert!(w.take_nav_changes().is_empty());
    let both = NavLink {
        bidirectional: true,
        ..DOWN
    };
    w.set_nav_link(KEY, Some(both));
    assert!(changed_at(&mut w, DOWN.start));
    build(&mut w, &[T00]);
    assert!(complete(&mut w, BOTTOM, TOP));
    // Moved to where its start is far from the navmesh, it joins nothing.
    let far = NavLink {
        start: DOWN.start - Vec3::X * (LINK_REACH + 1.5),
        ..both
    };
    w.set_nav_link(KEY, Some(far));
    assert!(changed_at(&mut w, DOWN.start) || changed_at(&mut w, far.start));
    w.set_nav_link(KEY, None);
    build(&mut w, &[T00]);
    assert!(!complete(&mut w, TOP, BOTTOM));
}

/// One tick of P2 and P3, with the test's link movement: a character crossing a link walks
/// straight to its end, at most at walking speed, and its crossing ends once it stands there.
fn step(w: &mut PhysicsWorld, n: BodyId) {
    w.navigate();
    let intent = match w.nav_link_crossing(n) {
        Some(c) => {
            let way = c.to - at(w, n);
            let way = Vec3::new(way.x, 0.0, way.z);
            let speed = (way.length() / TICK).min(1.4);
            MovementIntent {
                velocity: way.normalize_or_zero() * speed,
                ..MovementIntent::default()
            }
        }
        None => MovementIntent {
            velocity: w.nav_velocity(n).unwrap_or_default(),
            ..MovementIntent::default()
        },
    };
    w.set_intent(n, intent);
    w.move_characters();
    if let Some(c) = w.nav_link_crossing(n)
        && flat(at(w, n), c.to) <= ARRIVAL_DISTANCE
        && w.character(n).unwrap().mode == MovementMode::Grounded
    {
        w.finish_link(n);
    }
}

// req: ENG-PHYS-027
#[test]
fn the_crowd_hands_an_npc_at_a_link_s_start_to_its_movement_and_steers_it_again_after() {
    let mut w = ledge();
    w.set_nav_link(KEY, Some(DOWN));
    build(&mut w, &[T00]);
    let n = npc(&mut w, 1, TOP);
    w.set_nav_target(n, Some(BOTTOM));
    let mut handed = None;
    let mut crossing_ticks = 0;
    for _ in 0..30 * SECOND {
        let before = at(&w, n);
        step(&mut w, n);
        if let Some(c) = w.nav_link_crossing(n) {
            crossing_ticks += 1;
            assert_eq!(w.nav_state(n), Some(NavState::CrossingLink));
            assert_eq!(
                w.nav_velocity(n),
                None,
                "the link's movement sets its intent"
            );
            if handed.is_none() {
                assert!(before.y > 2.9, "on the ledge until handed over: {before}");
                handed = Some((c, before));
            }
        }
        if w.nav_state(n) == Some(NavState::Arrived) {
            break;
        }
    }
    let (c, there) = handed.expect("handed to the link");
    assert_eq!(c.link, KEY);
    assert!(flat(c.from, DOWN.start) <= LINK_REACH, "{c:?}");
    assert!(flat(c.to, DOWN.end) < 0.1 && c.to.y < 0.1, "{c:?}");
    assert!(flat(there, c.from) <= 0.4 + 0.05, "at the start: {there}");
    assert!(crossing_ticks > SECOND, "{crossing_ticks}");
    assert_eq!(w.nav_link_crossing(n), None);
    assert_eq!(w.nav_state(n), Some(NavState::Arrived));
    assert!(flat(at(&w, n), BOTTOM) <= ARRIVAL_DISTANCE);
}
