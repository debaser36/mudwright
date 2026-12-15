//! The terrain's material layers drawn on the GPU: the shading path by distance, layer 0 where
//! no weight is painted, and a layer whose texture failed.

use std::sync::Arc;

use mudwright_core::math::Vec3;
use mudwright_terrain::testkit::{
    Files, painted, rgba8, shaped, source, weight_pngs, with_weights,
};
use mudwright_terrain::{Terrain, source::MAX_LAYERS};

use crate::gpu::Gpu;
use crate::passes::Passes;
use crate::residency::{TextureHandle, TextureInfo};
use crate::scene::Scene;
use crate::terrain::gpu_tests::{Frame, OUTPUT, draw, look_down, noon};
use crate::terrain::{TerrainLayerTextures, TerrainTextures, TerrainView};
use crate::testing::{assert_no_gpu_errors, gpu};
use crate::texture::{TextureUsage, cook_texture};

/// A cooked 16 × 16 texture of one texel value, registered and uploaded.
fn texture(
    gpu: &mut Gpu,
    passes: &mut Passes,
    scene: &mut Scene,
    texel: [u8; 4],
    usage: TextureUsage,
) -> TextureHandle {
    let (data, _, _) = cook_texture(&rgba8(16, 16, |_, _| texel), usage, 16).unwrap();
    let h = scene.add_texture(data.info());
    passes.upload_texture(gpu, h, &data);
    h
}

/// Layer n's base color: a color of its own for each of the 16 layers.
fn layer_color(n: usize) -> [u8; 4] {
    let n = n as u8;
    [40 + 13 * n, 220 - 11 * n, 60 + (n % 4) * 50, 255]
}

/// Textures for all 16 layers, each with its own base color, and a shared flat normal and
/// rough dielectric `orm`.
fn layer_textures(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene) -> TerrainTextures {
    let normal = texture(
        gpu,
        passes,
        scene,
        [128, 128, 255, 255],
        TextureUsage::Normal,
    );
    let orm = texture(gpu, passes, scene, [255, 200, 0, 255], TextureUsage::Data);
    let layers = (0..MAX_LAYERS)
        .map(|n| TerrainLayerTextures {
            base_color: texture(gpu, passes, scene, layer_color(n), TextureUsage::Color),
            normal,
            orm,
        })
        .collect();
    TerrainTextures {
        layers,
        color_map: None,
    }
}

/// A 33-sample flat test terrain with 16 layers, cooked from `top`.
fn cooked(files: &Files, top: &str) -> Terrain {
    files.cook(&source(top, MAX_LAYERS)).unwrap().terrain
}

/// The frame of `terrain` lit by the noon sun, seen from 25 m above its center.
fn noon_frame(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene, terrain: Terrain) -> Frame {
    let ground = terrain.sample_height(0, 0).unwrap();
    scene.terrain = Some(Arc::new(terrain));
    look_down(scene, Vec3::new(0.0, ground + 25.0, 0.0));
    draw(gpu, passes, scene, true, OUTPUT)
}

fn same(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter()
        .zip(b)
        .all(|(x, y)| (x - y).abs() <= 1e-3 * x.abs().max(y.abs()).max(1e-3))
}

