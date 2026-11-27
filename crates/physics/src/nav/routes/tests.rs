use mudwright_core::math::{Quat, Vec3};

use crate::nav::crowd::tests::{SECOND, at, build, npc, step, tile};
use crate::nav::tests::{SHORE_EAST, SHORE_WEST, block, body, lake_and_water, water, world};
use crate::{
    BodyId, BodyKind, Doorway, Layer, NavAgent, NavLink, NavState, Owner, PhysicsWorld, Pose,
    RouteGraph, TileCoord,
};

const DOOR: u64 = 3;
const SOUTH: Vec3 = Vec3::new(5.0, 0.0, 5.0);
const NORTH: Vec3 = Vec3::new(45.0, 0.0, 50.0);
const LEDGE: Vec3 = Vec3::new(5.0, 3.0, 50.0);
const PILLAR: Vec3 = Vec3::new(22.0, 3.0, 50.0);
const JUMP: NavLink = NavLink {
    start: Vec3::new(11.8, 3.0, 50.0),
    end: Vec3::new(13.5, 0.0, 50.0),
    bidirectional: true,
};

/// Tiles (0, 0) to (1, 1): ground at height 0; a house wall along X at z 12–12.2 whose only
/// way through is a 0.9 m doorway at x 10–10.9; a river of deep water at z 26–32 with a bridge
/// 1.0 m wide at x 40–41; a static entity's wall at z 40–40.4 from x 30 east; a ledge 3 m high
/// over x below 12 and z above 44, reached only by a jump link; and a pillar 3 m high at x
/// 20–24, z 48–52, reached by nothing.
fn town() -> PhysicsWorld {
    let mut w = world();
    let rest = (-5.0, 56.2);
    block(
        &mut w,
        "town",
        Vec3::new(rest.0, -1.0, rest.0),
        Vec3::new(rest.1, 0.0, rest.1),
    );
    for (x0, x1) in [(rest.0, 10.0), (10.9, rest.1)] {
        block(
            &mut w,
            "town",
            Vec3::new(x0, 0.0, 12.0),
            Vec3::new(x1, 3.0, 12.2),
        );
    }
    water(
        &mut w,
        Vec3::new(rest.0, -0.5, 26.0),
        Vec3::new(rest.1, 1.55, 32.0),
        1.5,
    );
    block(
        &mut w,
        "town",
        Vec3::new(40.0, 0.0, 25.0),
        Vec3::new(41.0, 0.3, 33.0),
    );
    body(
        &mut w,
        BodyKind::Static,
        Layer::WORLD,
        Owner::Entity(5),
        (Vec3::new(30.0, 0.0, 40.0), Vec3::new(rest.1, 3.0, 40.4)),
        Quat::IDENTITY,
    );
    block(
        &mut w,
        "town",
        Vec3::new(rest.0, 0.0, 44.0),
        Vec3::new(12.0, 3.0, rest.1),
    );
    block(
        &mut w,
        "town",
        Vec3::new(20.0, 0.0, 48.0),
        Vec3::new(24.0, 3.0, 52.0),
    );
    w.set_nav_link(1, Some(JUMP));
    w.set_nav_door(
        DOOR,
        Some(Doorway {
            pose: Pose::at(Vec3::new(10.45, 1.0, 12.1)),
            half_extents: Vec3::new(0.95, 1.0, 0.6),
        }),
    );
    w
}

fn cook(w: &PhysicsWorld) -> RouteGraph {
    w.cook_route_graph(NavAgent::default(), Vec3::ZERO, Vec3::new(51.0, 0.0, 51.0))
        .unwrap()
}

/// Points along a route, 5 cm apart.
fn along(points: &[Vec3]) -> Vec<Vec3> {
    let mut out = vec![points[0]];
    for pair in points.windows(2) {
        let n = ((pair[1] - pair[0]).length() / 0.05).ceil().max(1.0) as usize;
        out.extend((1..=n).map(|i| pair[0].lerp(pair[1], i as f32 / n as f32)));
    }
    out
}

fn over(p: Vec3, min: [f32; 2], max: [f32; 2]) -> bool {
    p.x > min[0] && p.x < max[0] && p.z > min[1] && p.z < max[1]
}

fn near(route: &[Vec3], q: Vec3) -> bool {
    along(route)
        .iter()
        .any(|p| (p - q).length() < 0.5 && (p.y - q.y).abs() < 0.5)
}

