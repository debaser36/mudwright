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
        let tile = build_tile(&config(x, 0), &v, &t, &[], &[], &[])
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
            build_tile(&config(x, 0), &v, &t, &[], &[], &[])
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
        build_tile(&config(0, 0), &v, &t, &[strip], &[], &[])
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
fn closest_points_give_each_polygon_near_a_point_its_point_nearest_it() {
    let (v, t) = floor(-10.0, 40.0);
    // The strip leaves two floors, each a polygon or more, 4 m apart.
    let strip = Volume {
        outline: vec![[-5.0, 10.0], [35.0, 10.0], [35.0, 14.0], [-5.0, 14.0]],
        min_y: -1.0,
        max_y: 0.5,
    };
    let mut nav = navmesh();
    let tile = build_tile(&config(0, 0), &v, &t, &[strip], &[], &[]);
    nav.add_tile(tile.unwrap().unwrap()).unwrap();
    let points = nav.closest_points([5.0, 0.0, 12.0], [3.0, 2.0, 3.0]);
    let near = |z: f32| {
        points
            .iter()
            .any(|p| (p[2] - z).abs() < 0.3 && (p[0] - 5.0).abs() < 0.3)
    };
    assert!(near(10.0) && near(14.0), "{points:?}");
    assert!(
        points.iter().all(|p| p[2] <= 10.3 || p[2] >= 13.7),
        "{points:?}"
    );
    assert!(
        nav.closest_points([5.0, 0.0, 12.0], [3.0, 2.0, 1.0])
            .is_empty()
    );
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
    let tile = build_tile(&config(0, 0), &v, &t, &[], &[strip], &[]);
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
        build_tile(&config(0, 0), &v, &t, &[], &[], &[])
            .unwrap()
            .is_none()
    );
    assert!(
        build_tile(&config(0, 0), &[], &[], &[], &[], &[])
            .unwrap()
            .is_none()
    );
}

#[test]
fn malformed_input_is_an_error() {
    let (v, _) = floor(0.0, 10.0);
    assert_eq!(
        build_tile(&config(0, 0), &v, &[[0, 1, 9]], &[], &[], &[]).unwrap_err(),
        Error::Input("a triangle names a missing vertex")
    );
    let thin = Volume {
        outline: vec![[0.0, 0.0], [1.0, 0.0]],
        min_y: 0.0,
        max_y: 1.0,
    };
    assert!(matches!(
        build_tile(&config(0, 0), &v, &[[0, 2, 1]], &[thin], &[], &[]),
        Err(Error::Input(_))
    ));
}

