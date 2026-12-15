//! Tests of the terrain's collider: holes, the layer a hit names, and the two-stage build.

use std::sync::Arc;
use std::time::{Duration, Instant};

use mudwright_core::math::Vec3;
use mudwright_terrain::testkit::{
    Files, fractal, gray8, gray16, painted, rgba8, shaped, source, weight_pngs, with_weights,
};
use mudwright_terrain::{
    Cover, Lod, LodView, MAX_INSTANCES, MESH_QUADS, Terrain, WeightResolution, mesh_indices,
    scatter,
};

use super::{HeightMatrix, TerrainField};
use crate::{
    BodyDesc, BodyKind, Hit, Layer, LayerMask, Layers, Owner, PhysicsWorld, Pose, QueryFilter,
    Shape,
};

const TICK: f32 = 1.0 / 60.0;

/// Builds the collider the way the world layer will: block jobs, then the height field job.
fn build(terrain: &Terrain) -> TerrainField {
    let matrix = HeightMatrix::new(terrain);
    for block in matrix.blocks() {
        block.expand(terrain, &matrix);
    }
    matrix.finish(terrain).unwrap()
}

fn world_with(terrain: &Terrain) -> PhysicsWorld {
    let mut w = PhysicsWorld::new(Layers::new(), TICK);
    w.add_terrain(build(terrain), Arc::new(terrain.layer_map()), Layer::WORLD)
        .unwrap();
    w.step();
    w
}

fn down(w: &PhysicsWorld, x: f32, y: f32, z: f32) -> Option<Hit> {
    w.cast_ray(
        Vec3::new(x, y, z),
        Vec3::NEG_Y,
        1000.0,
        QueryFilter::layers(LayerMask::ALL),
    )
}

fn cook(files: &Files, top: &str, layers: usize) -> Terrain {
    files.cook(&source(top, layers)).unwrap().terrain
}

// req: ENG-TER-024
#[test]
fn a_ray_down_through_each_hole_cells_center_hits_the_mesh_not_the_terrain() {
    // A 32 × 32 cell terrain with a 4 × 4 cell hole, over a mesh that lies below it.
    let inside = |c: u32, r: u32| (10..14).contains(&c) && (6..10).contains(&r);
    let mut files = Files::flat(33);
    files.png("t/holes", gray8(33, 33, |c, r| u8::from(inside(c, r))));
    let t = cook(&files, "hole_mask = \"t/holes\"", 1);
    let ground = t.sample_height(0, 0).unwrap();

    let mut w = PhysicsWorld::new(Layers::new(), TICK);
    w.add_terrain(build(&t), Arc::new(t.layer_map()), Layer::WORLD)
        .unwrap();
    let mesh = w
        .add_body(BodyDesc::new(
            BodyKind::Static,
            Pose::at(Vec3::new(0.0, ground - 3.0, 0.0)),
            Shape::Box {
                half_extents: Vec3::new(20.0, 0.1, 20.0),
            },
            Layer::WORLD,
            Owner::Entity(7),
        ))
        .unwrap();
    w.step();

    let mut holes = 0;
    for cz in 0..32 {
        for cx in 0..32 {
            let [x, z] = t.sample_position(cx, cz);
            let (x, z) = (x + 0.5 * t.spacing, z + 0.5 * t.spacing);
            let hit = down(&w, x, ground + 10.0, z).unwrap();
            if inside(cx, cz) {
                holes += 1;
                assert_eq!(
                    (hit.body, &hit.owner),
                    (mesh, &Owner::Entity(7)),
                    "({cx}, {cz})"
                );
                assert_eq!(hit.terrain_layer, None);
            } else {
                assert_eq!(hit.owner, Owner::Terrain, "cell ({cx}, {cz})");
                assert!((hit.point.y - ground).abs() < 1e-3);
            }
        }
    }
    assert_eq!(holes, 16);
    // A cell's edge is exact: just inside the hole falls through, just outside stands.
    let [x0, z0] = t.sample_position(10, 6);
    assert_eq!(
        down(&w, x0 + 0.01, ground + 5.0, z0 + 0.01).unwrap().body,
        mesh
    );
    assert_eq!(
        down(&w, x0 - 0.01, ground + 5.0, z0 + 0.01).unwrap().owner,
        Owner::Terrain
    );
}