// req: ENG-TER-013
#[test]
#[ignore = "device: GPU"]
fn the_shading_path_view_shows_layers_within_150_m_and_the_color_map_beyond_120_m() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let terrain = shaped(1025, 1.0, |_, _| 0.0);
    assert_eq!(terrain.far_shading_distance, 150.0);
    let ground = terrain.sample_height(0, 0).unwrap();
    let mut scene = Scene::new();
    scene.terrain = Some(Arc::new(terrain));
    scene.terrain_view = TerrainView::ShadingPath;
    // From 100 m up, the ground in view lies from 100 m to about 155 m away.
    let eye = Vec3::new(0.0, ground + 100.0, 0.0);
    look_down(&mut scene, eye);
    let frame = draw(&mut gpu, &mut passes, &mut scene, false, OUTPUT);
    // The distance a pixel's center has from its neighbors' is below 0.4 m.
    let margin = 0.5;
    let (mut layers, mut both, mut map) = (0, 0, 0);
    for py in 0..frame.size.1 {
        for px in 0..frame.size.0 {
            let i = (py * frame.size.0 + px) as usize;
            let [r, g, b] = frame.image[i];
            let d = (frame.surface(px, py) - eye).length();
            assert!(g.abs() < 1e-3, "{d} m away shows {:?}", frame.image[i]);
            if r > 1e-3 {
                assert!(d < 150.0 + margin, "{d} m away shows layer shading: {r}");
            }
            if b > 1e-3 {
                assert!(
                    d > 120.0 - margin,
                    "{d} m away shows color map shading: {b}"
                );
            }
            if d < 120.0 - margin {
                assert!((r - 1.0).abs() < 1e-3, "{d} m away shows layers at {r}");
                layers += 1;
            } else if d > 150.0 + margin {
                assert!(
                    (b - 1.0).abs() < 1e-3,
                    "{d} m away shows the color map at {b}"
                );
                map += 1;
            } else if d > 125.0 && d < 145.0 {
                assert!(r > 0.0 && b > 0.0, "{d} m away doesn't blend: {r} and {b}");
                both += 1;
            }
        }
    }
    assert!(
        layers > 100 && both > 100 && map > 100,
        "{layers} pixels of layers, {both} blended, {map} of the color map"
    );
    assert_no_gpu_errors(&gpu);
}

// req: ENG-TER-030
#[test]
#[ignore = "device: GPU"]
fn unpainted_and_zero_weight_ground_shades_as_ground_painted_with_layer_0() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = Scene::new();
    scene.terrain_textures = layer_textures(&mut gpu, &mut passes, &mut scene);
    noon(&mut scene);

    let unpainted = cooked(&Files::flat(33), "");
    assert!(!unpainted.has_weights());
    let mut files = Files::flat(33);
    let top = with_weights(&mut files, weight_pngs(17, 4, |_, _| vec![0; 16]));
    let zero = cooked(&files, &top);
    let layer_0 = painted(|_, _| 0);
    let layer_1 = painted(|_, _| 1);

    let reference = noon_frame(&mut gpu, &mut passes, &mut scene, layer_0);
    let ground = reference.depth.iter().filter(|d| **d > 0.0).count();
    assert!(ground > 1000, "{ground} pixels show the ground");
    let reference = reference.image;
    for (name, terrain) in [("unpainted", unpainted), ("zero weight", zero)] {
        let image = noon_frame(&mut gpu, &mut passes, &mut scene, terrain).image;
        for (i, (a, b)) in image.iter().zip(&reference).enumerate() {
            assert!(
                same(*a, *b),
                "pixel {i} of the {name} patch is {a:?}, of layer 0's {b:?}"
            );
        }
    }
    let other = noon_frame(&mut gpu, &mut passes, &mut scene, layer_1).image;
    let differ = other
        .iter()
        .zip(&reference)
        .filter(|(a, b)| !same(**a, **b))
        .count();
    assert!(
        differ >= ground,
        "layer 1 changes only {differ} of {ground} pixels"
    );
    assert_no_gpu_errors(&gpu);
}

