//! Ground cover's scatter on the GPU: its instances against the CPU's, the cover distance and
//! the draw distance scale, hole cells, minimum weights, the cap, and placement after the camera
//! moves away and back.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use mudwright_core::math::Vec3;
use mudwright_terrain::Terrain;
use mudwright_terrain::cover::{CoverInstance, MAX_INSTANCES, Scatter, scatter};
use mudwright_terrain::source::Cover;
use mudwright_terrain::testkit::{Files, fractal, layer, shaped, weight_pngs, with_weights};

use super::cover::INSTANCE_BYTES;
use crate::gpu::Gpu;
use crate::opaque::tests::settings;
use crate::passes::Passes;
use crate::scene::Scene;
use crate::settings::GraphicsSettings;
use crate::testing::{assert_no_gpu_errors, gpu, read_f32};

const OUTPUT: (u32, u32) = (64, 36);
/// The words of the scatter's state buffer that tests read: the totals, then 64 kinds' ranges.
const STATE_WORDS: usize = 4 + 3 * 64;
/// The density at which the scatter would place about 400,000 instances within 60 m.
const DENSE: f32 = 48.5;

fn grass(density: f32, min_weight: f32) -> Cover {
    Cover {
        mesh: "t/grass".to_owned(),
        density,
        size: (0.8, 1.2),
        min_weight,
    }
}

/// A flat terrain of `cells` × `cells` cells at 1 m spacing, centered on the origin, whose one
/// layer grows grass of `density` per square meter, with a 60 m cover distance.
fn grassy(cells: u32, density: f32) -> Terrain {
    let mut t = shaped(cells + 1, 1.0, |_, _| 0.0);
    t.layers[0].cover.push(grass(density, 0.5));
    t.cover_distance = 60.0;
    t
}

/// The camera 1.7 m above the ground at the grid's center.
fn eye(t: &Terrain) -> Vec3 {
    let (cx, cz) = (t.cells_x() as f32 / 2.0, t.cells_z() as f32 / 2.0);
    let ground = t.ground_height(cx, cz);
    Vec3::new(
        t.origin[0] + cx * t.spacing,
        ground + 1.7,
        t.origin[1] + cz * t.spacing,
    )
}

/// Draws one frame of `scene` with the camera at `position` and a draw distance scale of
/// `draw_distance` percent, and reads back the scatter's instances, kind by kind, and its
/// effective cover distance.
fn scattered(
    gpu: &mut Gpu,
    passes: &mut Passes,
    scene: &mut Scene,
    position: Vec3,
    draw_distance: u8,
) -> Scatter {
    scene.camera.position = position;
    let s = GraphicsSettings {
        draw_distance,
        ..settings()
    };
    let prepared = scene.prepare(OUTPUT.0 as f32 / OUTPUT.1 as f32, &s);
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, OUTPUT, &s, 0);
    let (state, instances) = passes.opaque().terrain().cover.buffers().unwrap();
    let words: Vec<u32> = read_f32(gpu, state, STATE_WORDS)
        .iter()
        .map(|w| w.to_bits())
        .collect();
    let total = words[1] as usize;
    let floats = total * (INSTANCE_BYTES as usize / 4);
    let data: Vec<u32> = read_f32(gpu, instances, floats.max(1))
        .iter()
        .map(|w| w.to_bits())
        .collect();
    let f = |w: u32| f32::from_bits(w);
    Scatter {
        instances: data[..floats]
            .as_chunks::<8>()
            .0
            .iter()
            .map(|i| CoverInstance {
                kind: i[4],
                cell: [i[5], i[6]],
                position: Vec3::new(f(i[0]), f(i[1]), f(i[2])),
                scale: f(i[3]),
                yaw: f(i[7]),
            })
            .collect(),
        distance: f(words[2]),
    }
}

fn keyed(s: &Scatter) -> HashMap<(u32, [u32; 2]), CoverInstance> {
    s.instances.iter().map(|i| ((i.kind, i.cell), *i)).collect()
}

