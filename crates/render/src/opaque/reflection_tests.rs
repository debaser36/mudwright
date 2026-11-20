//! Sky reflections on a chrome sphere, outdoors and through an interior volume's margin.

use std::f32::consts::{FRAC_PI_2, PI};
use std::sync::Arc;

use mudwright_core::math::{Affine3A, Quat, Vec2, Vec3, Vec4};

use super::tests::{instance, settings};
use crate::gpu::Gpu;
use crate::material::Material;
use crate::mesh::{Level, MeshData, MeshNode, Primitive, Vertex};
use crate::passes::Passes;
use crate::prepare::Prepared;
use crate::scene::{InstanceHandle, InteriorVolume, Scene};
use crate::settings::GraphicsSettings;
use crate::sky::TimeOfDay;
use crate::testing::{assert_no_gpu_errors, gpu, read_f16};
use crate::view::Camera;

pub(super) const OUTPUT: (u32, u32) = (320, 180);
/// The side of the reference views of the sky drawn around the sphere.
const REFERENCE: u32 = 256;

/// The test settings without SSAO, so ambient occlusion doesn't darken the sphere's edge.
pub(super) fn plain() -> GraphicsSettings {
    GraphicsSettings {
        ssao: false,
        ..settings()
    }
}

/// A UV sphere of radius `radius` around the origin, with exact normals.
pub(super) fn sphere(radius: f32) -> MeshData {
    let (segments, rings) = (96u32, 48u32);
    let mut vertices = Vec::new();
    for ring in 0..=rings {
        let theta = PI * ring as f32 / rings as f32;
        for segment in 0..=segments {
            let phi = 2.0 * PI * segment as f32 / segments as f32;
            let n = Vec3::new(
                theta.sin() * phi.cos(),
                theta.cos(),
                theta.sin() * phi.sin(),
            );
            vertices.push(Vertex {
                position: n * radius,
                normal: n,
                uv: Vec2::new(segment as f32 / segments as f32, ring as f32 / rings as f32),
                ..Vertex::default()
            });
        }
    }
    let mut indices = Vec::new();
    let row = segments + 1;
    for ring in 0..rings {
        for segment in 0..segments {
            let a = ring * row + segment;
            let b = a + row;
            indices.extend_from_slice(&[a, a + 1, b, a + 1, b + 1, b]);
        }
    }
    MeshData {
        nodes: vec![MeshNode {
            name: String::new(),
            parent: None,
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: 1.0,
        }],
        primitives: vec![Primitive {
            name: "sphere".into(),
            node: 0,
            skinned: false,
            material: None,
            levels: vec![Level { vertices, indices }],
        }],
        bounds_min: Vec3::splat(-radius),
        bounds_max: Vec3::splat(radius),
        ..MeshData::default()
    }
}

/// A scene at noon with a chrome sphere of `radius` at `center`, and the camera at `camera`
/// looking along −Z.
pub(super) fn chrome_scene(
    gpu: &mut Gpu,
    passes: &mut Passes,
    radius: f32,
    center: Vec3,
    camera: Vec3,
) -> (Scene, InstanceHandle) {
    let mut scene = noon_scene();
    let data = sphere(radius);
    let mesh = scene.add_mesh(data.info());
    passes.upload_mesh(gpu, mesh, &data);
    let chrome = scene.add_material(Material {
        base_color: Vec4::ONE,
        metallic: 1.0,
        roughness: 0.0,
        ..Material::default()
    });
    let h = scene.add_instance(instance(mesh, center, chrome));
    scene.camera.position = camera;
    (scene, h)
}

pub(super) fn noon_scene() -> Scene {
    let mut scene = Scene::new();
    scene.time = TimeOfDay {
        day: 0,
        fraction: 0.5,
    };
    scene
}

/// Draws one frame at `output` and returns the 3D image's RGB values before exposure, and the
/// frame's prepared data. Without `sun`, the frame has no directional light, whose highlight
/// would cover the reflection; the sky still follows the time of day.
pub(super) fn draw(
    gpu: &mut Gpu,
    passes: &mut Passes,
    scene: &mut Scene,
    output: (u32, u32),
    sun: bool,
) -> (Vec<Vec3>, Prepared) {
    let aspect = output.0 as f32 / output.1 as f32;
    let mut prepared = scene.prepare(aspect, &plain());
    if !sun {
        prepared.sky.light = None;
    }
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, output, &plain(), 0);
    let image = passes.image().unwrap().clone();
    let rgba = read_f16(gpu, &image, 4);
    let pixels = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| Vec3::new(p[0], p[1], p[2]))
        .collect();
    (pixels, prepared)
}

/// The unit ray through the center of pixel `(x, y)` of a `size` image seen by `camera`.
pub(super) fn pixel_ray(camera: &Camera, size: (u32, u32), x: u32, y: u32) -> Vec3 {
    let ty = (camera.fov_y * 0.5).tan();
    let tx = ty * size.0 as f32 / size.1 as f32;
    let u = (x as f32 + 0.5) / size.0 as f32 * 2.0 - 1.0;
    let v = 1.0 - (y as f32 + 0.5) / size.1 as f32 * 2.0;
    (camera.rotation * Vec3::new(u * tx, v * ty, -1.0)).normalize()
}