// req: ENG-TER-020
#[test]
#[ignore = "device: GPU"]
fn a_layer_whose_base_color_failed_shows_the_checkerboard_on_its_ground() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = Scene::new();
    let mut textures = layer_textures(&mut gpu, &mut passes, &mut scene);
    // Layer 1's base color is known but never arrives, as a texture that failed to load.
    textures.layers[1].base_color = scene.add_texture(TextureInfo::from_size(16, 16, 32));
    scene.terrain_textures = textures;
    noon(&mut scene);
    // Weight points 0 to 7 along X, from -16 m to -2 m, are layer 0; the rest, from 0 m on, are
    // layer 1. Layer 1 tiles every 16 m, so a square of the checkerboard is 2 m, about 12
    // pixels from 25 m up: at the 1 m default it would be a fraction of a pixel, sampled from a
    // mip level where its squares blend, and the black ones show nowhere on some CPUs.
    let mut terrain = painted(|x, _| if x < 8 { 0 } else { 1 });
    terrain.layers[1].tiling = 16.0;
    let ground = terrain.sample_height(0, 0).unwrap();
    scene.terrain = Some(Arc::new(terrain));
    let eye = Vec3::new(0.0, ground + 25.0, 0.0);
    look_down(&mut scene, eye);
    let frame = draw(&mut gpu, &mut passes, &mut scene, true, OUTPUT);
    // The black squares reflect a little of the sun and sky, in a hue that differs between
    // CPUs under lavapipe, or nothing at all: a dark square is a quarter of the magenta
    // squares' brightness or less, whatever its hue.
    let magenta = |c: [f32; 3]| c[1] < 0.5 * c[0] && c[1] < 0.5 * c[2];
    let bright = |c: [f32; 3]| c[0].max(c[1]).max(c[2]);
    let green = |c: [f32; 3]| c[1] > c[0] && c[1] > c[2];
    let (mut layer_1, mut plain) = (Vec::new(), 0);
    for (i, p) in frame.on_plane(eye, ground) {
        let c = frame.image[i];
        if p.x > 0.5 && p.x < 15.5 && p.z.abs() < 14.0 {
            layer_1.push(c);
        } else if p.x < -2.5 && p.x > -15.5 && p.z.abs() < 14.0 {
            plain += 1;
            assert!(green(c), "layer 0's ground at {p} shows {c:?}");
        }
    }
    let lit = layer_1
        .iter()
        .filter(|c| magenta(**c))
        .map(|c| bright(*c))
        .fold(0.0, f32::max);
    let squares = layer_1.iter().filter(|c| magenta(**c)).count();
    let dark = layer_1
        .iter()
        .filter(|c| !magenta(**c) && bright(**c) <= 0.25 * lit)
        .count();
    let others: Vec<_> = layer_1
        .iter()
        .filter(|c| !magenta(**c))
        .step_by(500)
        .take(8)
        .collect();
    assert!(
        squares > 100 && dark > 100 && plain > 100,
        "{squares} magenta (up to {lit}) and {dark} dark pixels on layer 1, {plain} on layer 0; \
         others there: {others:?}"
    );
    assert_no_gpu_errors(&gpu);
}

/// The weight points and hole cells around the center of the 33-sample test terrain, whose
/// weight point (8, 8) and the corner of cells (15, 15) and (16, 16) lie at the origin.
#[cfg(feature = "editor")]
const STROKE_POINTS: std::ops::Range<u32> = 6..12;
#[cfg(feature = "editor")]
const STROKE_CELLS: std::ops::Range<u32> = 14..18;

