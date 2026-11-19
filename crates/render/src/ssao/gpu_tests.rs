use mudwright_core::math::{Affine3A, Quat, Vec3, Vec4};

use crate::gpu::Gpu;
use crate::material::Material;
use crate::opaque::tests::{instance, quad};
use crate::passes::Passes;
use crate::scene::Scene;
use crate::settings::{AntiAliasing, GraphicsSettings};
use crate::testing::{assert_no_gpu_errors, gpu, read_rgba8, read_texels};

const OUTPUT: (u32, u32) = (640, 360);

/// The screen row of the crease where the floor meets the wall: the camera at the origin looks
/// down -Z with a 60° field of view, and the crease runs 1 m below it, 5 m away.
const CREASE_ROW: f32 = 180.0 * (1.0 + 1.0 / (5.0 * 0.577_350_3));

/// A grey wall 5 m ahead and a grey floor 1 m below the camera, under the noon sun.
fn corner(gpu: &mut Gpu) -> (Passes, Scene) {
    let mut scene = Scene::new();
    scene.time.fraction = 0.5;
    let mut passes = Passes::new(gpu);
    passes.fix_exposure(Some(1.0 / 30_000.0));
    let grey = scene.add_material(Material {
        base_color: Vec4::new(0.5, 0.5, 0.5, 1.0),
        metallic: 0.0,
        ..Material::default()
    });
    let wall = quad(20.0, 10.0);
    let wall_mesh = scene.add_mesh(wall.info());
    passes.upload_mesh(gpu, wall_mesh, &wall);
    scene.add_instance(instance(wall_mesh, Vec3::new(0.0, 4.0, -5.0), grey));
    let floor = quad(20.0, 20.0);
    let floor_mesh = scene.add_mesh(floor.info());
    passes.upload_mesh(gpu, floor_mesh, &floor);
    let mut desc = instance(floor_mesh, Vec3::ZERO, grey);
    desc.transform = Affine3A::from_rotation_translation(
        Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
        Vec3::new(0.0, -1.0, -5.0),
    );
    scene.add_instance(desc);
    (passes, scene)
}

fn settings(ssao: bool) -> GraphicsSettings {
    GraphicsSettings {
        render_scale: 100,
        anti_aliasing: AntiAliasing::Off,
        ssao,
        bloom: false,
        ..GraphicsSettings::default()
    }
}

/// Draws a frame and returns the output image.
fn draw(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene, ssao: bool) -> Vec<[u8; 4]> {
    let s = settings(ssao);
    let prepared = scene.prepare(OUTPUT.0 as f32 / OUTPUT.1 as f32, &s);
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, OUTPUT, &s, 0);
    let image = passes.output(0).unwrap().clone();
    read_rgba8(gpu, &image)
}

/// The mean occlusion factor over rows `rows` of the middle half of the image, from the last
/// frame drawn.
fn mean_ao(gpu: &mut Gpu, passes: &Passes, rows: std::ops::Range<usize>) -> f64 {
    let ao = passes.ambient_occlusion().unwrap().clone();
    let texels = read_texels(gpu, &ao, 1);
    let w = OUTPUT.0 as usize;
    let mut sum = 0.0;
    let mut n = 0.0;
    for y in rows {
        for x in w / 4..3 * w / 4 {
            sum += f64::from(texels[y * w + x]) / 255.0;
            n += 1.0;
        }
    }
    sum / n
}

#[test]
#[ignore = "device: GPU"]
fn ssao_darkens_the_crease_and_leaves_open_surfaces_unoccluded() {
    let mut gpu = gpu();
    let (mut passes, mut scene) = corner(&mut gpu);
    draw(&mut gpu, &mut passes, &mut scene, true);
    let crease = CREASE_ROW as usize;
    // The band 7 cm either side of the crease, and the floor's 10 cm in front of the wall.
    let band = mean_ao(&mut gpu, &passes, crease - 4..crease + 3);
    let below = mean_ao(&mut gpu, &passes, crease + 1..crease + 4);
    // The wall's middle, 1.5 m above the floor, and the floor 2 m in front of the wall.
    let wall = mean_ao(&mut gpu, &passes, 145..155);
    let floor = mean_ao(&mut gpu, &passes, 280..290);
    assert!(band < 0.85, "at the crease {band}");
    assert!(below < 0.9, "floor at the crease {below}");
    assert!(wall > 0.97, "open wall {wall}");
    assert!(floor > 0.97, "open floor {floor}");
    assert_no_gpu_errors(&gpu);
}

#[test]
#[ignore = "device: GPU"]
fn ssao_off_leaves_ambient_light_unoccluded() {
    let mut gpu = gpu();
    let (mut passes, mut scene) = corner(&mut gpu);
    draw(&mut gpu, &mut passes, &mut scene, false);
    let all = mean_ao(&mut gpu, &passes, 0..OUTPUT.1 as usize);
    assert!((all - 1.0).abs() < 1e-9, "mean occlusion {all}");
    assert_no_gpu_errors(&gpu);
}

// req: ENG-REN-009
#[test]
#[ignore = "device: GPU"]
fn toggling_ssao_changes_the_image_within_2_frames() {
    let mut gpu = gpu();
    let (mut passes, mut scene) = corner(&mut gpu);
    let mut last = Vec::new();
    for _ in 0..3 {
        last = draw(&mut gpu, &mut passes, &mut scene, false);
    }
    let off = last.clone();
    for on in [true, false, true, false] {
        let changed = (0..2).any(|_| draw(&mut gpu, &mut passes, &mut scene, on) != last);
        assert!(changed, "SSAO {on} left the image unchanged for 2 frames");
        last = draw(&mut gpu, &mut passes, &mut scene, on);
    }
    assert_eq!(last, off, "turning SSAO off again restores the image");
    assert_no_gpu_errors(&gpu);
}
