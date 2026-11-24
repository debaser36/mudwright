use super::*;

const TILE: f32 = 25.6;

fn config(x: i32, z: i32) -> TileConfig {
    TileConfig {
        tile_x: x,
        tile_z: z,
        bmin: [x as f32 * TILE, -1.0, z as f32 * TILE],
        bmax: [(x + 1) as f32 * TILE, 5.0, (z + 1) as f32 * TILE],
        cell_size: 0.2,
        cell_height: 0.05,
        border_cells: 5,
        agent_height: 1.8,
        agent_radius: 0.3,
        agent_climb: 0.35,
        agent_max_slope_deg: 45.0,
        max_edge_len: 12.0,
        max_simplification_error: 1.3,
        min_region_area: 64,
        merge_region_area: 400,
        detail_sample_dist: 1.2,
        detail_sample_max_error: 0.05,
    }
}

/// A floor at height 0 from `min` to `max` in x and z, facing up.
fn floor(min: f32, max: f32) -> (Vec<[f32; 3]>, Vec<[u32; 3]>) {
    let v = vec![
        [min, 0.0, min],
        [max, 0.0, min],
        [max, 0.0, max],
        [min, 0.0, max],
    ];
    (v, vec![[0, 2, 1], [0, 3, 2]])
}

fn navmesh() -> NavMesh {
    NavMesh::new([0.0; 3], TILE, 64, 2048).unwrap()
}

const EXTENTS: [f32; 3] = [1.0, 2.0, 1.0];

#[test]
fn a_floor_builds_a_tile_that_paths_cross() {
    let (v, t) = floor(-10.0, 60.0);
    let mut nav = navmesh();
    for x in 0..2 {
        let tile = build_tile(&config(x, 0), &v, &t, &[], &[])
            .unwrap()
            .unwrap();
        assert!(!tile.is_empty());
        nav.add_tile(tile).unwrap();
    }
    assert_eq!(nav.tile_count(), 2);
    let path = nav
        .find_path([2.0, 0.0, 2.0], [48.0, 0.0, 20.0], EXTENTS)
        .unwrap();
    assert!(path.complete);
    let last = path.points.last().unwrap();
    assert!((last[0] - 48.0).abs() < 0.3 && (last[2] - 20.0).abs() < 0.3);
}

#[test]
fn a_removed_tile_breaks_paths_through_it() {
    let (v, t) = floor(-10.0, 60.0);
    let mut nav = navmesh();
    for x in 0..2 {
        nav.add_tile(
            build_tile(&config(x, 0), &v, &t, &[], &[])
                .unwrap()
                .unwrap(),
        )
        .unwrap();
    }
    assert!(nav.remove_tile(1, 0));
    assert!(!nav.remove_tile(1, 0));
    assert!(
        nav.find_path([2.0, 0.0, 2.0], [48.0, 0.0, 20.0], EXTENTS)
            .is_none()
    );
}

#[test]
fn an_excluded_volume_leaves_the_navmesh() {
    let (v, t) = floor(-10.0, 40.0);
    // A strip across the whole tile, from z = 10 to z = 14.
    let strip = Volume {
        outline: vec![[-5.0, 10.0], [35.0, 10.0], [35.0, 14.0], [-5.0, 14.0]],
        min_y: -1.0,
        max_y: 0.5,
    };
    let mut nav = navmesh();
    nav.add_tile(
        build_tile(&config(0, 0), &v, &t, &[strip], &[])
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert!(nav.nearest_point([5.0, 0.0, 12.0], EXTENTS).is_none());
    let path = nav
        .find_path([5.0, 0.0, 5.0], [5.0, 0.0, 20.0], EXTENTS)
        .unwrap();
    assert!(!path.complete, "the strip cuts the floor in two");
}

#[test]
fn a_door_volume_gets_polygons_that_block_paths_while_blocked() {
    let (v, t) = floor(-10.0, 40.0);
    let strip = Volume {
        outline: vec![[-5.0, 10.0], [35.0, 10.0], [35.0, 14.0], [-5.0, 14.0]],
        min_y: -1.0,
        max_y: 0.5,
    };
    let mut nav = navmesh();
    let tile = build_tile(&config(0, 0), &v, &t, &[], &[strip]);
    nav.add_tile(tile.unwrap().unwrap()).unwrap();
    let doors = nav.door_polys([12.0, 0.0, 12.0], [20.0, 1.0, 2.0]);
    assert!(!doors.is_empty());
    // None outside the strip.
    assert!(
        nav.door_polys([12.0, 0.0, 5.0], [20.0, 1.0, 2.0])
            .is_empty()
    );
    let across = |nav: &mut NavMesh| {
        nav.find_path([5.0, 0.0, 5.0], [5.0, 0.0, 20.0], EXTENTS)
            .unwrap()
            .complete
    };
    assert!(across(&mut nav));
    for &p in &doors {
        assert!(nav.set_blocked(p, true));
    }
    assert!(!across(&mut nav), "blocked polygons cut the floor in two");
    assert_eq!(nav.door_polys([12.0, 0.0, 12.0], [20.0, 1.0, 2.0]), doors);
    for &p in &doors {
        nav.set_blocked(p, false);
    }
    assert!(across(&mut nav));
}

#[test]
fn a_tile_with_nothing_walkable_is_none() {
    let (v, t) = floor(100.0, 120.0);
    assert!(
        build_tile(&config(0, 0), &v, &t, &[], &[])
            .unwrap()
            .is_none()
    );
    assert!(
        build_tile(&config(0, 0), &[], &[], &[], &[])
            .unwrap()
            .is_none()
    );
}

#[test]
fn malformed_input_is_an_error() {
    let (v, _) = floor(0.0, 10.0);
    assert_eq!(
        build_tile(&config(0, 0), &v, &[[0, 1, 9]], &[], &[]).unwrap_err(),
        Error::Input("a triangle names a missing vertex")
    );
    let thin = Volume {
        outline: vec![[0.0, 0.0], [1.0, 0.0]],
        min_y: 0.0,
        max_y: 1.0,
    };
    assert!(matches!(
        build_tile(&config(0, 0), &v, &[[0, 2, 1]], &[thin], &[]),
        Err(Error::Input(_))
    ));
}

#[test]
fn a_tile_built_again_replaces_the_old_one() {
    let (v, t) = floor(-10.0, 40.0);
    let mut nav = navmesh();
    for _ in 0..2 {
        nav.add_tile(
            build_tile(&config(0, 0), &v, &t, &[], &[])
                .unwrap()
                .unwrap(),
        )
        .unwrap();
    }
    assert_eq!(nav.tile_count(), 1);
}

#[test]
fn tile_data_moves_to_another_thread() {
    let (v, t) = floor(-10.0, 40.0);
    let tile = std::thread::spawn(move || build_tile(&config(0, 0), &v, &t, &[], &[]))
        .join()
        .unwrap()
        .unwrap()
        .unwrap();
    let mut nav = navmesh();
    nav.add_tile(tile).unwrap();
    assert!(nav.nearest_point([5.0, 0.0, 5.0], EXTENTS).is_some());
}