/// Where a ray from `origin` along `d` meets the sphere, and the sphere's normal there.
pub(super) fn hit(origin: Vec3, d: Vec3, center: Vec3, radius: f32) -> Option<Vec3> {
    let oc = origin - center;
    let b = oc.dot(d);
    let disc = b * b - (oc.length_squared() - radius * radius);
    if disc < 0.0 {
        return None;
    }
    let t = -b - disc.sqrt();
    (t > 0.0).then(|| (origin + d * t - center) / radius)
}

/// The sky drawn around a point: six square views of 90° from it, with no geometry.
struct DrawnSky {
    views: Vec<(Camera, Vec<Vec3>)>,
}

impl DrawnSky {
    fn capture(gpu: &mut Gpu, passes: &mut Passes, at: Vec3) -> Self {
        let rotations = [
            Quat::IDENTITY,
            Quat::from_rotation_y(FRAC_PI_2),
            Quat::from_rotation_y(PI),
            Quat::from_rotation_y(-FRAC_PI_2),
            Quat::from_rotation_x(FRAC_PI_2),
            Quat::from_rotation_x(-FRAC_PI_2),
        ];
        let views = rotations
            .into_iter()
            .map(|rotation| {
                let mut scene = noon_scene();
                scene.camera.position = at;
                scene.camera.rotation = rotation;
                scene.camera.fov_y = FRAC_PI_2;
                let (pixels, _) = draw(gpu, passes, &mut scene, (REFERENCE, REFERENCE), false);
                (scene.camera, pixels)
            })
            .collect();
        Self { views }
    }

    /// The sky drawn in direction `d`.
    fn toward(&self, d: Vec3) -> Vec3 {
        for (camera, pixels) in &self.views {
            let local = camera.rotation.inverse() * d;
            if local.z >= 0.0 {
                continue;
            }
            let (u, v) = (local.x / -local.z, local.y / -local.z);
            if u.abs() > 1.0 || v.abs() > 1.0 {
                continue;
            }
            let side = REFERENCE as f32;
            let x = (((u + 1.0) * 0.5 * side) as u32).min(REFERENCE - 1);
            let y = (((1.0 - v) * 0.5 * side) as u32).min(REFERENCE - 1);
            return pixels[(y * REFERENCE + x) as usize];
        }
        unreachable!("the six views cover every direction")
    }
}

fn relative_error(a: Vec3, b: Vec3) -> f32 {
    ((a - b).abs() / b.max(Vec3::splat(1e-6))).max_element()
}

// req: ENG-REN-057
#[test]
#[ignore = "device: GPU"]
fn a_chrome_sphere_outdoors_reflects_the_sky_drawn_around_it() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let (center, radius) = (Vec3::new(0.0, 2.0, -4.0), 1.0);
    let (mut scene, _) = chrome_scene(
        &mut gpu,
        &mut passes,
        radius,
        center,
        Vec3::new(0.0, 2.0, 0.0),
    );
    // Seven frames, so every face of the sky cubemap has been filled again since the first.
    let mut frame = None;
    for _ in 0..7 {
        frame = Some(draw(&mut gpu, &mut passes, &mut scene, OUTPUT, false));
    }
    let (image, prepared) = frame.unwrap();
    let sky = DrawnSky::capture(&mut gpu, &mut passes, center);
    assert_no_gpu_errors(&gpu);

    // The mean of what the sphere shows and of the sky drawn in the directions it reflects,
    // over the whole sphere and over each cell of a 4 × 4 grid of its normal's x and y, so a
    // mirrored or swapped cube face fails too. The edge, where the mesh's facets and the pixel grid differ from the true
    // sphere, and the discs, which the reflections leave to the directional light, are left
    // out.
    let mut sums = [(Vec3::ZERO, Vec3::ZERO, 0u32); 17];
    let camera = scene.camera;
    for y in 0..OUTPUT.1 {
        for x in 0..OUTPUT.0 {
            let d = pixel_ray(&camera, OUTPUT, x, y);
            let Some(n) = hit(camera.position, d, center, radius) else {
                continue;
            };
            if n.dot(-d) < 0.3 {
                continue;
            }
            let r = d - 2.0 * d.dot(n) * n;
            let near_disc = |body: Vec3| r.dot(body) > 3f32.to_radians().cos();
            if near_disc(prepared.sky.sun) || near_disc(prepared.sky.moon) {
                continue;
            }
            let cell = |c: f32| (((c + 1.0) * 2.0) as usize).min(3);
            let part = 1 + cell(n.x) + 4 * cell(n.y);
            let shown = image[(y * OUTPUT.0 + x) as usize];
            let drawn = sky.toward(r);
            for i in [0, part] {
                sums[i].0 += shown;
                sums[i].1 += drawn;
                sums[i].2 += 1;
            }
        }
    }
    for (i, (shown, drawn, count)) in sums.into_iter().enumerate() {
        assert!(i > 0 || count > 2000, "the sphere covers {count} pixels");
        if i > 0 && count < 50 {
            // A corner cell of the grid, beyond the sphere's edge.
            continue;
        }
        let (shown, drawn) = (shown / count as f32, drawn / count as f32);
        let error = relative_error(shown, drawn);
        assert!(
            error < 0.05,
            "part {i}: the sphere reflects {shown} where the sky drawn is {drawn}"
        );
    }
}