// req: ENG-TER-010
#[test]
fn a_cell_is_split_along_the_diagonal_from_its_low_z_high_x_corner_to_its_high_z_low_x_one() {
    // One raised sample, the corner of cell (5, 5) with the highest X and Z. The cell's
    // center lies on the split diagonal, so its height is the mean of the two corners that
    // the diagonal joins: the flat ground, if the diagonal joins the other two corners.
    let raised = 16384;
    let mut files = Files::default();
    files.png(
        "t/height",
        gray16(33, 33, |c, r| if (c, r) == (6, 6) { raised } else { 1000 }),
    );
    let t = cook(&files, "", 1);
    let w = world_with(&t);
    let flat = t.sample_height(0, 0).unwrap();
    let [x, z] = t.sample_position(5, 5);
    let center = down(&w, x + 0.5, flat + 200.0, z + 0.5).unwrap();
    assert!((center.point.y - flat).abs() < 1e-3, "{center:?}");
    // Near the raised corner the ground does rise.
    let corner = down(&w, x + 0.95, flat + 200.0, z + 0.95).unwrap();
    assert!(corner.point.y > flat + 1.0, "{corner:?}");
}

// Supports ENG-TER-021: the world layer's hot reload reads the old ground through it.
#[test]
fn the_fields_height_lookup_is_the_cooked_ground_and_finds_none_in_a_hole_or_beyond_the_grid() {
    // The world layer reads an old field's ground with it once the grid is released.
    let inside = |c: u32, r: u32| (10..14).contains(&c) && (6..10).contains(&r);
    let mut files = Files::default();
    files.png(
        "t/height",
        gray16(33, 33, |c, r| (1000 + 997 * c + 1499 * r) as u16),
    );
    files.png("t/holes", gray8(33, 33, |c, r| u8::from(inside(c, r))));
    let t = cook(&files, "hole_mask = \"t/holes\"", 1);
    let field = build(&t);
    t.release_grid();
    let ground = cook(&files, "hole_mask = \"t/holes\"", 1);
    for k in 0..200u32 {
        let (gx, gz) = ((k * 37 % 320) as f32 * 0.1, (k * 53 % 320) as f32 * 0.1);
        let [x, z] = t.sample_position(0, 0);
        let (x, z) = (x + gx * t.spacing, z + gz * t.spacing);
        let got = field.height_at(x, z);
        if ground.is_hole(gx as u32, gz as u32) {
            assert_eq!(got, None, "({gx}, {gz})");
        } else {
            let want = ground.ground_height(gx, gz);
            assert!(
                got.is_some_and(|h| (h - want).abs() < 1e-3),
                "{got:?} for {want}"
            );
        }
    }
    let [far, z] = t.sample_position(32, 3);
    assert_eq!(field.height_at(far + 0.5, z), None);
}

/// The distance along a ray to a triangle, by the Möller–Trumbore test.
fn ray_triangle(origin: Vec3, dir: Vec3, [a, b, c]: [Vec3; 3]) -> Option<f32> {
    let (e1, e2) = (b - a, c - a);
    let p = dir.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-9 {
        return None;
    }
    let s = origin - a;
    let u = s.dot(p) / det;
    let q = s.cross(e1);
    let v = dir.dot(q) / det;
    let t = e2.dot(q) / det;
    (u >= -1e-6 && v >= -1e-6 && u + v <= 1.0 + 1e-6 && t > 0.0).then_some(t)
}

