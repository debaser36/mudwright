//! The terrain's chunked upload (ENG-TER, Uploads): the hole mask's packing, the textures a
//! capped upload fills, and nothing drawn before they are complete.

use std::sync::Arc;

use mudwright_core::math::Vec3;
use mudwright_terrain::testkit::shaped;
use mudwright_terrain::{Terrain, WeightPoint, WeightResolution};

use super::upload::hole_word;
use super::{GpuTerrain, TERRAIN_UPLOAD_CAP_OTHER};
use crate::gpu::Gpu;
use crate::opaque::tests::settings;
use crate::passes::Passes;
use crate::scene::Scene;
use crate::testing::{assert_no_gpu_errors, gpu, read_texels};

const OUTPUT: (u32, u32) = (64, 36);

/// A flat terrain of `samples` × `samples` at 1 m, with a scattered hole mask and varied
/// weight points at half resolution.
fn painted(samples: u32) -> Terrain {
    let mut t = shaped(samples, 1.0, |c, r| (c % 7) as f32 - (r % 5) as f32);
    let cells = t.cells_x() * t.cells_z();
    let hole = |i: u32| mudwright_terrain::cover::hash(i).is_multiple_of(5);
    let mut bits = vec![0u8; cells.div_ceil(8) as usize];
    for i in (0..cells).filter(|&i| hole(i)) {
        bits[(i / 8) as usize] |= 1 << (i % 8);
    }
    t.weight_resolution = WeightResolution::Half;
    let (px, pz) = t.weight_points();
    t.grid_mut().holes = bits;
    t.grid_mut().weights = (0..px * pz)
        .map(|i| {
            let n = (i % 16) as u8;
            WeightPoint::new([n, 15 - n, 1, 2], [(i % 200) as u8, 30, 25])
        })
        .collect();
    t
}

/// The bytes the four textures should hold: heights, hole words, weights, third weights.
fn expected(t: &Terrain) -> [Vec<u8>; 4] {
    let g = t.grid().unwrap();
    let heights = g.heights.iter().flat_map(|h| h.to_le_bytes()).collect();
    let words = t.cells_x().div_ceil(32);
    let mut packed = vec![0u32; (words * t.cells_z()) as usize];
    for z in 0..t.cells_z() {
        for x in 0..t.cells_x() {
            if t.is_hole(x, z) {
                packed[(z * words + x / 32) as usize] |= 1 << (x % 32);
            }
        }
    }
    let holes = packed.iter().flat_map(|w| w.to_le_bytes()).collect();
    let weights = g.weights.iter().flat_map(|p| &p.0[..4]).copied().collect();
    let third = g.weights.iter().map(|p| p.0[4]).collect();
    [heights, holes, weights, third]
}

fn read_back(gpu: &mut Gpu, g: &GpuTerrain) -> [Vec<u8>; 4] {
    [
        read_texels(gpu, &g.heights.texture, 2),
        read_texels(gpu, &g.holes.texture, 4),
        read_texels(gpu, &g.weights.texture, 4),
        read_texels(gpu, &g.third.texture, 1),
    ]
}

// req: ENG-TER-031
#[test]
fn hole_words_pack_32_cells_along_x_from_the_cooked_bits() {
    // Two words per row of 64 cells.
    let t = painted(65);
    let words = t.cells_x().div_ceil(32);
    for z in 0..t.cells_z() {
        for k in 0..words {
            let mut word = 0u32;
            for x in (32 * k..(32 * k + 32).min(t.cells_x())).filter(|&x| t.is_hole(x, z)) {
                word |= 1 << (x - 32 * k);
            }
            assert_eq!(
                hole_word(&t, &t.grid().unwrap(), z, k),
                word,
                "row {z}, word {k}"
            );
        }
    }
}

