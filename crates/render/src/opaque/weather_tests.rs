//! The weather in opaque shading: wet surfaces, and vegetation swaying in the wind.

use std::f32::consts::FRAC_PI_2;
use std::sync::Arc;

use mudwright_core::math::{Affine3A, Quat, Vec2, Vec3, Vec4};

use super::tests::{ASPECT, OUTPUT, instance, point, quad, settings, with_mesh};
use crate::gpu::Gpu;
use crate::material::Material;
use crate::mesh::{Level, MeshData, MeshNode, Primitive, Vertex};
use crate::passes::Passes;
use crate::prepare::WIND_PERIOD;
use crate::scene::{InteriorVolume, Scene};
use crate::sky::{Body, TimeOfDay};
use crate::testing::{assert_no_gpu_errors, gpu, read_f16};

/// Draws one frame and returns the 3D image's RGB values before exposure; without `sun`, the
/// frame has no directional light.
fn draw(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene, sun: bool) -> Vec<[f32; 3]> {
    let mut prepared = scene.prepare(ASPECT, &settings());
    if !sun {
        prepared.sky.light = None;
    }
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, OUTPUT, &settings(), 0);
    let image = passes.image().unwrap().clone();
    read_f16(gpu, &image, 4)
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| [p[0], p[1], p[2]])
        .collect()
}

fn luminance(p: [f32; 3]) -> f32 {
    0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
}

/// A grey floor of 20 m × 20 m at y = 0, seen straight down from 3 m above the origin, lit
/// only by a point light beside the camera.
fn wet_floor(gpu: &mut Gpu, passes: &mut Passes) -> Scene {
    let (mut scene, floor) = with_mesh(gpu, passes, &quad(20.0, 20.0));
    let grey = scene.add_material(Material {
        base_color: Vec4::new(0.6, 0.6, 0.6, 1.0),
        metallic: 0.0,
        roughness: 0.7,
        ..Material::default()
    });
    let mut desc = instance(floor, Vec3::ZERO, grey);
    desc.transform = Affine3A::from_quat(Quat::from_rotation_x(-FRAC_PI_2));
    scene.add_instance(desc);
    scene.camera.position = Vec3::new(0.0, 3.0, 0.0);
    scene.camera.rotation = Quat::from_rotation_x(-FRAC_PI_2);
    scene.add_light(point(Vec3::new(0.3, 2.5, 0.0), Vec3::ONE, 200.0, 30.0));
    scene
}

// req: ENG-REN-077
#[test]
#[ignore = "device: GPU"]
fn wetness_darkens_and_glosses_a_floor_but_not_inside_a_volume() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = wet_floor(&mut gpu, &mut passes);
    let dry = draw(&mut gpu, &mut passes, &mut scene, false);
    scene.weather.wetness = 1.0;
    let wet = draw(&mut gpu, &mut passes, &mut scene, false);

    // Darker: away from the light's reflection, the floor shows less diffuse light.
    let corner = |image: &[[f32; 3]]| luminance(image[0]);
    assert!(
        corner(&wet) < 0.8 * corner(&dry),
        "wet {} against dry {}",
        corner(&wet),
        corner(&dry)
    );
    // Glossier: the light's reflection peaks higher.
    let peak = |image: &[[f32; 3]]| image.iter().map(|&p| luminance(p)).fold(0.0, f32::max);
    assert!(
        peak(&wet) > 2.0 * peak(&dry),
        "wet peak {} against dry {}",
        peak(&wet),
        peak(&dry)
    );

    // Inside a volume that reaches past the floor by more than its margin, wetness 1 renders
    // as wetness 0.
    scene.add_volume(InteriorVolume {
        position: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        size: Vec3::new(30.0, 10.0, 30.0),
        ambient_color: Vec3::ZERO,
        ambient_intensity: 0.0,
        exposure_bias: 0.0,
        directional_off: false,
        entry: Arc::from("place"),
        index: 0,
    });
    scene.weather.wetness = 0.0;
    let dry_inside = draw(&mut gpu, &mut passes, &mut scene, false);
    scene.weather.wetness = 1.0;
    let wet_inside = draw(&mut gpu, &mut passes, &mut scene, false);
    assert_no_gpu_errors(&gpu);
    for (a, b) in wet_inside.iter().zip(&dry_inside) {
        for c in 0..3 {
            assert!(
                (a[c] - b[c]).abs() <= 0.005 * b[c].abs().max(1e-6),
                "{a:?} against {b:?}"
            );
        }
    }
}