// req: ENG-TER-010
#[test]
fn within_40_cells_the_drawn_triangles_and_the_collider_agree_along_view_rays() {
    // ENG-TER-008's test terrain, smaller: 1 m spacing and fractal noise of 50 m amplitude.
    let t = shaped(257, 1.0, |c, r| fractal(c as f32, r as f32, 50.0));
    let w = world_with(&t);
    let ground = |x: f32, z: f32| {
        let g = |v: f32, o: f32| (v - o) / t.spacing;
        Vec3::new(x, t.ground_height(g(x, t.origin[0]), g(z, t.origin[1])), z)
    };
    let eye = ground(10.0, -5.0) + Vec3::Y * 2.0;
    let lod = Lod::new(&t, 0);
    let mut blocks = Vec::new();
    let view = LodView {
        camera: eye,
        planes: &[],
        view_distance: 250.0,
        finest_level: 0,
    };
    lod.select(&t, &view, &mut blocks);
    // The drawn triangles of the blocks near the camera, as the vertex shader places them.
    let indices = mesh_indices();
    let mut triangles = Vec::new();
    for &b in &blocks {
        let center = ground(
            t.origin[0] + (b.x + b.cells() / 2) as f32 * t.spacing,
            t.origin[1] + (b.z + b.cells() / 2) as f32 * t.spacing,
        );
        if center.distance(eye) > 40.0 + b.cells() as f32 {
            continue;
        }
        let row = MESH_QUADS + 1;
        let vertices: Vec<Vec3> = (0..row * row)
            .map(|v| lod.vertex(&t, eye, b, v % row, v / row))
            .collect();
        for tri in indices.as_chunks::<3>().0 {
            triangles.push((b, tri.map(|i| vertices[i as usize])));
        }
    }
    let mut seed = 99u32;
    let mut next = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as f32 / (1u32 << 24) as f32
    };
    let mut checked = 0;
    while checked < 100 {
        let (a, r) = (next() * std::f32::consts::TAU, next() * 40.0);
        let target = ground(eye.x + a.cos() * r, eye.z + a.sin() * r);
        if target.distance(eye) > 40.0 {
            continue;
        }
        let dir = (target - eye).normalize();
        let (drawn, block) = triangles
            .iter()
            .filter_map(|&(b, tri)| ray_triangle(eye, dir, tri).map(|d| (d, b)))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap();
        assert_eq!(block.level, 0, "{block:?} is drawn coarser within 40 cells");
        let hit = w
            .cast_ray(eye, dir, 100.0, QueryFilter::layers(LayerMask::ALL))
            .unwrap();
        assert!(
            (drawn - hit.distance).abs() <= 0.01,
            "toward {target}: drawn at {drawn} m, collider at {} m",
            hit.distance
        );
        checked += 1;
    }
}

// req: ENG-TER-017
#[test]
fn a_ray_hit_names_the_strongest_layer_at_the_nearest_weight_point() {
    // Patches of layers 0, 7, and 15; weight points are 2 m apart from x = -16.
    let t = painted(|x, _| match x {
        0..6 => 0,
        6..12 => 7,
        _ => 15,
    });
    let w = world_with(&t);
    for (px, layer) in [(2, 0), (8, 7), (14, 15)] {
        let x = -16.0 + 2.0 * px as f32;
        let hit = down(&w, x, 100.0, 1.0).unwrap();
        assert_eq!(
            (hit.owner, hit.terrain_layer),
            (Owner::Terrain, Some(layer)),
            "x = {x}"
        );
    }
    // A sharp border between layers 2 and 5 at the weight points 7 and 8: their midpoint is
    // x = -1, and a tenth of a cell either side belongs to the nearer point.
    let t = painted(|x, _| if x <= 7 { 2 } else { 5 });
    let w = world_with(&t);
    assert_eq!(down(&w, -1.1, 100.0, 0.0).unwrap().terrain_layer, Some(2));
    assert_eq!(down(&w, -0.9, 100.0, 0.0).unwrap().terrain_layer, Some(5));
    // Beyond the grid there is no ground, so there is no hit to name a layer.
    assert!(down(&w, 40.0, 100.0, 0.0).is_none());
}

// req: ENG-TER-029
#[test]
fn a_ray_hit_reports_layer_6_for_the_second_images_blue_channel() {
    let mut files = Files::flat(33);
    let mut images = weight_pngs(17, 2, |_, _| vec![0; 8]);
    images[1] = rgba8(17, 17, |_, _| [0, 0, 255, 0]);
    let top = with_weights(&mut files, images);
    let w = world_with(&cook(&files, &top, 8));
    for (x, z) in [(-15.0, -15.0), (0.0, 0.0), (7.5, -3.0), (15.5, 15.5)] {
        let hit = down(&w, x, 100.0, z).unwrap();
        assert_eq!(hit.terrain_layer, Some(6), "({x}, {z})");
    }
}