#[test]
fn a_tile_built_again_replaces_the_old_one() {
    let (v, t) = floor(-10.0, 40.0);
    let mut nav = navmesh();
    for _ in 0..2 {
        nav.add_tile(
            build_tile(&config(0, 0), &v, &t, &[], &[], &[])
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
    let tile = std::thread::spawn(move || build_tile(&config(0, 0), &v, &t, &[], &[], &[]))
        .join()
        .unwrap()
        .unwrap()
        .unwrap();
    let mut nav = navmesh();
    nav.add_tile(tile).unwrap();
    assert!(nav.nearest_point([5.0, 0.0, 5.0], EXTENTS).is_some());
}

#[test]
fn a_copy_of_tile_data_paths_as_the_original_does() {
    let (v, t) = floor(-10.0, 60.0);
    let build = |x| {
        build_tile(&config(x, 0), &v, &t, &[], &[], &[])
            .unwrap()
            .unwrap()
    };
    let mut original = navmesh();
    let mut copied = navmesh();
    for x in 0..2 {
        let tile = build(x);
        let copy = TileData::from_bytes(tile.bytes()).unwrap();
        assert_eq!(copy.bytes(), tile.bytes());
        original.add_tile(tile).unwrap();
        copied.add_tile(copy).unwrap();
    }
    let path = |nav: &mut NavMesh| {
        nav.find_path([2.0, 0.0, 2.0], [48.0, 0.0, 20.0], EXTENTS)
            .unwrap()
            .points
    };
    assert_eq!(path(&mut copied), path(&mut original));
    assert!(TileData::from_bytes(&[]).is_err());
}

/// Appends a quad at height `y` over x from `x0` to `x1` and z from `z0` to `z1`, facing up.
fn quad(v: &mut Vec<[f32; 3]>, t: &mut Vec<[u32; 3]>, y: f32, x: [f32; 2], z: [f32; 2]) {
    let base = v.len() as u32;
    v.extend([
        [x[0], y, z[0]],
        [x[1], y, z[0]],
        [x[1], y, z[1]],
        [x[0], y, z[1]],
    ]);
    t.extend([[base, base + 2, base + 1], [base, base + 3, base + 2]]);
}

/// A ledge 3 m high in tile (0, 0) that drops to the ground in tile (1, 0) at x 24, with a
/// link from its edge down to the ground, built into both tiles.
fn ledge(link: Option<Link>) -> NavMesh {
    let (mut v, mut t) = (Vec::new(), Vec::new());
    quad(&mut v, &mut t, 3.0, [-10.0, 24.0], [-10.0, 20.0]);
    quad(&mut v, &mut t, 0.0, [24.0, 60.0], [-10.0, 20.0]);
    let links: Vec<Link> = link.into_iter().collect();
    let mut nav = navmesh();
    for x in 0..2 {
        let tile = build_tile(&config(x, 0), &v, &t, &[], &[], &links);
        nav.add_tile(tile.unwrap().unwrap()).unwrap();
    }
    nav
}

fn drop_link(bidirectional: bool) -> Link {
    Link {
        start: [23.5, 3.0, 5.0],
        end: [25.5, 0.0, 5.0],
        reach: 1.0,
        bidirectional,
        id: 7,
    }
}

const TOP: [f32; 3] = [5.0, 3.0, 5.0];
const BOTTOM: [f32; 3] = [40.0, 0.0, 5.0];

#[test]
fn a_link_joins_the_tiles_at_its_ends_and_is_one_way_unless_bidirectional() {
    let mut nav = ledge(None);
    assert!(!nav.find_path(TOP, BOTTOM, EXTENTS).unwrap().complete);
    for bidirectional in [false, true] {
        let mut nav = ledge(Some(drop_link(bidirectional)));
        let down = nav.find_path(TOP, BOTTOM, EXTENTS).unwrap();
        assert!(down.complete, "{down:?}");
        assert!(
            down.points
                .iter()
                .any(|p| p[1] < 0.1 && (p[0] - 25.5).abs() < 0.5),
            "the path goes down the link: {down:?}"
        );
        let up = nav.find_path(BOTTOM, TOP, EXTENTS).unwrap();
        assert_eq!(up.complete, bidirectional, "{up:?}");
    }
    // With the lower tile gone, the link leads nowhere.
    let mut nav = ledge(Some(drop_link(true)));
    nav.remove_tile(1, 0);
    assert!(
        nav.find_path(TOP, [20.0, 3.0, 5.0], EXTENTS)
            .unwrap()
            .complete
    );
    assert!(nav.find_path(TOP, BOTTOM, EXTENTS).is_none());
}

const AVOIDANCE: Avoidance = Avoidance {
    max_acceleration: 8.0,
    vel_bias: 0.4,
    weight_desired: 2.0,
    weight_current: 0.75,
    weight_side: 0.75,
    weight_impact: 2.5,
    horizon: 2.5,
    divisions: 7,
    rings: 2,
    depth: 5,
};

/// Moves an agent by the crowd's velocity until `stop` holds, at most 60 s of 60 steps a second;
/// returns where it stands.
fn walk(
    nav: &mut NavMesh,
    slot: AgentSlot,
    mut at: [f32; 3],
    stop: impl Fn(&mut NavMesh, [f32; 3]) -> bool,
) -> [f32; 3] {
    let dt = 1.0 / 60.0;
    let mut v = [0.0f32; 3];
    for _ in 0..3600 {
        assert!(nav.sync_agent(slot, at, v, 1.4));
        nav.steer(&[(slot, true)], dt, &AVOIDANCE);
        if stop(nav, at) {
            return at;
        }
        v = nav.agent_velocity(slot);
        at = [at[0] + v[0] * dt, at[1], at[2] + v[2] * dt];
    }
    panic!("never stopped, at {at:?}");
}

#[test]
fn the_crowd_hands_an_agent_at_a_link_s_start_to_the_link_and_takes_it_back_at_the_end() {
    let mut nav = ledge(Some(drop_link(false)));
    let slot = nav.add_agent(0.4, 0.3, 1.8).unwrap();
    let plan = nav.plan(slot, TOP, BOTTOM, EXTENTS, EXTENTS).unwrap();
    assert!(plan.complete);
    let at = walk(&mut nav, slot, TOP, |nav, _| nav.agent_link(slot).is_some());
    let crossing = nav.agent_link(slot).unwrap();
    assert_eq!(crossing.id, 7);
    assert!(
        (crossing.from[0] - 23.5).abs() < 0.5 && (crossing.from[1] - 3.0).abs() < 0.1,
        "{crossing:?}"
    );
    assert!(
        (crossing.to[0] - 25.5).abs() < 0.1 && crossing.to[1] < 0.1,
        "{crossing:?}"
    );
    let flat = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).hypot(a[2] - b[2]);
    assert!(
        flat(at, crossing.from) <= 0.4,
        "handed over within its radius: {at:?}"
    );
    // The step that hands it over gives it no velocity.
    assert_eq!(nav.agent_velocity(slot), [0.0; 3]);
    // Crossing, in mid-air off the navmesh, it isn't steered but keeps its own velocity, and
    // its path waits at the link's end.
    assert!(nav.sync_agent(slot, [24.5, 1.5, 5.0], [1.0, -2.0, 0.0], 1.4));
    nav.steer(&[(slot, true)], 1.0 / 60.0, &AVOIDANCE);
    assert_eq!(nav.agent_velocity(slot), [1.0, 0.0, 0.0]);
    nav.finish_link(slot);
    assert_eq!(nav.agent_link(slot), None);
    let end = walk(&mut nav, slot, crossing.to, |_, at| flat(at, BOTTOM) < 0.2);
    assert!(end[0] > 39.0);
}

#[test]
fn a_tile_graph_holds_every_polygon_and_link_with_the_portals_between_them() {
    let nav = ledge(Some(drop_link(false)));
    assert_eq!(nav.tile_graph(5, 5), TileGraph::default());
    let (a, b) = (nav.tile_graph(0, 0), nav.tile_graph(1, 0));
    let polys: Vec<&GraphPoly> = a.polys.iter().chain(&b.polys).collect();
    let edges: Vec<&GraphEdge> = a.edges.iter().chain(&b.edges).collect();
    // The link is a polygon of the tile it starts in, its two corners its ends.
    let links: Vec<&&GraphPoly> = polys.iter().filter(|p| p.link).collect();
    assert_eq!(links.len(), 1);
    let link = links[0];
    assert!(a.polys.contains(link));
    assert_eq!(link.verts.len(), 2);
    assert!((link.verts[1][0] - 25.5).abs() < 0.5, "{link:?}");
    // One way: only the ledge leads into the link. The link leads to the polygons at both
    // its ends, each through the end there.
    let into: Vec<&&GraphEdge> = edges.iter().filter(|e| e.to == link.poly).collect();
    assert_eq!(into.len(), 1, "{edges:?}");
    assert!(
        into[0].left == into[0].right && into[0].left[1] > 2.5,
        "{into:?}"
    );
    let out: Vec<&&GraphEdge> = edges.iter().filter(|e| e.from == link.poly).collect();
    assert_eq!(out.len(), 2, "{edges:?}");
    let down = out.iter().find(|e| e.to != into[0].from).unwrap();
    assert!(down.left == down.right && down.left[1] < 0.5, "{down:?}");
    // Every other edge's portal is a stretch of a polygon edge, and its neighbor links back.
    for e in edges
        .iter()
        .filter(|e| e.from != link.poly && e.to != link.poly)
    {
        assert_ne!(e.left, e.right, "{e:?}");
        assert!(
            edges
                .iter()
                .any(|back| back.from == e.to && back.to == e.from),
            "{e:?}"
        );
    }
    // The ground of both tiles meets at their shared edge, x = 25.6.
    let ground_of = |g: &TileGraph| -> Vec<PolyRef> {
        g.polys
            .iter()
            .filter(|p| !p.link && p.verts.iter().all(|v| v[1] < 0.5))
            .map(|p| p.poly)
            .collect()
    };
    let (ga, gb) = (ground_of(&a), ground_of(&b));
    assert!(
        a.edges.iter().any(|e| ga.contains(&e.from)
            && gb.contains(&e.to)
            && (e.left[0] - TILE).abs() < 0.01
            && (e.right[0] - TILE).abs() < 0.01),
        "{:?}",
        a.edges
    );
}