/// Checks the GPU's scatter places the CPU's instances: the same candidates, but for at most
/// one in 10,000 that lies on a boundary within float rounding, at the same place.
fn assert_matches(gpu: &Scatter, cpu: &Scatter) {
    let (g, c) = (keyed(gpu), keyed(cpu));
    assert_eq!(
        g.len(),
        gpu.instances.len(),
        "the GPU writes each candidate once"
    );
    let only: usize = g.keys().filter(|k| !c.contains_key(k)).count()
        + c.keys().filter(|k| !g.contains_key(k)).count();
    assert!(only <= 1 + c.len() / 10_000, "{only} of {} differ", c.len());
    for (k, a) in &g {
        let Some(b) = c.get(k) else { continue };
        assert!(
            a.position.distance(b.position) < 1e-3,
            "{a:?} against {b:?}"
        );
        assert!((a.scale - b.scale).abs() < 1e-5 && (a.yaw - b.yaw).abs() < 1e-5);
    }
    assert!((gpu.distance - cpu.distance).abs() <= 60.0 / 256.0 + 1e-4);
}

// req: ENG-TER-015
#[test]
#[ignore = "device: GPU"]
fn the_gpu_scatters_none_beyond_60_m_at_full_draw_distance_scale_nor_beyond_36_m_at_60_percent() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = Scene::new();
    let t = Arc::new(grassy(256, 4.0));
    scene.terrain = Some(Arc::clone(&t));
    let at = eye(&t);
    for (percent, edge) in [(100, 60.0), (60, 36.0)] {
        let s = scattered(&mut gpu, &mut passes, &mut scene, at, percent);
        assert!(s.instances.len() > 5_000, "{} instances", s.instances.len());
        assert!(s.instances.len() < MAX_INSTANCES as usize);
        assert_eq!(s.distance, edge, "the cap doesn't lower the distance");
        for i in &s.instances {
            let d = i.position.distance(at);
            assert!(d < edge, "an instance {d} m away at {percent} %");
        }
        assert_matches(&s, &scatter(&t, at, edge, MAX_INSTANCES));
    }
    assert_no_gpu_errors(&gpu);
}

// req: ENG-TER-025
#[test]
#[ignore = "device: GPU"]
fn the_gpu_scatters_none_in_an_8_by_8_cell_hole_painted_with_grass() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = Scene::new();
    let mut t = grassy(128, 20.0);
    let hole = |cx: u32, cz: u32| (60..68).contains(&cx) && (60..68).contains(&cz);
    let cells = t.cells_x();
    let mut bits = vec![0u8; (cells * cells).div_ceil(8) as usize];
    for cz in 0..cells {
        for cx in (0..cells).filter(|&cx| hole(cx, cz)) {
            let i = (cz * cells + cx) as usize;
            bits[i / 8] |= 1 << (i % 8);
        }
    }
    t.grid_mut().holes = bits;
    let t = Arc::new(t);
    scene.terrain = Some(Arc::clone(&t));
    let s = scattered(&mut gpu, &mut passes, &mut scene, eye(&t), 100);
    let cell_of = |p: Vec3| {
        (
            ((p.x - t.origin[0]) / t.spacing).floor() as u32,
            ((p.z - t.origin[1]) / t.spacing).floor() as u32,
        )
    };
    let (mut inside, mut around) = (0, 0);
    for i in &s.instances {
        let (cx, cz) = cell_of(i.position);
        if hole(cx, cz) {
            inside += 1;
        } else if (56..72).contains(&cx) && (56..72).contains(&cz) {
            around += 1;
        }
    }
    assert_eq!(inside, 0, "instances in the hole");
    assert!(around > 2000, "grass grows around the hole: {around}");
    assert_no_gpu_errors(&gpu);
}