// req: ENG-PHYS-048
#[test]
fn cooked_routes_pass_the_doorway_and_the_bridge_go_around_the_wall_and_use_a_link() {
    let w = town();
    let graph = cook(&w);
    assert_eq!(
        graph.tiles.keys().copied().collect::<Vec<_>>(),
        [(0, 0), (0, 1), (1, 0), (1, 1)].map(|(x, z)| TileCoord { x, z })
    );
    let route = graph.route(SOUTH, NORTH).unwrap();
    assert_eq!((route[0], *route.last().unwrap()), (SOUTH, NORTH));
    let points = along(&route);
    assert!(
        points.iter().any(|&p| over(p, [10.0, 12.0], [10.9, 12.2])),
        "through the doorway: {route:?}"
    );
    for &p in &points {
        // Half a meter from each shore, past cell rounding.
        if p.z > 26.5 && p.z < 31.5 {
            assert!(p.x >= 40.0 && p.x <= 41.0, "in the river at {p}: {route:?}");
        }
        assert!(!over(p, [30.0, 40.0], [56.2, 40.4]), "in the wall at {p}");
    }
    // The ledge is reached over the link, both ways, and the pillar not at all.
    let up = graph.route(SOUTH, LEDGE).unwrap();
    assert!(near(&up, JUMP.end) && near(&up, JUMP.start), "{up:?}");
    assert!(graph.route(LEDGE, SOUTH).is_some());
    assert_eq!(graph.route(SOUTH, PILLAR), None);
    assert_eq!(
        graph.route(Vec3::new(30.0, 0.0, 29.0), SOUTH),
        None,
        "deep water"
    );
    // The same points give the same route, and so does another cook.
    assert_eq!(graph.route(SOUTH, NORTH), Some(route.clone()));
    assert_eq!(cook(&w).route(SOUTH, NORTH), Some(route));
    eprintln!("{graph:?}: {} bytes", graph.bytes());
}

/// A small seeded generator of uniform numbers in [0, 1).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }

    /// A marker: on the pillar, on the ledge, or anywhere at ground height.
    fn marker(&mut self) -> Vec3 {
        let (a, b) = (self.next(), self.next());
        match (self.next() * 5.0) as u32 {
            0 => Vec3::new(20.5 + a * 3.0, 3.0, 48.5 + b * 3.0),
            1 => Vec3::new(a * 11.0, 3.0, 45.0 + b * 10.0),
            _ => Vec3::new(a * 51.2, 0.0, b * 51.2),
        }
    }
}

// req: ENG-PHYS-048
#[test]
fn run_time_paths_and_cooked_routes_connect_the_same_random_marker_pairs() {
    let mut w = town();
    let graph = cook(&w);
    for x in 0..2 {
        for z in 0..2 {
            let tile = w
                .tile_input(TileCoord { x, z }, NavAgent::default())
                .build()
                .unwrap();
            w.insert_tile(tile).unwrap();
        }
    }
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut connected = 0;
    for _ in 0..100 {
        let (a, b) = (rng.marker(), rng.marker());
        let run_time = w.find_path(a, b).is_some_and(|p| p.complete);
        let cooked = graph.route(a, b).is_some();
        assert_eq!(run_time, cooked, "from {a} to {b}");
        connected += usize::from(cooked);
    }
    assert!(
        (30..100).contains(&connected),
        "{connected} pairs connected"
    );
}

// req: ENG-PHYS-031
#[test]
fn a_cooked_route_across_a_lake_takes_the_bridge() {
    let (w, _) = lake_and_water(1.5);
    let graph = w
        .cook_route_graph(NavAgent::default(), Vec3::ZERO, Vec3::splat(20.0))
        .unwrap();
    let route = graph.route(SHORE_WEST, SHORE_EAST).unwrap();
    for p in along(&route) {
        if p.x > 10.0 && p.x < 16.0 {
            assert!(p.z > 18.0 && p.z < 20.0, "in the water at {p}: {route:?}");
        }
    }
}

// req: ENG-PHYS-031
#[test]
fn a_cooked_route_through_a_locked_door_is_the_route_through_it_unlocked() {
    let mut w = town();
    let open = cook(&w).route(SOUTH, NORTH).unwrap();
    w.set_door_passable(DOOR, false);
    assert_eq!(cook(&w).route(SOUTH, NORTH), Some(open));
    // At run time, the locked door blocks the only way north.
    for z in 0..2 {
        let tile = w
            .tile_input(TileCoord { x: 0, z }, NavAgent::default())
            .build()
            .unwrap();
        w.insert_tile(tile).unwrap();
    }
    w.set_door_passable(DOOR, false);
    let path = w.find_path(SOUTH, Vec3::new(5.0, 0.0, 20.0)).unwrap();
    assert!(!path.complete, "{path:?}");
}

#[test]
fn the_extent_holds_every_collider_doorway_and_link_end_and_an_empty_world_has_none() {
    assert_eq!(world().nav_extent(), None);
    let mut w = world();
    w.set_nav_link(1, Some(JUMP));
    assert_eq!(
        w.nav_extent(),
        Some((Vec3::new(11.8, 0.0, 50.0), Vec3::new(13.5, 0.0, 50.0)))
    );
    let (lo, hi) = town().nav_extent().unwrap();
    assert!((lo - Vec3::new(-5.0, 0.0, -5.0)).length() < 0.01, "{lo}");
    assert!((hi - Vec3::new(56.2, 0.0, 56.2)).length() < 0.01, "{hi}");
}

