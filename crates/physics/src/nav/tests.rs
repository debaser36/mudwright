use std::sync::Arc;
use std::time::Instant;

use mudwright_assets::AssetId;
use mudwright_core::math::{Quat, Vec3};

use super::hull_2d;
use crate::{
    BodyDesc, BodyId, BodyKind, HeightField, Layer, Layers, NavAgent, NavPath, Owner, PhysicsWorld,
    Pose, Shape, TILE_SIZE, TileCoord, WaterDesc,
};

pub(super) const TICK: f32 = 1.0 / 60.0;
pub(super) const T00: TileCoord = TileCoord { x: 0, z: 0 };

pub(super) fn world() -> PhysicsWorld {
    PhysicsWorld::new(Layers::new(), TICK)
}

pub(super) fn scenery(area: &str, item: u32) -> Owner {
    Owner::Scenery {
        area: Arc::from(area),
        item,
        asset: AssetId::of("block.glb"),
    }
}

/// A body of `kind` filling the box from `min` to `max`, turned by `rotation` about its center.
pub(super) fn body(
    w: &mut PhysicsWorld,
    kind: BodyKind,
    layer: Layer,
    owner: Owner,
    (min, max): (Vec3, Vec3),
    rotation: Quat,
) -> BodyId {
    let pose = Pose {
        position: (min + max) * 0.5,
        rotation,
    };
    let half_extents = (max - min) * 0.5;
    w.add_body(BodyDesc::new(
        kind,
        pose,
        Shape::Box { half_extents },
        layer,
        owner,
    ))
    .unwrap()
}

/// A static scenery box of `area`.
pub(super) fn block(w: &mut PhysicsWorld, area: &str, min: Vec3, max: Vec3) -> BodyId {
    body(
        w,
        BodyKind::Static,
        Layer::WORLD,
        scenery(area, 0),
        (min, max),
        Quat::IDENTITY,
    )
}

/// Flat ground at height 0 under tile (0, 0) and its border, scenery of `area`.
pub(super) fn ground(w: &mut PhysicsWorld, area: &str) -> BodyId {
    block(
        w,
        area,
        Vec3::new(-5.0, -1.0, -5.0),
        Vec3::new(31.0, 0.0, 31.0),
    )
}

/// A wall 3 m high along Z at x 12–13, from `z0` to `z1`.
pub(super) fn wall(w: &mut PhysicsWorld, area: &str, z0: f32, z1: f32) -> BodyId {
    block(w, area, Vec3::new(12.0, 0.0, z0), Vec3::new(13.0, 3.0, z1))
}

pub(super) fn water(w: &mut PhysicsWorld, min: Vec3, max: Vec3, surface: f32) -> BodyId {
    w.add_water(WaterDesc {
        pose: Pose::at((min + max) * 0.5),
        parts: vec![(
            Pose::IDENTITY,
            Shape::Box {
                half_extents: (max - min) * 0.5,
            },
        )],
        scale: 1.0,
        surface,
        owner: Owner::Entity(99),
    })
    .unwrap()
}

/// Gathers, builds, and adds tile `coord` for the default agent.
pub(super) fn build(w: &mut PhysicsWorld, coord: TileCoord) {
    let tile = w.tile_input(coord, NavAgent::default()).build().unwrap();
    w.insert_tile(tile).unwrap();
}

/// Points along the path, 5 cm apart.
pub(super) fn samples(path: &NavPath) -> Vec<Vec3> {
    let mut out = vec![path.points[0]];
    for pair in path.points.windows(2) {
        let n = ((pair[1] - pair[0]).length() / 0.05).ceil().max(1.0) as usize;
        out.extend((1..=n).map(|i| pair[0].lerp(pair[1], i as f32 / n as f32)));
    }
    out
}

/// Whether any point of the path lies over the XZ rectangle from `min` to `max`.
pub(super) fn crosses(path: &NavPath, min: [f32; 2], max: [f32; 2]) -> bool {
    samples(path)
        .iter()
        .any(|p| p.x > min[0] && p.x < max[0] && p.z > min[1] && p.z < max[1])
}

pub(super) fn ends_at(path: &NavPath, to: Vec3) -> bool {
    path.points
        .last()
        .is_some_and(|p| (p.x - to.x).abs() < 0.3 && (p.z - to.z).abs() < 0.3)
}

pub(super) const WEST: Vec3 = Vec3::new(4.0, 0.0, 10.0);
pub(super) const EAST: Vec3 = Vec3::new(21.0, 0.0, 10.0);