// req: ENG-TER-026
#[test]
#[ignore = "device: GPU"]
fn the_gpu_scatters_no_grass_of_minimum_weight_0_5_on_a_patch_painted_at_0_4() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = Scene::new();
    for (min_weight, grows) in [(0.5, false), (0.3, true)] {
        let mut files = Files::flat(129);
        files.mesh("t/grass", 50);
        let top = with_weights(&mut files, weight_pngs(65, 1, |_, _| vec![102, 153]));
        let cover =
            format!("[[layer.cover]]\nmesh = \"t/grass\"\ndensity = 4\nmin_weight = {min_weight}");
        let text = format!(
            "heightmap = \"t/height\"\nheight_range = [-20.0, 380.0]\n{top}\n{}{}",
            layer(0, &cover),
            layer(1, "")
        );
        let t = Arc::new(files.cook(&text).unwrap().terrain);
        scene.terrain = Some(Arc::clone(&t));
        let s = scattered(&mut gpu, &mut passes, &mut scene, eye(&t), 100);
        let grass = s.instances.iter().filter(|i| i.kind == 0).count();
        if grows {
            assert!(grass > 10_000, "at a minimum of 0.3: {grass}");
        } else {
            assert_eq!(grass, 0, "at a minimum of 0.5");
        }
    }
    assert_no_gpu_errors(&gpu);
}

// req: ENG-TER-032
#[test]
#[ignore = "device: GPU"]
fn the_gpu_scatters_at_most_200_000_of_400_000_instances_keeping_those_within_20_m() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = Scene::new();
    let t = Arc::new(grassy(256, DENSE));
    scene.terrain = Some(Arc::clone(&t));
    let at = eye(&t);
    let uncapped = scatter(&t, at, 60.0, u32::MAX);
    let all = uncapped.instances.len();
    assert!((390_000..=410_000).contains(&all), "uncapped: {all}");
    let s = scattered(&mut gpu, &mut passes, &mut scene, at, 100);
    let n = s.instances.len();
    assert!((190_000..=200_000).contains(&n), "{n} instances");
    assert!(s.distance < 60.0, "the effective distance drops");
    let kept: HashSet<(u32, [u32; 2])> = s.instances.iter().map(|i| (i.kind, i.cell)).collect();
    let mut near = 0;
    for i in &uncapped.instances {
        if i.position.distance(at) < 20.0 {
            near += 1;
            assert!(kept.contains(&(i.kind, i.cell)), "{i:?} dropped");
        }
    }
    assert!(near > 50_000);
    for i in &s.instances {
        let d = i.position.distance(at);
        assert!(d < s.distance, "{d} m beyond {} m", s.distance);
    }
    assert_matches(&s, &scatter(&t, at, 60.0, MAX_INSTANCES));
    assert_no_gpu_errors(&gpu);
}

// req: ENG-TER-014
#[test]
#[ignore = "device: GPU"]
fn the_gpu_scatter_at_a_pose_is_the_same_after_the_camera_moves_500_m_away_and_back() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = Scene::new();
    let mut t = shaped(257, 1.0, |c, r| fractal(c as f32, r as f32, 10.0));
    t.layers[0].cover.extend([grass(6.0, 0.5), grass(0.5, 0.5)]);
    let t = Arc::new(t);
    scene.terrain = Some(Arc::clone(&t));
    let at = eye(&t);
    let sorted = |mut s: Scatter| {
        s.instances.sort_by_key(|i| (i.kind, i.cell));
        s
    };
    let first = sorted(scattered(&mut gpu, &mut passes, &mut scene, at, 100));
    assert!(first.instances.len() > 50_000);
    let far = at + Vec3::new(500.0, 0.0, 0.0);
    let away = scattered(&mut gpu, &mut passes, &mut scene, far, 100);
    assert!(
        away.instances.is_empty(),
        "nothing grows 500 m away, beyond the grid"
    );
    let back = sorted(scattered(&mut gpu, &mut passes, &mut scene, at, 100));
    assert_eq!(first, back);
    assert_matches(&first, &scatter(&t, at, 60.0, MAX_INSTANCES));
    assert_no_gpu_errors(&gpu);
}