// req: ENG-TER-031
#[test]
#[ignore = "device: GPU"]
fn a_capped_upload_fills_the_terrains_textures_in_whole_rows_within_its_cap_per_frame() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let terrain = Arc::new(painted(129));
    let mut scene = Scene::new();
    scene.terrain = Some(Arc::clone(&terrain));
    scene.terrain_upload_cap = 3_000;
    let want = expected(&terrain);
    let total: usize = want.iter().map(Vec::len).sum();
    let mut log = Vec::new();
    while passes.uploaded_terrain().upgrade().is_none() {
        assert!(log.len() < 100, "the upload never ends");
        gpu.begin_frame();
        passes.upload_terrain(&mut gpu, &scene);
        // A frame's second upload step writes nothing more.
        let written = passes.terrain_upload_bytes();
        passes.upload_terrain(&mut gpu, &scene);
        assert_eq!(passes.terrain_upload_bytes(), written);
        log.push(written);
        passes.draw(&mut gpu, OUTPUT, &settings(), 0);
    }
    assert!(log.iter().all(|&b| b <= 3_000), "{log:?}");
    assert_eq!(log.iter().sum::<u64>(), total as u64);
    let got = read_back(
        &mut gpu,
        passes.opaque().terrain().terrain.as_ref().unwrap(),
    );
    for (n, (got, want)) in got.iter().zip(&want).enumerate() {
        assert!(got == want, "texture {n} differs from the cooked data");
    }
    // Every frame but the last fills its cap to within a row.
    let row = u64::from((terrain.width * 2).max(terrain.weight_points().0 * 4));
    let (_, full) = log.split_last().unwrap();
    assert!(full.iter().all(|&b| b > 3_000 - row), "{log:?}");
    assert_no_gpu_errors(&gpu);
}

/// Draws a frame of the world from 10 m above the origin, looking ahead and down.
fn draw(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene) -> u64 {
    scene.camera.position = Vec3::new(0.0, 10.0, 0.0);
    scene.camera.rotation = mudwright_core::math::Quat::from_rotation_x(-0.4);
    let prepared = scene.prepare(OUTPUT.0 as f32 / OUTPUT.1 as f32, &settings());
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, OUTPUT, &settings(), 0);
    passes.terrain_upload_bytes()
}

// req: ENG-TER-031
#[test]
#[ignore = "device: GPU"]
fn in_play_a_terrain_uploads_4_mb_per_frame_and_draws_once_complete() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = Scene::new();
    scene.terrain_upload_cap = TERRAIN_UPLOAD_CAP_OTHER;
    // 1,601 × 1,601 samples: 5.1 MB of heights, which take two frames.
    let first = Arc::new(shaped(1601, 1.0, |_, _| 0.0));
    scene.terrain = Some(Arc::clone(&first));
    let mut log = Vec::new();
    let mut drawn = Vec::new();
    for _ in 0..3 {
        log.push(draw(&mut gpu, &mut passes, &mut scene));
        drawn.push(!passes.opaque().terrain().drawn().0.is_empty());
    }
    assert!(
        log.iter().all(|&b| b <= TERRAIN_UPLOAD_CAP_OTHER),
        "{log:?}"
    );
    assert_eq!(drawn, [false, true, true], "{log:?}");
    assert!(log[0] > 3_990_000 && log[1] > 0 && log[2] == 0, "{log:?}");

    // Another terrain replaces it: the first one's GPU data is released once the frames in
    // flight are done with it, and nothing is drawn until the new one is complete.
    let released = gpu.pending_releases();
    let second = Arc::new(shaped(1601, 1.0, |c, _| c as f32 * 0.01));
    scene.terrain = Some(Arc::clone(&second));
    assert!(draw(&mut gpu, &mut passes, &mut scene) <= TERRAIN_UPLOAD_CAP_OTHER);
    assert!(gpu.pending_releases() > released);
    assert!(passes.opaque().terrain().drawn().0.is_empty());
    assert!(passes.uploaded_terrain().upgrade().is_none());
    draw(&mut gpu, &mut passes, &mut scene);
    assert!(!passes.opaque().terrain().drawn().0.is_empty());
    let uploaded = passes.uploaded_terrain().upgrade().unwrap();
    assert!(Arc::ptr_eq(&uploaded, &second));
    assert_no_gpu_errors(&gpu);
}

