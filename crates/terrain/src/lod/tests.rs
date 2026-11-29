//! Tests of the quadtree bounds, the block selection, and the vertex blend, on the CPU model of
//! the draw that render's shader follows.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use mudwright_core::math::{Vec3, Vec4};

use super::{Block, Lod, LodView, MESH_QUADS};
use crate::cooked::Terrain;
use crate::quadtree::{block_cells, root_level};
use crate::testkit::{fractal, shaped};

const FPS: f32 = 60.0;
const SPEED: f32 = 12.0;
const VIEW_DISTANCE: f32 = 250.0;

/// ENG-TER-008's test terrain: 1 m spacing, fractal noise of 50 m amplitude, 1,600 cells per
/// side, which isn't a power of two times 32, so the four root blocks reach beyond the grid.
fn noise() -> &'static Terrain {
    static T: OnceLock<Terrain> = OnceLock::new();
    T.get_or_init(|| shaped(1601, 1.0, |c, r| fractal(c as f32, r as f32, 50.0)))
}

/// The ground's region-space point under (x, z).
fn ground_at(t: &Terrain, x: f32, z: f32) -> Vec3 {
    let h = t.ground_height((x - t.origin[0]) / t.spacing, (z - t.origin[1]) / t.spacing);
    Vec3::new(x, h, z)
}

/// A camera 2 m above the ground, pitched 35° down, moving at 12 m/s along a straight line
/// at 30° from +X, `frame` frames after it started at (-312, -180).
struct Camera {
    position: Vec3,
    planes: Vec<Vec4>,
}

fn camera(t: &Terrain, frame: u32) -> Camera {
    let yaw = 30f32.to_radians();
    let along = Vec3::new(yaw.cos(), 0.0, yaw.sin());
    let start = Vec3::new(-312.0, 0.0, -180.0);
    let flat = start + along * (SPEED * frame as f32 / FPS);
    let position = ground_at(t, flat.x, flat.z) + Vec3::Y * 2.0;
    let pitch = -35f32.to_radians();
    let forward = (along * pitch.cos() + Vec3::Y * pitch.sin()).normalize();
    Camera {
        position,
        planes: frustum(
            position,
            forward,
            60f32.to_radians(),
            16.0 / 9.0,
            VIEW_DISTANCE,
        ),
    }
}

/// The planes of a perspective view frustum, pointing inward.
fn frustum(eye: Vec3, forward: Vec3, fov_y: f32, aspect: f32, far: f32) -> Vec<Vec4> {
    let right = forward.cross(Vec3::Y).normalize();
    let up = right.cross(forward);
    let (tv, th) = ((fov_y / 2.0).tan(), (fov_y / 2.0).tan() * aspect);
    let through = |axis: Vec3, edge: Vec3| {
        let mut n = axis.cross(edge).normalize();
        if n.dot(forward) < 0.0 {
            n = -n;
        }
        n.extend(-n.dot(eye))
    };
    vec![
        through(up, forward - right * th),
        through(up, forward + right * th),
        through(right, forward - up * tv),
        through(right, forward + up * tv),
        forward.extend(-forward.dot(eye) - 0.1),
        (-forward).extend(forward.dot(eye) + far),
    ]
}

fn view<'a>(c: &'a Camera, finest_level: u32) -> LodView<'a> {
    LodView {
        camera: c.position,
        planes: &c.planes,
        view_distance: VIEW_DISTANCE,
        finest_level,
    }
}

/// The drawn block containing grid position (gx, gz), in cells.
fn block_at(drawn: &HashSet<Block>, root: u32, gx: f32, gz: f32) -> Option<Block> {
    (0..=root).find_map(|level| {
        let side = block_cells(level);
        let b = Block {
            level,
            x: (gx / side as f32).floor() as u32 * side,
            z: (gz / side as f32).floor() as u32 * side,
        };
        drawn.contains(&b).then_some(b)
    })
}