// req: ENG-TER-030
#[test]
fn a_ray_hit_on_zero_weights_or_without_weight_images_names_layer_0() {
    let mut files = Files::flat(33);
    let plain = cook(&files, "", 3);
    let top = with_weights(&mut files, weight_pngs(17, 1, |_, _| vec![0; 4]));
    let zeros = cook(&files, &top, 3);
    for t in [&plain, &zeros] {
        assert_eq!(t.weight_resolution, WeightResolution::Half);
        let w = world_with(t);
        for (x, z) in [(-15.5, -15.5), (0.5, 3.5), (15.5, 15.5)] {
            assert_eq!(
                down(&w, x, 100.0, z).unwrap().terrain_layer,
                Some(0),
                "({x}, {z})"
            );
        }
    }
}

// req: ENG-TER-034
#[test]
fn block_jobs_expand_the_heights_in_any_order_and_the_field_matches_the_samples() {
    let heights = |c: u32, r: u32| ((c * 977 + r * 31) % 40_000) as u16;
    let mut files = Files::default();
    files.png("t/height", gray16(97, 65, heights));
    let t = cook(&files, "", 1);
    let matrix = HeightMatrix::new(&t);
    let blocks = matrix.blocks();
    // 65 rows give 1,008 columns to a block, so one block covers the 97 columns; split the
    // check on a taller grid below. Here the order and the values are the point.
    assert_eq!(blocks.iter().map(|b| b.columns().1).sum::<usize>(), 97);
    for block in blocks.into_iter().rev() {
        block.expand(&t, &matrix);
    }
    let data = matrix.lock().clone();
    for z in 0..65 {
        for x in 0..97 {
            assert_eq!(
                data[x as usize * 65 + z as usize],
                t.sample_height(x, z).unwrap()
            );
        }
    }
    let w = world_with(&t);
    for (sx, sz) in [(3u32, 9u32), (50, 60), (96, 0)] {
        let [x, z] = t.sample_position(sx, sz);
        let hit = down(&w, x, 500.0, z).unwrap();
        assert!((hit.point.y - t.sample_height(sx, sz).unwrap()).abs() < 1e-3);
    }
}

// req: ENG-TER-034
#[test]
fn a_maximum_size_terrain_expands_in_jobs_of_at_most_5_ms_and_one_constructor_call() {
    let t = mudwright_terrain::testkit::maximum(false);
    let matrix = HeightMatrix::new(&t);
    let blocks = matrix.blocks();
    assert!(blocks.len() > 2000, "{} jobs", blocks.len());
    let mut times = Vec::with_capacity(blocks.len());
    for block in blocks {
        let start = Instant::now();
        block.expand(&t, &matrix);
        times.push(start.elapsed());
    }
    // ENG-ASSET-026's measure, the 99.9th percentile: a shared test machine can preempt a
    // thread for longer than a job runs, which no job length prevents.
    times.sort();
    let p999 = times[(times.len() * 999).div_ceil(1000) - 1];
    assert!(
        p999 <= Duration::from_millis(5),
        "p99.9 {p999:?}, longest {:?}",
        times.last()
    );
    assert!(
        times[times.len() / 2] < Duration::from_millis(1),
        "median {:?}",
        times[times.len() / 2]
    );
    // The one constructor job moves the matrix into the field without a second copy of it.
    let field = matrix.finish(&t).unwrap();
    assert_eq!(field.origin(), [-4000.0, -4000.0]);
}