/// The sphere's mean luminance in `image`, leaving out its edge and the directional light's
/// highlight, which interior volumes leave as it is.
pub(super) fn reflected_luminance(
    image: &[Vec3],
    camera: &Camera,
    center: Vec3,
    radius: f32,
    sun: Vec3,
) -> f32 {
    let (mut sum, mut count) = (0.0, 0u32);
    for y in 0..OUTPUT.1 {
        for x in 0..OUTPUT.0 {
            let d = pixel_ray(camera, OUTPUT, x, y);
            let Some(n) = hit(camera.position, d, center, radius) else {
                continue;
            };
            let h = (sun - d).normalize();
            if n.dot(-d) < 0.3 || n.dot(h) > 20f32.to_radians().cos() {
                continue;
            }
            let p = image[(y * OUTPUT.0 + x) as usize];
            sum += 0.2126 * p.x + 0.7152 * p.y + 0.0722 * p.z;
            count += 1;
        }
    }
    assert!(count > 200, "the sphere covers {count} pixels");
    sum / count as f32
}

/// The dome's emitted radiance in the ENG-REN-072 test.
const DOME: f32 = 400.0;

/// A mesh turned inside out: its triangles wound the other way and its normals reversed, so
/// it is seen from inside.
fn inward(mut data: MeshData) -> MeshData {
    for level in data.primitives.iter_mut().flat_map(|p| &mut p.levels) {
        for v in &mut level.vertices {
            v.normal = -v.normal;
        }
        for triangle in level.indices.as_chunks_mut::<3>().0 {
            triangle.swap(1, 2);
        }
    }
    data
}

// req: ENG-REN-072
#[test]
#[ignore = "device: GPU"]
fn a_chrome_sphere_walked_into_a_volume_fades_its_reflections_over_the_margin() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let radius = 0.1;
    let behind = Vec3::new(0.0, 0.0, 0.6);
    let start = Vec3::new(-0.3, 1.5, 0.0);
    let (mut scene, instance) = chrome_scene(&mut gpu, &mut passes, radius, start, start + behind);
    // The volume's edge is the plane x = 0, the door the sphere walks through along +X. Its
    // probe, captured in the first frames while the sphere is outside, sees a glowing dome
    // around the volume's center all around, dimmer than the sky.
    let center = Vec3::new(5.0, 1.5, 0.0);
    let data = inward(sphere(3.0));
    let mesh = scene.add_mesh(data.info());
    passes.upload_mesh(&mut gpu, mesh, &data);
    let glow = scene.add_material(Material {
        base_color: Vec4::new(0.0, 0.0, 0.0, 1.0),
        emissive: Vec3::splat(DOME),
        ..Material::default()
    });
    scene.add_instance(super::tests::instance(mesh, center, glow));
    scene.add_volume(InteriorVolume {
        position: center,
        rotation: Quat::IDENTITY,
        size: Vec3::new(10.0, 20.0, 20.0),
        ambient_color: Vec3::ONE,
        ambient_intensity: 3_000.0,
        exposure_bias: 0.0,
        directional_off: false,
        entry: Arc::from("place"),
        index: 0,
    });
    let at = |scene: &mut Scene, gpu: &mut Gpu, passes: &mut Passes, x: f32| {
        let center = Vec3::new(x, start.y, start.z);
        let mut desc = scene.instance(instance).unwrap().clone();
        desc.transform = Affine3A::from_translation(center);
        scene.update_instance(instance, desc);
        scene.camera.position = center + behind;
        let (image, prepared) = draw(gpu, passes, scene, OUTPUT, true);
        let sun = prepared.sky.light.unwrap().toward;
        reflected_luminance(&image, &scene.camera, center, radius, sun)
    };
    // Six frames at the start, so the sky cubemap is filled from the noon sky and the
    // volume's probe is complete.
    for _ in 0..6 {
        at(&mut scene, &mut gpu, &mut passes, start.x);
    }
    let walk: Vec<f32> = (0..=16)
        .map(|i| at(&mut scene, &mut gpu, &mut passes, start.x + 0.1 * i as f32))
        .collect();
    let deep = at(&mut scene, &mut gpu, &mut passes, 4.0);
    assert_no_gpu_errors(&gpu);

    for pair in walk.windows(2) {
        assert!(
            pair[1] <= pair[0] * 1.001,
            "the reflected luminance falls monotonically into the volume: {walk:?}"
        );
    }
    assert!(
        walk[0] > deep * 2.0,
        "outside, the sky's reflections are undimmed: {walk:?}"
    );
    // At 1.1 m, the whole sphere is at least 1 m inside.
    let inside = walk[14];
    assert!(
        (inside - deep).abs() <= deep * 0.01,
        "1 m inside, the reflection is the volume's alone: {inside} against {deep}"
    );
}