/// The houses of the quarter, each from its lowest to its highest corner.
const HOUSES: [([f32; 2], [f32; 2]); 6] = [
    ([8.0, 8.0], [16.0, 14.0]),
    ([24.0, 6.0], [36.0, 12.0]),
    ([20.0, 18.0], [22.0, 40.0]),
    ([30.0, 24.0], [44.0, 34.0]),
    ([6.0, 28.0], [14.0, 42.0]),
    ([38.0, 42.0], [46.0, 50.0]),
];

/// Tiles (0, 0) to (1, 1): flat ground with six houses, one a long wall, and no doors, links,
/// or water.
fn quarter() -> PhysicsWorld {
    let mut w = world();
    block(
        &mut w,
        "quarter",
        Vec3::new(-5.0, -1.0, -5.0),
        Vec3::new(56.2, 0.0, 56.2),
    );
    for (min, max) in HOUSES {
        block(
            &mut w,
            "quarter",
            Vec3::new(min[0], 0.0, min[1]),
            Vec3::new(max[0], 3.0, max[1]),
        );
    }
    w
}

/// The distance from `p` to the polyline `route`, seen from above: on flat ground, the distance
/// from a walker's feet.
fn off_route(p: Vec3, route: &[Vec3]) -> f32 {
    let flat = |v: Vec3| v.with_y(0.0);
    route
        .windows(2)
        .map(|s| {
            let (a, b, q) = (flat(s[0]), flat(s[1]), flat(p));
            let ab = b - a;
            let t = if ab.length_squared() > 0.0 {
                ((q - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (q - (a + ab * t)).length()
        })
        .fold(f32::INFINITY, f32::min)
}

// req: ENG-PHYS-032
#[test]
fn npcs_walking_between_random_marker_pairs_stay_within_3_m_of_their_routes() {
    let graph = quarter()
        .cook_route_graph(NavAgent::default(), Vec3::ZERO, Vec3::new(51.0, 0.0, 51.0))
        .unwrap();
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let mut pairs = Vec::new();
    while pairs.len() < 100 {
        let mut marker = || Vec3::new(rng.next() * 51.2, 0.0, rng.next() * 51.2);
        let (a, b) = (marker(), marker());
        // Markers stand on open ground, a meter or more from every house.
        let open = |p: Vec3| {
            HOUSES.iter().all(|(min, max)| {
                !over(
                    p,
                    [min[0] - 1.0, min[1] - 1.0],
                    [max[0] + 1.0, max[1] + 1.0],
                )
            })
        };
        if !open(a) || !open(b) {
            continue;
        }
        if let Some(route) = graph.route(a, b) {
            pairs.push((a, b, route));
        }
    }
    // The run-time search finds the cooked route's corners.
    let mut w = quarter();
    build(&mut w, &[tile(0, 0), tile(0, 1), tile(1, 0), tile(1, 1)]);
    for (a, b, route) in &pairs {
        let path = w.find_path(*a, *b).unwrap();
        let inner = &route[1..route.len() - 1];
        assert!(
            path.complete
                && path.points.len() == inner.len()
                && path
                    .points
                    .iter()
                    .zip(inner)
                    .all(|(p, q)| p.distance(*q) < 0.01),
            "from {a} to {b}: {path:?}, cooked {route:?}"
        );
    }
    // Ten at a time, so each walks among others that avoid it.
    let mut worst = 0.0f32;
    for (batch, walkers) in pairs.chunks(10).enumerate() {
        let mut w = quarter();
        build(&mut w, &[tile(0, 0), tile(0, 1), tile(1, 0), tile(1, 1)]);
        let ids: Vec<BodyId> = walkers
            .iter()
            .enumerate()
            .map(|(i, (a, b, _))| {
                let id = npc(&mut w, 100 + (batch * 10 + i) as u64, *a);
                w.set_nav_target(id, Some(*b));
                id
            })
            .collect();
        let mut ticks = 0;
        while ids
            .iter()
            .any(|&id| w.nav_state(id) != Some(NavState::Arrived))
        {
            ticks += 1;
            assert!(ticks < 120 * SECOND, "batch {batch}: not all arrived");
            step(&mut w);
            for (&id, (a, b, route)) in ids.iter().zip(walkers) {
                let p = at(&w, id);
                let off = off_route(p, route);
                assert!(
                    off <= 3.0,
                    "from {a} to {b}: {off} m off its route at {p}: {route:?}"
                );
                worst = worst.max(off);
            }
        }
    }
    eprintln!("the farthest a walker came from its route: {worst} m");
}