// req: ENG-TER-016
#[test]
fn rays_down_through_100_scattered_grass_instances_all_hit_the_terrain_beneath_them() {
    let mut t = shaped(129, 1.0, |c, r| fractal(c as f32, r as f32, 8.0));
    t.layers[0].cover.push(Cover {
        mesh: "t/grass".to_owned(),
        density: 10.0,
        size: (0.8, 1.2),
        min_weight: 0.5,
    });
    let w = world_with(&t);
    let eye = Vec3::new(0.0, t.ground_height(64.0, 64.0) + 1.7, 0.0);
    let grass = scatter(&t, eye, 60.0, MAX_INSTANCES).instances;
    assert!(grass.len() > 10_000);
    let step = grass.len() / 100;
    for g in grass.iter().step_by(step).take(100) {
        let p = g.position;
        let hit = down(&w, p.x, p.y + 2.0, p.z).expect("a hit");
        assert_eq!(hit.owner, Owner::Terrain, "{g:?}");
        assert!((hit.distance - 2.0).abs() < 0.01, "{g:?}: {}", hit.distance);
    }
}

/// A 64 m flat test terrain at 1 m, with a mound around the origin that rises smoothly to
/// `top` m over 10 m.
fn mound(top: f32) -> Terrain {
    shaped(65, 1.0, |c, r| {
        let d = Vec3::new(c as f32 - 32.0, 0.0, r as f32 - 32.0).length();
        if d < 10.0 {
            top * 0.5 * (1.0 + (d / 10.0 * std::f32::consts::PI).cos())
        } else {
            0.0
        }
    })
}

// req: ENG-PHYS-042
#[test]
fn a_character_buried_by_raised_terrain_rises_onto_it_at_most_2_m_per_s_and_stands_there() {
    use crate::{CharacterDesc, CharacterSettings, MAX_PUSH_OUT_SPEED, MovementMode};
    let flat = mound(0.0);
    let mut w = PhysicsWorld::new(Layers::new(), TICK);
    let ground = w
        .add_terrain(build(&flat), Arc::new(flat.layer_map()), Layer::WORLD)
        .unwrap();
    w.step();
    let start = Vec3::new(0.0, flat.ground_height(32.0, 32.0) + 0.01, 0.0);
    let player = w.add_character(CharacterDesc {
        position: start,
        settings: CharacterSettings::default(),
        owner: Owner::Entity(1),
        persistent_id: 1,
    });
    let feet = |w: &PhysicsWorld| w.pose(player).unwrap().position;
    for _ in 0..10 {
        w.move_characters();
        w.step();
    }
    assert_eq!(w.character(player).unwrap().mode, MovementMode::Grounded);

    // The ground rises 2 m beneath it, above the top of its 1.8 m capsule, which touches
    // nothing of the height field's surface: without the lift it falls.
    let raised = mound(2.0);
    let top = raised.ground_height(32.0, 32.0);
    assert!(top > start.y + CharacterSettings::default().height, "{top}");
    let swap = |w: &mut PhysicsWorld, old| {
        w.remove_body(old);
        let body = w
            .add_terrain(build(&raised), Arc::new(raised.layer_map()), Layer::WORLD)
            .unwrap();
        w.step();
        body
    };
    let mut fallen = PhysicsWorld::new(Layers::new(), TICK);
    let old = fallen
        .add_terrain(build(&flat), Arc::new(flat.layer_map()), Layer::WORLD)
        .unwrap();
    let sunk = fallen.add_character(CharacterDesc {
        position: start,
        settings: CharacterSettings::default(),
        owner: Owner::Entity(1),
        persistent_id: 1,
    });
    swap(&mut fallen, old);
    for _ in 0..30 {
        fallen.move_characters();
        fallen.step();
    }
    assert!(fallen.pose(sunk).unwrap().position.y < start.y - 0.1);

    // Lifted, it rises straight up, at most 2 m/s, and stands on the mound's top.
    swap(&mut w, ground);
    w.lift_character(player, top);
    let mut last = feet(&w);
    let mut ticks = 0;
    loop {
        assert!(ticks < 120, "never stood up, at {}", feet(&w));
        w.move_characters();
        w.step();
        let now = feet(&w);
        assert!(
            (now - last).length() <= MAX_PUSH_OUT_SPEED * TICK + 1.0e-4,
            "{last} {now}"
        );
        assert!((now.x - start.x).abs() < 1.0e-4 && (now.z - start.z).abs() < 1.0e-4);
        last = now;
        ticks += 1;
        if w.character(player).unwrap().mode == MovementMode::Grounded {
            break;
        }
    }
    assert!((60..=62).contains(&ticks), "{ticks} ticks for 2 m at 2 m/s");
    for _ in 0..30 {
        w.move_characters();
        w.step();
    }
    let state = w.character(player).unwrap();
    assert_eq!(state.mode, MovementMode::Grounded);
    assert_eq!(state.ground.as_ref().unwrap().owner, Owner::Terrain);
    assert!((feet(&w).y - top).abs() < 0.03, "{} on {top}", feet(&w));
}