// req: ENG-TER-021, ENG-TER-031
#[test]
#[ignore = "device: GPU"]
fn in_a_hot_reload_the_drawn_terrain_stays_until_the_scene_names_the_new_one() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = Scene::new();
    scene.terrain_upload_cap = TERRAIN_UPLOAD_CAP_OTHER;
    let old = Arc::new(shaped(1601, 1.0, |_, _| 0.0));
    scene.terrain = Some(Arc::clone(&old));
    while passes.uploaded_terrain().upgrade().is_none() {
        draw(&mut gpu, &mut passes, &mut scene);
    }
    let drawn = |passes: &Passes| !passes.opaque().terrain().drawn().0.is_empty();
    let is = |w: std::sync::Weak<Terrain>, t: &Arc<Terrain>| {
        w.upgrade().is_some_and(|w| Arc::ptr_eq(&w, t))
    };

    // The edited terrain uploads at the cap while the old one is drawn.
    let new = Arc::new(shaped(1601, 1.0, |c, _| c as f32 * 0.01));
    scene.next_terrain = Some(Arc::clone(&new));
    let mut log = Vec::new();
    while !is(passes.uploaded_next_terrain(), &new) {
        assert!(log.len() < 10, "the upload never ends: {log:?}");
        log.push(draw(&mut gpu, &mut passes, &mut scene));
        assert!(drawn(&passes), "nothing drawn during the reload");
        assert!(is(passes.uploaded_terrain(), &old));
    }
    assert!(
        log.iter().all(|&b| b <= TERRAIN_UPLOAD_CAP_OTHER),
        "{log:?}"
    );
    assert_eq!(log.len(), 2, "{log:?}");
    // Complete, it waits for the scene to name it: no more bytes, the old one still drawn.
    assert_eq!(draw(&mut gpu, &mut passes, &mut scene), 0);
    assert!(is(passes.uploaded_terrain(), &old));

    // The swap: the frame whose scene names it draws it, and the old data is released once the
    // frames in flight are done with it.
    let released = gpu.pending_releases();
    scene.terrain = Some(Arc::clone(&new));
    scene.next_terrain = None;
    assert_eq!(draw(&mut gpu, &mut passes, &mut scene), 0);
    assert!(drawn(&passes));
    assert!(is(passes.uploaded_terrain(), &new));
    assert!(passes.uploaded_next_terrain().upgrade().is_none());
    assert!(gpu.pending_releases() > released);

    // A reload replaced by a newer one before it completes starts over with the newer one.
    let newer = Arc::new(shaped(1601, 1.0, |_, r| r as f32 * 0.01));
    let newest = Arc::new(shaped(1601, 1.0, |c, r| (c + r) as f32 * 0.01));
    scene.next_terrain = Some(Arc::clone(&newer));
    draw(&mut gpu, &mut passes, &mut scene);
    scene.next_terrain = Some(Arc::clone(&newest));
    let mut frames = 0;
    while !is(passes.uploaded_next_terrain(), &newest) {
        assert!(frames < 10);
        draw(&mut gpu, &mut passes, &mut scene);
        frames += 1;
    }
    assert_eq!(frames, 2);
    assert!(is(passes.uploaded_terrain(), &new));
    assert_no_gpu_errors(&gpu);
}

#[cfg(feature = "editor")]
#[test]
#[ignore = "device: GPU"]
fn a_terrain_patch_reaches_the_drawn_heights_in_the_next_frame() {
    use mudwright_terrain::HeightPatch;
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = Scene::new();
    let t = Arc::new(shaped(65, 1.0, |c, r| (c + r) as f32 * 0.01));
    scene.terrain = Some(Arc::clone(&t));
    while passes.uploaded_terrain().upgrade().is_none() {
        draw(&mut gpu, &mut passes, &mut scene);
    }
    let mut heights = t.grid().unwrap().heights.clone();
    let patch = HeightPatch {
        x: 30,
        z: 20,
        width: 5,
        depth: 3,
        heights: (0..15).map(|i| 60_000 + i).collect(),
    };
    patch.apply(&mut heights, t.width);
    scene
        .terrain_patches
        .push(crate::terrain::TerrainPatch::Heights(Arc::new(patch)));
    draw(&mut gpu, &mut passes, &mut scene);
    let g = passes.opaque().terrain().terrain.as_ref().unwrap();
    let drawn = read_texels(&mut gpu, &g.heights.texture, 2);
    let want: Vec<u8> = heights.iter().flat_map(|h| h.to_le_bytes()).collect();
    assert!(drawn == want, "the drawn heights aren't the patched ones");
    assert_no_gpu_errors(&gpu);
}
