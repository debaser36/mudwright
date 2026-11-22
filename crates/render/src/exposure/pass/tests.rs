use std::sync::Arc;

use mudwright_core::math::{Affine3A, Quat, Vec2, Vec3, Vec4};

use crate::gpu::Gpu;
use crate::material::Material;
use crate::mesh::{Level, MeshData, MeshNode, Primitive, Vertex};
use crate::passes::Passes;
use crate::scene::{InteriorVolume, LightShape, LocalLight, MeshInstance, Scene};
use crate::settings::GraphicsSettings;
use crate::sky::TimeOfDay;
use crate::testing::{assert_no_gpu_errors, gpu, read_f16, read_rgba8};

const OUTPUT: (u32, u32) = (160, 90);
const ASPECT: f32 = 160.0 / 90.0;
const FRAME: f32 = 1.0 / 60.0;
/// The test cellar, far from the field.
const CELLAR: Vec3 = Vec3::new(1_000.0, 0.0, 0.0);
const EYE: Vec3 = Vec3::new(0.0, 1.7, 0.0);

fn settings() -> GraphicsSettings {
    GraphicsSettings {
        render_scale: 100,
        ..GraphicsSettings::default()
    }
}

/// A floor of `side` × `side` meters in the XZ plane, facing up.
fn floor(side: f32) -> MeshData {
    let s = side * 0.5;
    let corner = |x: f32, z: f32| Vertex {
        position: Vec3::new(x, 0.0, z),
        normal: Vec3::Y,
        uv: Vec2::ZERO,
        ..Vertex::default()
    };
    MeshData {
        nodes: vec![MeshNode {
            name: String::new(),
            parent: None,
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: 1.0,
        }],
        primitives: vec![Primitive {
            name: "floor".into(),
            node: 0,
            skinned: false,
            material: None,
            levels: vec![Level {
                vertices: vec![corner(-s, s), corner(s, s), corner(s, -s), corner(-s, -s)],
                indices: vec![0, 1, 2, 0, 2, 3],
            }],
        }],
        bounds_min: Vec3::new(-s, 0.0, -s),
        bounds_max: Vec3::new(s, 0.0, s),
        ..MeshData::default()
    }
}

/// At in-game noon: a sunlit field around the origin, and a cellar lit by one torch at
/// [`CELLAR`], inside an interior volume that keeps sky ambient and the directional light out,
/// as the cellar's walls and ceiling would. The camera stands in the field looking down at the
/// ground.
fn field_and_cellar(gpu: &mut Gpu, passes: &mut Passes) -> Scene {
    let mut scene = Scene::new();
    scene.time = TimeOfDay {
        day: 0,
        fraction: 0.5,
    };
    scene.frame_seconds = FRAME;
    scene.camera.position = EYE;
    scene.camera.rotation = Quat::from_rotation_x(-40f32.to_radians());
    let ground = Material {
        base_color: Vec4::new(0.3, 0.3, 0.3, 1.0),
        metallic: 0.0,
        roughness: 0.8,
        ..Material::default()
    };
    let material = scene.add_material(ground);
    for (data, at) in [(floor(400.0), Vec3::ZERO), (floor(40.0), CELLAR)] {
        let mesh = scene.add_mesh(data.info());
        passes.upload_mesh(gpu, mesh, &data);
        scene.add_instance(MeshInstance {
            mesh,
            transform: Affine3A::from_translation(at),
            max_draw_distance: None,
            casts_shadows: false,
            skinned: false,
            wears: None,
            hidden: Arc::from([]),
            materials: Arc::from([material]),
        });
    }
    scene.add_light(LocalLight {
        position: CELLAR + Vec3::new(0.0, 2.0, -3.0),
        shape: LightShape::Point,
        color: Vec3::new(1.0, 0.7, 0.4),
        intensity: 300.0,
        range: 30.0,
        casts_shadows: false,
        area: Arc::from("cellar"),
    });
    scene.add_volume(InteriorVolume {
        position: CELLAR + Vec3::new(0.0, 2.0, 0.0),
        rotation: Quat::IDENTITY,
        size: Vec3::new(60.0, 10.0, 60.0),
        ambient_color: Vec3::ZERO,
        ambient_intensity: 0.0,
        exposure_bias: 0.0,
        directional_off: true,
        entry: Arc::from("cellar"),
        index: 1,
    });
    scene
}

/// Draws a frame of 1/60 s.
fn frame(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene) {
    let prepared = scene.prepare(ASPECT, &settings());
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, OUTPUT, &settings(), 0);
}

fn luminance(rgb: [f32; 3]) -> f64 {
    f64::from(0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2])
}