// req: ENG-EDIT-037
#[cfg(feature = "editor")]
#[test]
#[ignore = "device: GPU"]
fn paint_and_hole_strokes_draw_in_the_next_frame_as_their_recooked_terrain_does() {
    use mudwright_terrain::testkit::gray8;
    use mudwright_terrain::{HolePatch, WeightPatch, WeightPoint};

    use crate::terrain::TerrainPatch;

    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = Scene::new();
    scene.terrain_textures = layer_textures(&mut gpu, &mut passes, &mut scene);
    noon(&mut scene);
    let at = |f: &Frame, x: u32, y: u32| (y * f.size.0 + x) as usize;
    let in_stroke = |x: u32, z: u32| STROKE_POINTS.contains(&x) && STROKE_POINTS.contains(&z);
    let in_hole = |x: u32, z: u32| STROKE_CELLS.contains(&x) && STROKE_CELLS.contains(&z);
    let mut w = [0; 16];
    w[2] = 255;
    let side = STROKE_POINTS.end - STROKE_POINTS.start;
    let paint = TerrainPatch::Weights(Arc::new(WeightPatch {
        x: STROKE_POINTS.start,
        z: STROKE_POINTS.start,
        width: side,
        depth: side,
        points: vec![WeightPoint::of_layer_weights(&w, MAX_LAYERS); (side * side) as usize],
    }));
    let side = STROKE_CELLS.end - STROKE_CELLS.start;
    let hole = TerrainPatch::Holes(Arc::new(HolePatch {
        x: STROKE_CELLS.start,
        z: STROKE_CELLS.start,
        width: side,
        depth: side,
        holes: vec![true; (side * side) as usize],
    }));
    // The terrain as cooked after the strokes: weight images and a hole mask holding them.
    let recooked = |holes: bool| {
        let mut files = Files::flat(33);
        let mut top = with_weights(
            &mut files,
            weight_pngs(17, 4, |x, z| {
                let mut w = vec![0; 16];
                if in_stroke(x, z) {
                    w[2] = 255;
                }
                w
            }),
        );
        if holes {
            files.png(
                "t/holes",
                gray8(33, 33, |x, z| if in_hole(x, z) { 255 } else { 0 }),
            );
            top.push_str("\nhole_mask = \"t/holes\"");
        }
        cooked(&files, &top)
    };
    let unpainted = || {
        let t = cooked(&Files::flat(33), "");
        assert!(!t.has_weights() && !t.has_holes());
        t
    };

    // Layer 2's look at the center, on a terrain painted with it everywhere.
    let layer_2 = noon_frame(&mut gpu, &mut passes, &mut scene, painted(|_, _| 2));
    let (cx, cy) = (OUTPUT.0 / 2, OUTPUT.1 / 2);
    let (c, corner) = (at(&layer_2, cx, cy), at(&layer_2, cx / 2, cy / 2));
    let want = layer_2.image[c];

    // A paint stroke on a terrain without weight images shows in the next frame, and the
    // ground away from it stays layer 0 alone.
    let before = noon_frame(&mut gpu, &mut passes, &mut scene, unpainted());
    assert!(before.depth[c] > 0.0 && before.depth[corner] > 0.0);
    assert!(!same(before.image[c], want));
    scene.terrain_patches.push(paint.clone());
    let previewed = draw(&mut gpu, &mut passes, &mut scene, true, OUTPUT);
    assert!(
        same(previewed.image[c], want),
        "the stroke's center is {:?}, layer 2 is {want:?}",
        previewed.image[c]
    );
    assert!(same(previewed.image[corner], before.image[corner]));
    // Its re-cook draws the center as the preview did.
    scene.terrain_patches.clear();
    let after = noon_frame(&mut gpu, &mut passes, &mut scene, recooked(false));
    assert!(same(after.image[c], previewed.image[c]));

    // A hole stroke there, on a terrain without a hole mask, draws no terrain at the center
    // in the next frame, and its re-cook neither.
    noon_frame(&mut gpu, &mut passes, &mut scene, unpainted());
    scene.terrain_patches.push(paint);
    draw(&mut gpu, &mut passes, &mut scene, true, OUTPUT);
    scene.terrain_patches.push(hole);
    let previewed = draw(&mut gpu, &mut passes, &mut scene, true, OUTPUT);
    assert_eq!(previewed.depth[c], 0.0, "the hole's center shows terrain");
    assert!(previewed.depth[corner] > 0.0);
    scene.terrain_patches.clear();
    let after = noon_frame(&mut gpu, &mut passes, &mut scene, recooked(true));
    assert_eq!(after.depth[c], 0.0);
    assert!(same(after.image[c], previewed.image[c]));
    assert_no_gpu_errors(&gpu);
}
