use mudwright_core::math::Vec3;

use crate::bloom::{BLOOM_LEVELS, chain_levels};
use crate::gpu::Gpu;
use crate::opaque::tests::{instance, quad};
use crate::passes::Passes;
use crate::scene::Scene;
use crate::settings::{AntiAliasing, GraphicsSettings};
use crate::taa::gpu_tests::{emissive, luminance};
use crate::testing::{assert_no_gpu_errors, gpu, read_rgba8};

const OUTPUT: (u32, u32) = (640, 360);

/// A black backdrop 10 m ahead with a bright 0.5 m square at its center.
fn bright_square(gpu: &mut Gpu) -> (Passes, Scene) {
    let mut scene = Scene::new();
    let mut passes = Passes::new(gpu);
    passes.fix_exposure(Some(1.0));
    let backdrop = quad(30.0, 30.0);
    let backdrop_mesh = scene.add_mesh(backdrop.info());
    passes.upload_mesh(gpu, backdrop_mesh, &backdrop);
    let black = emissive(&mut scene, 0.0);
    scene.add_instance(instance(backdrop_mesh, Vec3::new(0.0, 0.0, -10.01), black));
    let square = quad(0.5, 0.5);
    let square_mesh = scene.add_mesh(square.info());
    passes.upload_mesh(gpu, square_mesh, &square);
    let bright = emissive(&mut scene, 200.0);
    scene.add_instance(instance(square_mesh, Vec3::new(0.0, 0.0, -10.0), bright));
    (passes, scene)
}

fn draw(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene, bloom: bool) -> Vec<[u8; 4]> {
    let s = GraphicsSettings {
        render_scale: 100,
        anti_aliasing: AntiAliasing::Off,
        ssao: false,
        bloom,
        ..GraphicsSettings::default()
    };
    let mut prepared = scene.prepare(OUTPUT.0 as f32 / OUTPUT.1 as f32, &s);
    prepared.sky.light = None;
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, OUTPUT, &s, 0);
    let image = passes.output(0).unwrap().clone();
    read_rgba8(gpu, &image)
}

/// The luminance of the output pixel `dx` pixels right of the image's center.
fn right_of_center(image: &[[u8; 4]], dx: u32) -> f64 {
    let (w, h) = OUTPUT;
    luminance(image[((h / 2) * w + w / 2 + dx) as usize])
}

#[test]
fn the_chain_halves_down_to_its_level_limit() {
    assert_eq!(chain_levels((1920, 1080)), BLOOM_LEVELS);
    assert_eq!(chain_levels((64, 16)), 4);
    assert_eq!(chain_levels((1, 1)), 1);
}

#[test]
#[ignore = "device: GPU"]
fn bloom_spreads_a_glow_around_a_bright_source() {
    let mut gpu = gpu();
    let (mut passes, mut scene) = bright_square(&mut gpu);
    let off = draw(&mut gpu, &mut passes, &mut scene, false);
    let on = draw(&mut gpu, &mut passes, &mut scene, true);
    // The square is about 17 pixels wide; 30 pixels from the center lies the backdrop.
    assert_eq!(right_of_center(&off, 30), 0.0, "no glow with bloom off");
    let near = right_of_center(&on, 30);
    let far = right_of_center(&on, 120);
    assert!(near > 0.0, "no glow next to the source");
    assert!(
        far < near,
        "the glow fades with distance: {near} near, {far} far"
    );
    assert_no_gpu_errors(&gpu);
}

// req: ENG-REN-009
#[test]
#[ignore = "device: GPU"]
fn toggling_bloom_changes_the_image_within_2_frames() {
    let mut gpu = gpu();
    let (mut passes, mut scene) = bright_square(&mut gpu);
    // The settled images with bloom on and off, and the glow beside the source that bloom adds.
    let mut on = Vec::new();
    let mut off = Vec::new();
    for _ in 0..3 {
        on = draw(&mut gpu, &mut passes, &mut scene, true);
    }
    for _ in 0..3 {
        off = draw(&mut gpu, &mut passes, &mut scene, false);
    }
    let glow = right_of_center(&on, 30);
    assert!(glow >= 0.01, "a glow of {glow} 30 pixels from the source");
    assert_eq!(right_of_center(&off, 30), 0.0, "no glow with bloom off");
    for bloom in [true, false, true, false] {
        let settled = if bloom { &on } else { &off };
        let shown = (0..2).any(|_| draw(&mut gpu, &mut passes, &mut scene, bloom) == *settled);
        assert!(shown, "bloom {bloom} not shown within 2 frames");
    }
    assert_no_gpu_errors(&gpu);
}