#[test]
fn the_matrix_and_the_field_report_the_ram_they_hold() {
    let mut files = Files::default();
    files.png("t/height", gray16(97, 65, |c, r| (c + r) as u16));
    let t = cook(&files, "", 1);
    let matrix = HeightMatrix::new(&t);
    assert_eq!(matrix.bytes(), 97 * 65 * 4);
    // A status byte per cell joins the heights.
    let expected = matrix.field_bytes();
    assert_eq!(expected, 97 * 65 * 4 + 96 * 64);
    for block in matrix.blocks() {
        block.expand(&t, &matrix);
    }
    assert_eq!(matrix.finish(&t).unwrap().bytes(), expected);
}

#[test]
fn an_overlap_test_finds_the_terrain_with_every_query_shape() {
    let w = world_with(&mound(0.0));
    let all = QueryFilter::layers(LayerMask::ALL);
    let shapes = [
        crate::QueryShape::Sphere { radius: 0.1 },
        crate::QueryShape::Capsule {
            half_height: 0.4,
            radius: 0.05,
        },
        crate::QueryShape::Box {
            half_extents: Vec3::splat(0.1),
        },
    ];
    for shape in shapes {
        let at = |y: f32| w.overlap(shape, Pose::at(Vec3::new(1.0, y, 2.0)), all);
        let owners: Vec<Owner> = at(0.0).into_iter().map(|(_, o)| o).collect();
        assert_eq!(owners, [Owner::Terrain], "{shape:?}");
        assert!(at(1.0).is_empty(), "{shape:?}");
    }
}

#[cfg(feature = "editor")]
#[test]
fn a_patched_field_replaces_the_terrains_collision_and_keeps_its_holes() {
    use mudwright_terrain::HeightPatch;
    // A 32 × 32 cell flat terrain at 0 m with a hole at cell (2, 2), around the origin.
    let mut files = Files::flat(33);
    files.png("t/holes", gray8(33, 33, |c, r| u8::from((c, r) == (2, 2))));
    let t = cook(&files, "hole_mask = \"t/holes\"", 1);
    let mut w = PhysicsWorld::new(Layers::new(), TICK);
    let field = build(&t);
    let body = w
        .add_terrain(field.clone(), Arc::new(t.layer_map()), Layer::WORLD)
        .unwrap();
    w.step();
    // Samples 15..=17 along both axes, around the origin, raised to the range's top.
    let patch = HeightPatch {
        x: 15,
        z: 15,
        width: 3,
        depth: 3,
        heights: vec![u16::MAX; 9],
    };
    let top = t.height_of(u16::MAX);
    let patched = field.patched(&t, &patch);
    assert!((patched.height_at(0.0, 0.0).unwrap() - top).abs() < 1e-3);
    assert_eq!(
        field.height_at(0.0, 0.0),
        Some(t.height_of(t.grid().unwrap().heights[0]))
    );
    assert!(w.set_terrain_field(body, patched, [-1.0, -1.0, 1.0, 1.0]));
    let hit = down(&w, 0.0, top + 10.0, 0.0).unwrap();
    assert!((hit.point.y - top).abs() < 1e-3, "{hit:?}");
    // The hole stays a hole.
    let corner = t.sample_position(2, 2);
    assert_eq!(patched_hole(&w, corner), None);
}

#[cfg(feature = "editor")]
fn patched_hole(w: &PhysicsWorld, corner: [f32; 2]) -> Option<Hit> {
    down(w, corner[0] + 0.5, 100.0, corner[1] + 0.5)
}