// req: ENG-PHYS-022
#[test]
fn a_house_of_an_overlapping_area_blocks_paths_through_its_walls() {
    let mut w = world();
    ground(&mut w, "village");
    // The mod area's house, closed on all sides, on the straight line from west to east.
    let (x0, z0, x1, z1) = (10.0, 5.0, 16.0, 15.0);
    for (min, max) in [
        (Vec3::new(x0, 0.0, z0), Vec3::new(x1, 3.0, z0 + 0.3)),
        (Vec3::new(x0, 0.0, z1 - 0.3), Vec3::new(x1, 3.0, z1)),
        (Vec3::new(x0, 0.0, z0), Vec3::new(x0 + 0.3, 3.0, z1)),
        (Vec3::new(x1 - 0.3, 0.0, z0), Vec3::new(x1, 3.0, z1)),
        (Vec3::new(x0, 3.0, z0), Vec3::new(x1, 3.3, z1)),
    ] {
        block(&mut w, "mod_house", min, max);
    }
    build(&mut w, T00);
    let path = w.find_path(WEST, EAST).unwrap();
    assert!(path.complete && ends_at(&path, EAST));
    assert!(!crosses(&path, [x0, z0], [x1, z1]), "{path:?}");
}

// req: ENG-PHYS-022
#[test]
fn after_a_variant_swap_paths_follow_the_new_walls_and_no_others() {
    let mut w = world();
    ground(&mut w, "village");
    // The village's wall leaves a gap at the north end, z 20–25.6.
    let village = wall(&mut w, "village", -2.0, 20.0);
    build(&mut w, T00);
    let path = w.find_path(WEST, EAST).unwrap();
    assert!(path.complete);
    assert!(!crosses(&path, [12.0, -2.0], [13.0, 20.0]));
    assert!(crosses(&path, [12.0, 20.0], [13.0, 26.0]), "{path:?}");

    // The burned variant's wall leaves a gap at the south end instead, z 0–6.
    w.remove_body(village);
    wall(&mut w, "village_burned", 6.0, 28.0);
    build(&mut w, T00);
    let path = w.find_path(WEST, EAST).unwrap();
    assert!(path.complete);
    assert!(!crosses(&path, [12.0, 6.0], [13.0, 28.0]));
    assert!(crosses(&path, [12.0, 0.0], [13.0, 6.0]), "{path:?}");
}

// req: ENG-PHYS-022
#[test]
fn only_static_solid_colliders_shape_the_navmesh() {
    let mut w = world();
    ground(&mut w, "village");
    let span = (Vec3::new(12.0, 0.0, -2.0), Vec3::new(13.0, 3.0, 28.0));
    // A door or platform, a loose object, and a trigger, each across the whole tile.
    body(
        &mut w,
        BodyKind::Kinematic,
        Layer::WORLD,
        Owner::Entity(1),
        span,
        Quat::IDENTITY,
    );
    let loose = (Vec3::new(14.0, 0.0, -2.0), Vec3::new(15.0, 3.0, 28.0));
    body(
        &mut w,
        BodyKind::Dynamic,
        Layer::LOOSE_OBJECT,
        Owner::Entity(2),
        loose,
        Quat::IDENTITY,
    );
    let trigger = (Vec3::new(8.0, 0.0, -2.0), Vec3::new(9.0, 3.0, 28.0));
    body(
        &mut w,
        BodyKind::Static,
        Layer::TRIGGER,
        Owner::Entity(3),
        trigger,
        Quat::IDENTITY,
    );
    build(&mut w, T00);
    let path = w.find_path(WEST, EAST).unwrap();
    assert!(path.complete && ends_at(&path, EAST));
    assert_eq!(path.points.len(), 2, "a straight path: {path:?}");

    // A static entity across the tile, such as a barricade, cuts it in two.
    body(
        &mut w,
        BodyKind::Static,
        Layer::WORLD,
        Owner::Entity(4),
        span,
        Quat::IDENTITY,
    );
    build(&mut w, T00);
    assert!(!w.find_path(WEST, EAST).unwrap().complete);
}