/// A primitive of quads, each facing the side its corners turn counterclockwise toward, every
/// vertex with sway weight `sway`.
fn quads(name: &str, quads: &[[Vec3; 4]], sway: f32) -> Primitive {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for q in quads {
        let normal = (q[1] - q[0]).cross(q[2] - q[0]).normalize();
        let first = u32::try_from(vertices.len()).unwrap();
        for p in q {
            vertices.push(Vertex {
                position: *p,
                normal,
                uv: Vec2::ZERO,
                sway,
                ..Vertex::default()
            });
        }
        indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
    }
    Primitive {
        name: name.into(),
        node: 0,
        skinned: false,
        material: None,
        levels: vec![Level { vertices, indices }],
    }
}

/// A vegetation tree on the origin: a trunk 0.2 m wide and 4 m tall facing ±Z in segments of
/// 0.5 m, swaying by height, and a canopy 1 m square at 4 m facing up, with sway weight 1 from
/// its vertex colors.
fn tree() -> MeshData {
    let (w, h) = (0.1, 4.0);
    let mut trunk = Vec::new();
    for k in 0..8 {
        let (y0, y1) = (k as f32 * 0.5, (k + 1) as f32 * 0.5);
        let front = [
            Vec3::new(-w, y0, 0.0),
            Vec3::new(w, y0, 0.0),
            Vec3::new(w, y1, 0.0),
            Vec3::new(-w, y1, 0.0),
        ];
        let mut back = front;
        back.reverse();
        trunk.extend([front, back]);
    }
    let canopy = [
        Vec3::new(-0.5, h, 0.5),
        Vec3::new(0.5, h, 0.5),
        Vec3::new(0.5, h, -0.5),
        Vec3::new(-0.5, h, -0.5),
    ];
    let mut mesh = MeshData {
        nodes: vec![MeshNode {
            name: String::new(),
            parent: None,
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: 1.0,
        }],
        primitives: vec![quads("trunk", &trunk, 0.0), quads("canopy", &[canopy], 1.0)],
        bounds_min: Vec3::new(-0.5, 0.0, -0.5),
        bounds_max: Vec3::new(0.5, h, 0.5),
        ..MeshData::default()
    };
    mesh.make_vegetation(&[false, true]);
    mesh
}

/// A floor, the tree casting shadows, and the noon sun.
fn forest(gpu: &mut Gpu, passes: &mut Passes) -> Scene {
    let (mut scene, floor) = with_mesh(gpu, passes, &quad(60.0, 60.0));
    let grey = scene.add_material(Material {
        base_color: Vec4::new(0.5, 0.5, 0.5, 1.0),
        metallic: 0.0,
        roughness: 1.0,
        ..Material::default()
    });
    let mut desc = instance(floor, Vec3::ZERO, grey);
    desc.transform = Affine3A::from_quat(Quat::from_rotation_x(-FRAC_PI_2));
    scene.add_instance(desc);

    let data = tree();
    let tree = scene.add_mesh(data.info());
    passes.upload_mesh(gpu, tree, &data);
    let bark = scene.add_material(Material {
        base_color: Vec4::new(0.6, 0.2, 0.05, 1.0),
        metallic: 0.0,
        roughness: 1.0,
        ..Material::default()
    });
    let leaves = scene.add_material(Material {
        base_color: Vec4::new(0.1, 0.6, 0.1, 1.0),
        ..Material::default()
    });
    let mut desc = instance(tree, Vec3::ZERO, bark);
    desc.materials = Arc::from([bark, leaves]);
    desc.casts_shadows = true;
    scene.add_instance(desc);
    scene.time = TimeOfDay {
        day: 0,
        fraction: 0.5,
    };
    scene
}

/// Draws a frame `seconds` of simulated time after the last.
fn draw_after(
    gpu: &mut Gpu,
    passes: &mut Passes,
    scene: &mut Scene,
    seconds: f32,
) -> Vec<[f32; 3]> {
    scene.simulated_seconds = seconds;
    draw(gpu, passes, scene, true)
}

/// The mean pixel position of the pixels that pass `test`.
fn centroid(image: &[[f32; 3]], test: impl Fn([f32; 3]) -> bool) -> Vec2 {
    let (mut sum, mut n) = (Vec2::ZERO, 0.0);
    for (i, &p) in image.iter().enumerate() {
        if test(p) {
            let (x, y) = (i as u32 % OUTPUT.0, i as u32 / OUTPUT.0);
            sum += Vec2::new(x as f32, y as f32);
            n += 1.0;
        }
    }
    assert!(n > 20.0, "{n} pixels found");
    sum / n
}

/// The size of a pixel in meters on a plane facing the camera `depth` meters away.
fn pixel_size(scene: &Scene, depth: f32) -> f32 {
    2.0 * depth * (scene.camera.fov_y * 0.5).tan() / OUTPUT.1 as f32
}

