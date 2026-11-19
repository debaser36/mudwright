use mudwright_core::math::{Affine3A, Quat, Vec3};

use crate::gpu::Gpu;
use crate::opaque::tests::{instance, quad};
use crate::passes::Passes;
use crate::scene::Scene;
use crate::settings::AntiAliasing;
use crate::taa::gpu_tests::{BACKGROUND, OUTPUT, draw, emissive, luminance};
use crate::testing::{assert_no_gpu_errors, gpu};

/// The edge's angle from horizontal.
const ANGLE: f32 = 5.0;

/// A white backdrop and a black square whose top edge runs through the view's center, rotated
/// [`ANGLE`] degrees from horizontal.
fn slanted_edge(gpu: &mut Gpu) -> (Passes, Scene) {
    let mut scene = Scene::new();
    let data = quad(30.0, 30.0);
    let mesh = scene.add_mesh(data.info());
    let mut passes = Passes::new(gpu);
    passes.fix_exposure(Some(1.0));
    passes.upload_mesh(gpu, mesh, &data);
    let (white, black) = (emissive(&mut scene, 1.0), emissive(&mut scene, 0.0));
    scene.add_instance(instance(
        mesh,
        Vec3::new(0.0, 0.0, -BACKGROUND - 0.01),
        white,
    ));
    let mut desc = instance(mesh, Vec3::ZERO, black);
    desc.transform = Affine3A::from_rotation_translation(
        Quat::from_rotation_z(ANGLE.to_radians()),
        Vec3::new(0.0, 0.0, -BACKGROUND),
    ) * Affine3A::from_translation(Vec3::new(0.0, -15.0, 0.0));
    scene.add_instance(desc);
    (passes, scene)
}

/// Pixels along the slanted edge whose share of white differs from the edge's exact coverage
/// by more than 25 %, after 16 still frames.
fn edge_errors(aa: AntiAliasing) -> usize {
    let mut gpu = gpu();
    let (mut passes, mut scene) = slanted_edge(&mut gpu);
    let mut image = Vec::new();
    for _ in 0..16 {
        image = draw(&mut gpu, &mut passes, &mut scene, aa, OUTPUT);
    }
    let white_level = luminance(image[0]);
    let (w, h) = (OUTPUT.0 as usize, OUTPUT.1 as usize);
    let slope = ANGLE.to_radians().tan();
    let mut errors = 0;
    for y in 0..h {
        for x in 0..w {
            // The exact share of white: above the edge, which rises to the right on screen.
            let n = 16;
            let mut above = 0;
            for sy in 0..n {
                for sx in 0..n {
                    let px = x as f32 + (sx as f32 + 0.5) / n as f32 - w as f32 / 2.0;
                    let py = y as f32 + (sy as f32 + 0.5) / n as f32 - h as f32 / 2.0;
                    if -py > slope * px {
                        above += 1;
                    }
                }
            }
            let exact = f64::from(above) / f64::from(n * n);
            if exact > 0.0 && exact < 1.0 {
                let shown = luminance(image[y * w + x]) / white_level;
                if (shown - exact).abs() > 0.25 {
                    errors += 1;
                }
            }
        }
    }
    assert_no_gpu_errors(&gpu);
    errors
}

// req: ENG-REN-006
#[test]
#[ignore = "device: GPU"]
fn smaa_and_taa_smooth_a_slanted_edge() {
    let off = edge_errors(AntiAliasing::Off);
    let smaa = edge_errors(AntiAliasing::Smaa);
    let taa = edge_errors(AntiAliasing::Taa);
    assert!(off > 0, "Off shows no aliasing");
    assert!(smaa < off, "SMAA {smaa} pixels, Off {off}");
    assert!(taa < off, "TAA {taa} pixels, Off {off}");
}

// req: ENG-REN-006
#[test]
#[ignore = "device: GPU"]
fn switching_the_mode_changes_the_image_within_2_frames() {
    let mut gpu = gpu();
    let (mut passes, mut scene) = slanted_edge(&mut gpu);
    let mut last = Vec::new();
    for _ in 0..16 {
        last = draw(&mut gpu, &mut passes, &mut scene, AntiAliasing::Off, OUTPUT);
    }
    use AntiAliasing::{Off, Smaa, Taa};
    for (from, to) in [
        (Off, Smaa),
        (Smaa, Taa),
        (Taa, Off),
        (Off, Taa),
        (Taa, Smaa),
        (Smaa, Off),
    ] {
        let changed = (0..2).any(|_| draw(&mut gpu, &mut passes, &mut scene, to, OUTPUT) != last);
        assert!(
            changed,
            "{from:?} to {to:?} left the image unchanged for 2 frames"
        );
        // Let the new mode settle before the next switch.
        for _ in 0..16 {
            last = draw(&mut gpu, &mut passes, &mut scene, to, OUTPUT);
        }
    }
    assert_no_gpu_errors(&gpu);
}