#[test]
fn terrain_is_walkable() {
    let mut w = world();
    // Terrain from -4 to 36 m at 0.5 m spacing, rising 1 m every 10 m along X.
    let (columns, rows, spacing) = (81, 81, 0.5);
    let heights = (0..rows)
        .flat_map(|_| (0..columns).map(move |x| x as f32 * spacing * 0.1))
        .collect();
    let field = HeightField {
        columns,
        rows,
        spacing,
        heights,
    };
    w.add_body(BodyDesc::new(
        BodyKind::Static,
        Pose::at(Vec3::new(-4.0, 0.0, -4.0)),
        Shape::HeightField(field),
        Layer::WORLD,
        Owner::Terrain,
    ))
    .unwrap();
    build(&mut w, T00);
    let up = Vec3::new(0.5, 4.0, 0.5);
    let p = w
        .nearest_navmesh_point(Vec3::new(20.0, 2.4, 10.0), up)
        .unwrap();
    assert!((p.y - 2.4).abs() < 0.15, "{p}");
    let path = w
        .find_path(Vec3::new(2.0, 0.6, 2.0), Vec3::new(22.0, 2.6, 22.0))
        .unwrap();
    assert!(path.complete);
}

/// Ground with a lake 6 m wide across tile (0, 0), x 10–16, and a bridge over it at
/// z 18–20, 1.6 m high, with ramps on both sides. The lake is `depth` deep.
fn lake(depth: f32) -> PhysicsWorld {
    lake_and_water(depth).0
}

/// [`lake`], and its water body.
pub(super) fn lake_and_water(depth: f32) -> (PhysicsWorld, BodyId) {
    let mut w = world();
    ground(&mut w, "valley");
    let lake = water(
        &mut w,
        Vec3::new(10.0, -0.5, -5.0),
        Vec3::new(16.0, 1.55, 31.0),
        depth,
    );
    block(
        &mut w,
        "valley",
        Vec3::new(8.0, 1.4, 18.0),
        Vec3::new(18.0, 1.6, 20.0),
    );
    let angle = (1.6f32 / 4.0).atan();
    let length = (4.0f32 * 4.0 + 1.6 * 1.6).sqrt();
    for (x, turn) in [(6.0, angle), (20.0, -angle)] {
        let rotation = Quat::from_rotation_z(turn);
        let up = rotation * Vec3::Y;
        let center = Vec3::new(x, 0.8, 19.0) - up * 0.1;
        let half = Vec3::new(length * 0.5, 0.1, 1.0);
        body(
            &mut w,
            BodyKind::Static,
            Layer::WORLD,
            scenery("valley", 1),
            (center - half, center + half),
            rotation,
        );
    }
    (w, lake)
}

pub(super) const SHORE_WEST: Vec3 = Vec3::new(3.0, 0.0, 5.0);
pub(super) const SHORE_EAST: Vec3 = Vec3::new(23.0, 0.0, 5.0);

// req: ENG-PHYS-028
#[test]
fn a_path_across_a_lake_takes_the_bridge_not_the_water() {
    let mut w = lake(1.5);
    build(&mut w, T00);
    let path = w.find_path(SHORE_WEST, SHORE_EAST).unwrap();
    assert!(path.complete && ends_at(&path, SHORE_EAST), "{path:?}");
    for p in samples(&path) {
        if p.x > 10.0 && p.x < 16.0 {
            assert!(p.z > 18.0 && p.z < 20.0, "in the water at {p}");
        }
    }
}

// req: ENG-PHYS-028
#[test]
fn water_shallower_than_the_swim_depth_stays_walkable() {
    // 1.2 m is below the swim depth of the default 1.8 m capsule, 1.26 m.
    let mut w = lake(1.2);
    build(&mut w, T00);
    let path = w.find_path(SHORE_WEST, SHORE_EAST).unwrap();
    assert!(path.complete);
    assert_eq!(path.points.len(), 2, "straight through the water: {path:?}");
}

// req: ENG-PHYS-028
#[test]
fn a_point_in_deep_water_has_its_nearest_navmesh_point_on_the_shore() {
    let mut w = lake(1.5);
    build(&mut w, T00);
    let reach = Vec3::new(10.0, 4.0, 10.0);
    let p = w
        .nearest_navmesh_point(Vec3::new(11.5, 0.5, 5.0), reach)
        .unwrap();
    assert!(p.x <= 10.0 && p.x > 9.0 && p.y.abs() < 0.1, "{p}");
}