/// A block edge: 0 at its lowest X, 1 at its highest X, 2 at its lowest Z, 3 at its highest Z.
fn edge_vertex(edge: u32, t: u32) -> (u32, u32) {
    match edge {
        0 => (0, t),
        1 => (MESH_QUADS, t),
        2 => (t, 0),
        _ => (t, MESH_QUADS),
    }
}

fn facing(edge: u32) -> u32 {
    edge ^ 1
}

/// The drawn height at `along`, the region-space coordinate along an edge's direction, of
/// the polyline through an edge's vertices.
fn polyline_height(points: &[(f32, f32)], along: f32) -> Option<f32> {
    points.windows(2).find_map(|w| {
        let ((a0, y0), (a1, y1)) = (w[0], w[1]);
        if along < a0 - 1e-4 || along > a1 + 1e-4 {
            return None;
        }
        if a1 - a0 < 1e-6 {
            return Some(y0);
        }
        Some(y0 + (y1 - y0) * ((along - a0) / (a1 - a0)).clamp(0.0, 1.0))
    })
}

// req: ENG-TER-008
#[test]
fn blocks_of_different_levels_meet_without_gaps_along_a_60_s_path() {
    let t = noise();
    let lod = Lod::new(t, 0);
    let (cells_x, cells_z) = (t.cells_x() as f32, t.cells_z() as f32);
    let mut blocks = Vec::new();
    let (mut across_levels, mut levels_seen) = (0u64, HashSet::new());
    for frame in 0..(60.0 * FPS) as u32 {
        let c = camera(t, frame);
        lod.select(t, &view(&c, 0), &mut blocks);
        let drawn: HashSet<Block> = blocks.iter().copied().collect();
        let mut edges: HashMap<(Block, u32), Vec<(f32, f32)>> = HashMap::new();
        for &a in &blocks {
            levels_seen.insert(a.level);
            for edge in 0..4 {
                for i in 0..=MESH_QUADS {
                    let (vi, vj) = edge_vertex(edge, i);
                    let v = lod.vertex(t, c.position, a, vi, vj);
                    let (gx, gz) = (
                        (v.x - t.origin[0]) / t.spacing,
                        (v.z - t.origin[1]) / t.spacing,
                    );
                    // A vertex on an edge slides only along it.
                    let line = match edge {
                        0 => (gx, a.x),
                        1 => (gx, a.x + a.cells()),
                        2 => (gz, a.z),
                        _ => (gz, a.z + a.cells()),
                    };
                    assert!((line.0 - line.1 as f32).abs() < 1e-3, "{a:?} edge {edge}");
                    // The point just across the edge, moved along it toward the block's middle so
                    // that a corner finds the block across this edge, not the diagonal one.
                    let out = if edge % 2 == 0 { -0.25 } else { 0.25 };
                    let inward = |g: f32, start: u32| {
                        g.clamp(start as f32 + 0.25, (start + a.cells()) as f32 - 0.25)
                    };
                    let (ox, oz) = if edge < 2 {
                        (gx + out, inward(gz, a.z))
                    } else {
                        (inward(gx, a.x), gz + out)
                    };
                    if !(0.0..cells_x).contains(&ox) || !(0.0..cells_z).contains(&oz) {
                        continue;
                    }
                    let Some(b) = block_at(&drawn, lod.root(), ox, oz) else {
                        continue;
                    };
                    let points = edges.entry((b, facing(edge))).or_insert_with(|| {
                        (0..=MESH_QUADS)
                            .map(|k| {
                                let (bi, bj) = edge_vertex(facing(edge), k);
                                let p = lod.vertex(t, c.position, b, bi, bj);
                                (if edge < 2 { p.z } else { p.x }, p.y)
                            })
                            .collect()
                    });
                    let along = if edge < 2 { v.z } else { v.x };
                    let h = polyline_height(points, along)
                        .unwrap_or_else(|| panic!("{along} off {b:?}'s edge"));
                    assert!(
                        (h - v.y).abs() < 1e-3,
                        "frame {frame}: a gap of {} m between {a:?} and {b:?}",
                        h - v.y
                    );
                    across_levels += u64::from(a.level != b.level);
                }
            }
        }
        // Every point of the ground in view and within the view distance is in a drawn block.
        if frame % 10 == 0 {
            for sz in -25..=25 {
                for sx in -25..=25 {
                    let (x, z) = (
                        c.position.x + sx as f32 * 10.0,
                        c.position.z + sz as f32 * 10.0,
                    );
                    let (gx, gz) = (x - t.origin[0], z - t.origin[1]);
                    let p = ground_at(t, x, z);
                    let seen = c.planes.iter().all(|pl| pl.truncate().dot(p) + pl.w > 0.01);
                    if !(0.0..cells_x).contains(&gx)
                        || !(0.0..cells_z).contains(&gz)
                        || !seen
                        || p.distance(c.position) > VIEW_DISTANCE - 0.01
                    {
                        continue;
                    }
                    assert!(
                        block_at(&drawn, lod.root(), gx, gz).is_some(),
                        "frame {frame}: no block draws ({x}, {z})"
                    );
                }
            }
        }
    }
    assert!(levels_seen.len() >= 3, "{levels_seen:?}");
    assert!(
        across_levels > 10_000,
        "{across_levels} edge vertices across levels"
    );
}