/// The final image's mean luminance, with its sRGB values decoded.
fn final_mean(gpu: &mut Gpu, passes: &Passes) -> f64 {
    let output = passes.output(0).unwrap().clone();
    let pixels = read_rgba8(gpu, &output);
    let decode = |c: u8| {
        let c = f32::from(c) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let sum: f64 = pixels
        .iter()
        .map(|p| luminance([decode(p[0]), decode(p[1]), decode(p[2])]))
        .sum();
    sum / pixels.len() as f64
}

/// The mean luminance of the 3D image times the exposure post-processing applied to it.
fn exposed_mean(gpu: &mut Gpu, passes: &Passes) -> f64 {
    let image = passes.image().unwrap().clone();
    let texels = read_f16(gpu, &image, 4);
    let sum: f64 = texels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|t| luminance([t[0], t[1], t[2]]))
        .sum();
    sum / (texels.len() / 4) as f64 * f64::from(passes.exposure_multiplier())
}

/// Draws `frames` frames and returns the final image's mean luminance after each.
fn walk(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene, frames: usize) -> Vec<f64> {
    (0..frames)
        .map(|_| {
            frame(gpu, passes, scene);
            final_mean(gpu, passes)
        })
        .collect()
}

/// Seconds from the first frame of `means` until the mean stays within 20 % of its settled
/// value, the last frame's.
fn seconds_to_settle(means: &[f64]) -> f32 {
    let settled = *means.last().unwrap();
    let outside = means
        .iter()
        .rposition(|m| (m / settled - 1.0).abs() > 0.2)
        .map_or(0, |i| i + 1);
    (outside + 1) as f32 * FRAME
}

// req: ENG-REN-019
#[test]
#[ignore = "device: GPU"]
fn exposure_settles_within_4_s_walking_into_the_cellar_and_within_2_s_back_out() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = field_and_cellar(&mut gpu, &mut passes);
    let field = walk(&mut gpu, &mut passes, &mut scene, 120);

    scene.camera.position = CELLAR + EYE;
    let into = walk(&mut gpu, &mut passes, &mut scene, 480);
    scene.camera.position = EYE;
    let out = walk(&mut gpu, &mut passes, &mut scene, 300);
    assert_no_gpu_errors(&gpu);

    let (bright, dark) = (*field.last().unwrap(), *into.last().unwrap());
    assert!(
        into[0] < dark * 0.1,
        "the cellar is first drawn far too dark: {} against {dark}",
        into[0]
    );
    assert!(
        out[0] > bright * 1.2,
        "the field is first drawn too bright: {} against {bright}",
        out[0]
    );
    let t_in = seconds_to_settle(&into);
    let t_out = seconds_to_settle(&out);
    assert!(t_in <= 4.0, "into the cellar: {t_in} s");
    assert!(t_out <= 2.0, "back outside: {t_out} s");
    assert!(
        t_in > 1.0 && t_out > 0.25,
        "adaptation is gradual: {t_in} s, {t_out} s"
    );
}

/// The settled exposed mean luminance in the cellar, with the camera at `eye` inside a
/// cellar volume of 10 m sides and exposure bias `bias`.
fn settled_in_cellar(bias: f32, eye: Vec3) -> f64 {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = field_and_cellar(&mut gpu, &mut passes);
    scene.add_volume(InteriorVolume {
        position: CELLAR + Vec3::new(0.0, 2.0, 0.0),
        rotation: Quat::IDENTITY,
        size: Vec3::splat(10.0),
        ambient_color: Vec3::ZERO,
        ambient_intensity: 0.0,
        exposure_bias: bias,
        directional_off: true,
        entry: Arc::from("cellar"),
        index: 0,
    });
    scene.camera.position = eye;
    // 6 s settles from any start within the 10-stop range.
    for _ in 0..360 {
        frame(&mut gpu, &mut passes, &mut scene);
    }
    let mean = exposed_mean(&mut gpu, &passes);
    assert_no_gpu_errors(&gpu);
    mean
}

// req: ENG-REN-020
#[test]
#[ignore = "device: GPU"]
fn a_cellar_bias_of_minus_2_stops_settles_at_a_quarter_and_between_in_its_margin() {
    let center = CELLAR + EYE;
    let ratio = settled_in_cellar(-2.0, center) / settled_in_cellar(0.0, center);
    assert!((ratio / 0.25 - 1.0).abs() <= 0.1, "at the center: {ratio}");
    // The volume's +Z face is 5 m from its center, and its margin is the 1 m inside it.
    let margin = center + Vec3::new(0.0, 0.0, 4.5);
    let ratio = settled_in_cellar(-2.0, margin) / settled_in_cellar(0.0, margin);
    assert!(
        ratio > 0.25 * 1.1 && ratio < 0.95,
        "between a quarter and none in the margin: {ratio}"
    );
}