// req: ENG-REN-037
#[test]
#[ignore = "device: GPU"]
fn a_vegetation_tree_sways_in_the_wind_with_its_shadow_and_a_still_trunk_base() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = forest(&mut gpu, &mut passes);
    let light = scene.sky.state(scene.time).light.unwrap();
    assert_eq!(light.body, Body::Sun);

    // Seen straight down from 10 m, the canopy 6 m away and its shadow on the ground 10 m.
    scene.camera.position = Vec3::new(0.0, 10.0, 0.0);
    scene.camera.rotation = Quat::from_rotation_x(-FRAC_PI_2);
    let leaves = |p: [f32; 3]| p[1] > 3.0 * p[0];
    let lit_floor = luminance(draw_after(&mut gpu, &mut passes, &mut scene, 0.0)[0]);
    // The grey floor in shadow, which the blue sky's ambient tints, and not the green leaves.
    let shadow = |p: [f32; 3]| p[1] <= 2.0 * p[0] && luminance(p) < 0.5 * lit_floor;

    // At wind strength 0, nothing moves.
    scene.weather.wind_direction = Vec3::X;
    scene.weather.wind_strength = 0.0;
    let a = draw_after(&mut gpu, &mut passes, &mut scene, 0.5);
    let b = draw_after(&mut gpu, &mut passes, &mut scene, 1.0);
    assert_eq!(a, b, "still without wind");

    // At 20 m/s, the leaves move along the wind between frames a second apart, and their
    // shadow moves with them by the same distance.
    // The clock reads 1.5 s; the gusts peak at 2.5 s and ebb at 3.5 s.
    scene.weather.wind_strength = 20.0;
    let a = draw_after(&mut gpu, &mut passes, &mut scene, 1.0);
    let b = draw_after(&mut gpu, &mut passes, &mut scene, 1.0);
    let canopy = (centroid(&b, leaves) - centroid(&a, leaves)) * pixel_size(&scene, 6.0);
    let shade = (centroid(&b, shadow) - centroid(&a, shadow)) * pixel_size(&scene, 10.0);
    assert!(
        canopy.x.abs() > 0.1 && canopy.y.abs() < 0.02,
        "leaves moved {canopy}"
    );
    assert!(
        (shade - canopy).length() < 0.25 * canopy.length(),
        "shadow moved {shade}, leaves {canopy}"
    );

    // Seen from the side 1 m away, where a pixel is under 1 cm, the trunk's lowest 10 cm stand
    // within 1 cm of where they stand without wind, row by row.
    scene.camera.position = Vec3::new(0.0, 0.05, 1.0);
    scene.camera.rotation = Quat::IDENTITY;
    scene.camera.cut = true;
    let size = pixel_size(&scene, 1.0);
    assert!(size < 0.01);
    let t = (scene.camera.fov_y * 0.5).tan();
    let row = |y: f32| ((0.5 - (y - 0.05) / t * 0.5) * OUTPUT.1 as f32) as usize;
    let rows = row(0.1)..row(0.0);
    assert!(rows.len() > 10);
    let bark = |p: [f32; 3]| p[0] > 1.5 * p[1];
    // Per row, the mean column of the trunk's pixels.
    let centers = |image: &[[f32; 3]]| -> Vec<f32> {
        rows.clone()
            .map(|r| {
                let line = &image[r * OUTPUT.0 as usize..(r + 1) * OUTPUT.0 as usize];
                let columns: Vec<f32> = (0..line.len())
                    .filter(|&c| bark(line[c]))
                    .map(|c| c as f32)
                    .collect();
                assert!(
                    columns.len() > 20,
                    "{} trunk pixels in row {r}",
                    columns.len()
                );
                columns.iter().sum::<f32>() / columns.len() as f32
            })
            .collect()
    };
    let windy = centers(&draw_after(&mut gpu, &mut passes, &mut scene, 0.5));
    scene.camera.cut = false;
    scene.weather.wind_strength = 0.0;
    let still = centers(&draw_after(&mut gpu, &mut passes, &mut scene, 0.0));
    assert_no_gpu_errors(&gpu);
    for (a, b) in windy.iter().zip(&still) {
        assert!(
            (a - b).abs() * size < 0.01,
            "moved {} m",
            (a - b).abs() * size
        );
    }
}

#[test]
fn the_sway_clock_follows_simulated_time_and_wraps_at_its_period() {
    let mut scene = Scene::new();
    let mut clock = |seconds: f32| {
        scene.simulated_seconds = seconds;
        scene.prepare(ASPECT, &settings()).wind_seconds
    };
    assert_eq!(clock(0.5), 0.5);
    assert_eq!(clock(0.0), 0.5, "holds while paused");
    assert_eq!(clock(WIND_PERIOD as f32 - 0.25), 0.25);
}