/// The terrain and scenery of a dense village: 3 × 3 tiles of rolling terrain at 0.5 m
/// spacing, with 1,200 boxes and hulls of houses, walls, crates, and rocks.
fn village() -> PhysicsWorld {
    let mut w = world();
    let (columns, rows, spacing) = (165, 165, 0.5);
    let heights = (0..rows)
        .flat_map(|z| {
            (0..columns).map(move |x| {
                let (x, z) = (x as f32 * spacing, z as f32 * spacing);
                (x * 0.21).sin() * 1.5 + (z * 0.17).cos() * 1.2 + (x * 0.05 + z * 0.07).sin() * 3.0
            })
        })
        .collect();
    let field = HeightField {
        columns,
        rows,
        spacing,
        heights,
    };
    w.add_body(BodyDesc::new(
        BodyKind::Static,
        Pose::at(Vec3::new(-2.0, 0.0, -2.0)),
        Shape::HeightField(field),
        Layer::WORLD,
        Owner::Terrain,
    ))
    .unwrap();
    // A fixed-seed linear congruential generator: the same village every run.
    let mut seed = 0x2545_f491_u64;
    let mut next = move || {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as f32 / (1u64 << 31) as f32
    };
    for i in 0..1_200 {
        let at = Vec3::new(
            next() * 3.0 * TILE_SIZE,
            next() * 4.0,
            next() * 3.0 * TILE_SIZE,
        );
        let size = Vec3::new(0.3 + next() * 4.0, 0.3 + next() * 3.0, 0.3 + next() * 4.0);
        let rotation = Quat::from_rotation_y(next() * std::f32::consts::TAU);
        let shape = if i % 3 == 0 {
            let points = (0..12)
                .map(|_| Vec3::new(next() - 0.5, next() - 0.5, next() - 0.5) * size)
                .collect();
            Shape::ConvexHull { points }
        } else {
            Shape::Box {
                half_extents: size * 0.5,
            }
        };
        w.add_body(BodyDesc::new(
            BodyKind::Static,
            Pose {
                position: at,
                rotation,
            },
            shape,
            Layer::WORLD,
            scenery("village", i),
        ))
        .unwrap();
    }
    w
}

// req: ENG-PHYS-024
#[test]
fn tiles_of_a_dense_village_build_within_45_ms() {
    let w = village();
    let mut times = Vec::new();
    for x in 0..3 {
        for z in 0..3 {
            let input = w.tile_input(TileCoord { x, z }, NavAgent::default());
            let start = Instant::now();
            let tile = input.build().unwrap();
            times.push(start.elapsed().as_secs_f64() * 1000.0);
            assert!(!tile.is_empty());
        }
    }
    times.sort_by(f64::total_cmp);
    let p95 = times[(times.len() * 95).div_ceil(100) - 1];
    // The reference machine's bound is measured there; elsewhere (a loaded CI runner, a
    // development build) only a slowdown by a factor of four fails.
    let bound = if std::env::var_os("MUDWRIGHT_PHYSICS_BENCH").is_some() {
        45.0
    } else {
        180.0
    };
    assert!(p95 <= bound, "95th percentile {p95:.1} ms of {times:?}");
}

#[test]
fn a_tile_builds_on_a_worker_thread() {
    let mut w = lake(1.5);
    let input = w.tile_input(T00, NavAgent::default());
    let tile = std::thread::spawn(move || input.build())
        .join()
        .unwrap()
        .unwrap();
    assert_eq!(tile.coord(), T00);
    w.insert_tile(tile).unwrap();
    assert!(w.has_tile(T00));
    assert_eq!(w.tiles().collect::<Vec<_>>(), [T00]);
}

#[test]
fn a_removed_tile_leaves_the_navmesh() {
    let mut w = lake(1.5);
    build(&mut w, T00);
    assert!(w.remove_tile(T00));
    assert!(!w.has_tile(T00) && !w.remove_tile(T00));
    assert!(w.find_path(SHORE_WEST, SHORE_EAST).is_none());
}

#[test]
fn an_empty_tile_counts_as_built() {
    let mut w = world();
    let tile = w
        .tile_input(TileCoord { x: -3, z: 7 }, NavAgent::default())
        .build()
        .unwrap();
    assert!(tile.is_empty());
    w.insert_tile(tile).unwrap();
    assert!(w.has_tile(TileCoord { x: -3, z: 7 }));
}

#[test]
fn tiles_are_found_by_point() {
    assert_eq!(TileCoord::containing(Vec3::new(0.0, 5.0, 25.5)), T00);
    assert_eq!(
        TileCoord::containing(Vec3::new(-0.1, 0.0, 25.6)),
        TileCoord { x: -1, z: 1 }
    );
}

#[test]
fn the_hull_of_points_in_a_plane_is_its_outline() {
    let hull = hull_2d(vec![
        [0.0, 0.0],
        [2.0, 0.0],
        [1.0, 1.0],
        [2.0, 2.0],
        [0.0, 2.0],
        [2.0, 0.0],
    ]);
    assert_eq!(hull, [[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]]);
}
