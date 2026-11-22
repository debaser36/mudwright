//! Color grading with a game's tables, and FSR 1's upscaling.

use mudwright_core::math::Quat;

use super::tests::fill_image;
use super::*;
use crate::scene::Scene;
use crate::sky::{ColorGrading, TimeOfDay};
use crate::testing::{assert_no_gpu_errors, gpu, read_rgba8};
use crate::texture::{Image, TextureFormat, TextureUsage};

fn settings(render_scale: u8) -> GraphicsSettings {
    GraphicsSettings {
        render_scale,
        anti_aliasing: AntiAliasing::Off,
        ..GraphicsSettings::default()
    }
}

/// A grading table that maps each color through `f`, with the levels from `base` down to 1×1
/// in its base part.
fn grading_table(f: impl Fn([f32; 3]) -> [f32; 3], base: u8) -> TextureData {
    let side = GRADING_SIZE;
    let step = |i: u32| i as f32 / (side - 1) as f32;
    let texels = (0..side * side * side)
        .map(|i| {
            let (x, g) = (i % (side * side), i / (side * side));
            let graded = f([step(x % side), step(g), step(x / side)]);
            let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            [byte(graded[0]), byte(graded[1]), byte(graded[2]), 255]
        })
        .collect();
    let top = Image {
        width: side * side,
        height: side,
        texels,
    };
    TextureData {
        format: TextureFormat::Rgba8Srgb,
        width: side * side,
        height: side,
        base,
        levels: top
            .mip_chain(TextureUsage::Ui)
            .into_iter()
            .skip(usize::from(base))
            .map(|l| l.texels.into_iter().flatten().collect())
            .collect(),
    }
}

fn invert(c: [f32; 3]) -> [f32; 3] {
    c.map(|v| 1.0 - v)
}

/// The noon sky with clouds, looking up, so the image holds blues, grays, and whites.
fn sky_scene() -> Scene {
    let mut scene = Scene::new();
    scene.time = TimeOfDay {
        day: 0,
        fraction: 0.45,
    };
    scene.camera.rotation = Quat::from_rotation_x(40f32.to_radians());
    scene.weather.cloud_cover = 0.5;
    scene
}

const SIZE: (u32, u32) = (64, 36);

/// Draws one frame of `scene` with its weather and reads the output texture back.
fn draw(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene) -> Vec<[u8; 4]> {
    let s = settings(100);
    let prepared = scene.prepare(SIZE.0 as f32 / SIZE.1 as f32, &s);
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, SIZE, &s, 0);
    let output = passes.output(0).unwrap().clone();
    read_rgba8(gpu, &output)
}

/// The largest difference of any channel of any pixel between `a` and `expected`.
fn largest_difference(a: &[[u8; 4]], expected: impl Fn(usize, usize) -> f32) -> f32 {
    let mut largest = 0f32;
    for (i, p) in a.iter().enumerate() {
        for (c, &value) in p[..3].iter().enumerate() {
            largest = largest.max((f32::from(value) - expected(i, c)).abs());
        }
    }
    largest
}