// req: ENG-TER-009
#[test]
fn no_vertex_moves_more_than_5_cm_between_frames_at_12_m_s() {
    let t = noise();
    let lod = Lod::new(t, 0);
    let mut blocks = Vec::new();
    let mut before: HashMap<(u32, u32), Vec3> = HashMap::new();
    let mut drawn_before: HashSet<Block> = HashSet::new();
    let (mut worst, mut splits) = (0f32, 0u32);
    for frame in 0..(10.0 * FPS) as u32 {
        let c = camera(t, frame);
        lod.select(t, &view(&c, 0), &mut blocks);
        let mut now: HashMap<(u32, u32), Vec3> = HashMap::new();
        for &b in &blocks {
            let split = frame > 0
                && !drawn_before.contains(&b)
                && b.level < lod.root()
                && drawn_before.contains(&Block {
                    level: b.level + 1,
                    x: b.x / block_cells(b.level + 1) * block_cells(b.level + 1),
                    z: b.z / block_cells(b.level + 1) * block_cells(b.level + 1),
                });
            splits += u32::from(split);
            for j in 0..=MESH_QUADS {
                for i in 0..=MESH_QUADS {
                    let at = (b.x + i * b.step(), b.z + j * b.step());
                    let p = lod.vertex(t, c.position, b, i, j);
                    if let Some(old) = before.get(&at) {
                        worst = worst.max(p.distance(*old));
                    } else if split {
                        // A vertex new in a block that just split starts where the coarser
                        // vertex it blends onto was drawn.
                        let even = |v: u32| v - v % (2 * b.step());
                        let target = before[&(even(at.0), even(at.1))];
                        worst = worst.max(p.distance(target));
                    }
                    now.entry(at).or_insert(p);
                }
            }
        }
        assert!(worst <= 0.05, "frame {frame}: a vertex moved {worst} m");
        before = now;
        drawn_before = blocks.iter().copied().collect();
    }
    assert!(splits > 10, "{splits} splits");
    assert!(worst > 0.001, "nothing blended: {worst} m");
}

// req: ENG-TER-011
#[test]
fn no_block_wholly_beyond_the_view_distance_is_drawn() {
    let t = noise();
    let mut blocks = Vec::new();
    for (finest, eye) in [
        (0, Vec3::new(0.0, 2.0, 0.0)),
        (0, Vec3::new(250.0, 150.0, -200.0)),
        (0, Vec3::new(-700.0, 5.0, 650.0)),
        (1, Vec3::new(0.0, 2.0, 0.0)),
    ] {
        let eye = ground_at(t, eye.x, eye.z) + Vec3::Y * eye.y;
        let lod = Lod::new(t, finest);
        // A top-down capture from the camera sees all around it: no frustum culls.
        let view = LodView {
            camera: eye,
            planes: &[],
            view_distance: 500.0,
            finest_level: finest,
        };
        lod.select(t, &view, &mut blocks);
        let mut farthest = 0f32;
        for b in &blocks {
            let [lo, hi] = t
                .quadtree
                .bounds(b.level, b.x / b.cells(), b.z / b.cells())
                .unwrap();
            let min = Vec3::new(
                t.origin[0] + b.x as f32,
                t.height_of(lo),
                t.origin[1] + b.z as f32,
            );
            let end = |s: u32, cells: u32| (s + b.cells()).min(cells) as f32;
            let max = Vec3::new(
                t.origin[0] + end(b.x, t.cells_x()),
                t.height_of(hi),
                t.origin[1] + end(b.z, t.cells_z()),
            );
            let nearest = (min - eye).max(eye - max).max(Vec3::ZERO).length();
            assert!(nearest <= 500.0, "{b:?} is {nearest} m away");
            farthest = farthest.max((max - eye).abs().max((min - eye).abs()).length());
        }
        // The drawn ground does reach the view distance.
        assert!(farthest > 500.0, "{farthest}");
    }
}