// req: ENG-REN-022
#[test]
#[ignore = "device: GPU"]
fn a_game_s_grading_tables_grade_the_next_frame_and_blend() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = sky_scene();
    // Adapts to the sky, then holds that exposure so frames differ only by their grading.
    for _ in 0..50 {
        scene.frame_seconds = 0.2;
        draw(&mut gpu, &mut passes, &mut scene);
    }
    scene.frame_seconds = 0.0;
    passes.fix_exposure(Some(passes.exposure_multiplier()));
    let plain = draw(&mut gpu, &mut passes, &mut scene);
    let channels: std::collections::HashSet<_> = plain.iter().flat_map(|p| &p[..3]).collect();
    assert!(channels.len() > 20, "the sky has many shades");

    let full = grading_table(invert, 0);
    let inverted = scene.add_texture(full.info());
    passes.upload_texture(&mut gpu, inverted, &full);
    let base_only = grading_table(invert, 3);
    let coarse = scene.add_texture(base_only.info());
    passes.upload_texture(&mut gpu, coarse, &base_only);
    let checkerboard = TextureData::placeholder();
    let odd = scene.add_texture(checkerboard.info());
    passes.upload_texture(&mut gpu, odd, &checkerboard);
    let missing = scene.add_texture(full.info());
    let opposite = |i: usize, c: usize| 255.0 - f32::from(plain[i][c]);

    // 8-bit table entries, interpolated after their sRGB decoding, stay within 3 steps.
    let mut grade = |scene: &mut Scene, grading| {
        scene.weather.grading = grading;
        draw(&mut gpu, &mut passes, scene)
    };
    let to = |table, blend| ColorGrading {
        from: None,
        to: Some(table),
        blend,
    };
    let graded = grade(&mut scene, to(inverted, 1.0));
    assert!(largest_difference(&graded, opposite) <= 3.0);
    let from = ColorGrading {
        from: Some(inverted),
        to: None,
        blend: 0.0,
    };
    assert!(largest_difference(&grade(&mut scene, from), opposite) <= 3.0);
    // Halfway between a color and its opposite is mid-gray, whatever the color.
    let half = grade(&mut scene, to(inverted, 0.5));
    assert!(largest_difference(&half, |_, _| 127.5) <= 3.0);
    assert_eq!(grade(&mut scene, ColorGrading::default()), plain);

    // The base part alone grades with its coarser slices: near the table, not exact.
    let rough = grade(&mut scene, to(coarse, 1.0));
    let mean = |pixels: &[[u8; 4]]| {
        let sum: f32 = (0..pixels.len())
            .flat_map(|i| (0..3).map(move |c| (i, c)))
            .map(|(i, c)| (f32::from(pixels[i][c]) - opposite(i, c)).abs())
            .sum();
        sum / (pixels.len() * 3) as f32
    };
    assert!(mean(&rough) < mean(&plain) / 3.0);
    assert!(largest_difference(&rough, opposite) > 3.0);

    // A texture of another shape, and one not uploaded, grade as the neutral table.
    assert_eq!(grade(&mut scene, to(odd, 1.0)), plain);
    assert_eq!(grade(&mut scene, to(missing, 1.0)), plain);
    assert_no_gpu_errors(&gpu);
}

/// Fills the 3D image with dark texels left of column `edge` and bright ones from it, draws
/// it into an output `width` by 32 pixels, and reads back its middle row.
fn edge_row(gpu: &mut Gpu, passes: &mut Passes, width: u32, scale: u8, edge: u32) -> Vec<u8> {
    let output = (width, 32);
    gpu.begin_frame();
    passes.draw(gpu, output, &settings(scale), 1);
    fill_image(
        gpu,
        passes,
        |x, _| {
            if x < edge { [0.02; 3] } else { [0.5; 3] }
        },
    );
    gpu.begin_frame();
    passes.draw(gpu, output, &settings(scale), 0);
    let texture = passes.output(0).unwrap().clone();
    let pixels = read_rgba8(gpu, &texture);
    let row = (width * 16) as usize;
    pixels[row..row + width as usize]
        .iter()
        .map(|p| {
            assert!(p[0] == p[1] && p[1] == p[2], "gray stays gray: {p:?}");
            p[0]
        })
        .collect()
}

// req: ENG-REN-023
#[test]
#[ignore = "device: GPU"]
fn below_full_scale_fsr_1_upscales_edges_sharper_than_bilinear() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    // At 100 %, the post-processed image is the output as it is.
    let full = edge_row(&mut gpu, &mut passes, 256, 100, 128);
    let (dark, bright) = (full[0], full[255]);
    assert!(bright > dark + 100, "{dark} to {bright}");
    for (x, &v) in full.iter().enumerate() {
        assert_eq!(v, if x < 128 { dark } else { bright }, "pixel {x}");
    }
    assert!(passes.targets.as_ref().unwrap().fsr.is_none());

    // At 50 %, the same edge lies between texels 63 and 64 of a 128 wide image.
    let half = edge_row(&mut gpu, &mut passes, 256, 50, 64);
    assert_eq!(passes.stats().image, (128, 16));
    // Away from the edge, flat areas stay flat.
    assert!(half[..120].iter().all(|&v| v == dark), "{:?}", &half[..120]);
    assert!(
        half[136..].iter().all(|&v| v == bright),
        "{:?}",
        &half[136..]
    );
    // Bilinear scaling would rise in steps of a half of the edge's contrast, through a
    // quarter and three quarters of it; EASU's kernel and RCAS's sharpening rise steeper.
    let contrast = f32::from(bright - dark);
    let steepest = half
        .windows(2)
        .map(|w| f32::from(w[1]) - f32::from(w[0]))
        .fold(0f32, f32::max);
    assert!(
        steepest > 0.6 * contrast,
        "steepest rise {steepest} of {contrast}"
    );
    assert_no_gpu_errors(&gpu);
}