#[test]
fn shadow_cascades_draw_one_level_coarser() {
    let t = noise();
    let c = camera(t, 0);
    let (main, shadow) = (Lod::new(t, 0), Lod::new(t, 1));
    assert_eq!(shadow.range(1), main.range(0));
    let (mut a, mut b) = (Vec::new(), Vec::new());
    main.select(t, &view(&c, 0), &mut a);
    shadow.select(t, &view(&c, 1), &mut b);
    assert!(a.iter().any(|b| b.level == 0));
    assert!(b.iter().all(|b| b.level >= 1), "{b:?}");
    let drawn: HashSet<Block> = b.iter().copied().collect();
    let g = |v: f32, o: f32| (v - o) / t.spacing;
    let near = block_at(
        &drawn,
        shadow.root(),
        g(c.position.x, t.origin[0]),
        g(c.position.z, t.origin[1]),
    );
    assert_eq!(near.map(|b| b.level), Some(1));
}

#[test]
fn the_finest_level_is_unblended_within_44_cells_and_fully_blended_at_64() {
    let t = noise();
    let lod = Lod::new(t, 0);
    assert_eq!(lod.blend(0, 44.0), 0.0);
    assert!(lod.blend(0, 54.4) > 0.49 && lod.blend(0, 54.4) < 0.51);
    assert_eq!(lod.blend(0, 64.0), 1.0);
    assert_eq!(lod.range(1), 128.0);
    assert_eq!(lod.blend(lod.root(), 1e6), 0.0, "the root never blends");
}

#[test]
fn each_node_bounds_the_heights_of_its_samples() {
    assert_eq!(root_level(32, 32), 0);
    assert_eq!(root_level(96, 96), 1);
    assert_eq!(root_level(128, 128), 2);
    assert_eq!(root_level(64, 8000), 1);
    assert_eq!(root_level(8000, 8000), 7);
    let t = shaped(97, 2.0, |c, r| {
        fractal(c as f32 * 2.0, r as f32 * 2.0, 50.0)
    });
    let q = &t.quadtree;
    assert_eq!(q.levels(), 2);
    assert_eq!(
        (q.nodes(0), q.nodes(1)),
        ((3, 3), (2, 2)),
        "four root blocks"
    );
    for level in 0..q.levels() {
        let (nx, nz) = q.nodes(level);
        let side = block_cells(level);
        for z in 0..nz {
            for x in 0..nx {
                let samples = (z * side..=((z + 1) * side).min(96))
                    .flat_map(|sz| (x * side..=((x + 1) * side).min(96)).map(move |sx| (sx, sz)));
                let hs: Vec<u16> = samples
                    .map(|(sx, sz)| t.grid().unwrap().heights[(sz * 97 + sx) as usize])
                    .collect();
                let want = [*hs.iter().min().unwrap(), *hs.iter().max().unwrap()];
                assert_eq!(
                    q.bounds(level, x, z),
                    Some(want),
                    "level {level} ({x}, {z})"
                );
            }
        }
    }
    assert_eq!(q.bounds(1, 2, 0), None);
    assert_eq!(Terrain::from_bytes(&t.to_bytes()).unwrap(), t);
}
