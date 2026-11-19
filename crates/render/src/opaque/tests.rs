use std::sync::Arc;

use mudwright_core::math::{Affine3A, Quat, Vec2, Vec3, Vec4};

use crate::gpu::Gpu;
use crate::material::{AlphaMode, Material, MaterialHandle};
use crate::mesh::{Level, MeshData, MeshNode, Primitive, Vertex};
use crate::passes::Passes;
use crate::prepare::Prepared;
use crate::scene::{
    Decal, InstanceHandle, LightShape, LocalLight, MeshHandle, MeshInstance, Scene,
};
use crate::settings::{AntiAliasing, GraphicsSettings};
use crate::testing::{assert_no_gpu_errors, gpu, read_f16, read_rgba8};

pub(crate) const OUTPUT: (u32, u32) = (320, 180);
pub(crate) const ASPECT: f32 = 320.0 / 180.0;

/// Full render scale and no anti-aliasing, so frames compare pixel by pixel.
pub(crate) fn settings() -> GraphicsSettings {
    GraphicsSettings {
        render_scale: 100,
        anti_aliasing: AntiAliasing::Off,
        ..GraphicsSettings::default()
    }
}

/// A rectangle of `width` × `height` meters in the XY plane, facing +Z.
pub(crate) fn quad(width: f32, height: f32) -> MeshData {
    let (w, h) = (width * 0.5, height * 0.5);
    let corner = |x: f32, y: f32, u: f32, v: f32| Vertex {
        position: Vec3::new(x, y, 0.0),
        normal: Vec3::Z,
        uv: Vec2::new(u, v),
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
            name: "quad".into(),
            node: 0,
            skinned: false,
            levels: vec![Level {
                vertices: vec![
                    corner(-w, -h, 0.0, 1.0),
                    corner(w, -h, 1.0, 1.0),
                    corner(w, h, 1.0, 0.0),
                    corner(-w, h, 0.0, 0.0),
                ],
                indices: vec![0, 1, 2, 0, 2, 3],
            }],
        }],
        bounds_min: Vec3::new(-w, -h, 0.0),
        bounds_max: Vec3::new(w, h, 0.0),
        ..MeshData::default()
    }
}

/// A scene with the default camera, its mesh uploaded to `passes`.
pub(crate) fn with_mesh(
    gpu: &mut Gpu,
    passes: &mut Passes,
    data: &MeshData,
) -> (Scene, MeshHandle) {
    let mut scene = Scene::new();
    let mesh = scene.add_mesh(data.info());
    passes.upload_mesh(gpu, mesh, data);
    (scene, mesh)
}

pub(crate) fn instance(mesh: MeshHandle, at: Vec3, material: MaterialHandle) -> MeshInstance {
    MeshInstance {
        mesh,
        transform: Affine3A::from_translation(at),
        max_draw_distance: None,
        casts_shadows: false,
        skinned: false,
        wears: None,
        hidden: Arc::from([]),
        materials: Arc::from([material]),
    }
}

/// Prepares a frame without the directional light, so only the scene's own lights shine.
fn prepare(scene: &mut Scene) -> Prepared {
    let mut prepared = scene.prepare(ASPECT, &settings());
    prepared.sky.light = None;
    prepared
}

/// Draws one frame and returns the output image.
fn draw(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene) -> Vec<[u8; 4]> {
    let prepared = prepare(scene);
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, OUTPUT, &settings(), 0);
    let output = passes.output(0).unwrap().clone();
    read_rgba8(gpu, &output)
}

/// Draws one frame and returns the 3D image's RGBA values before post-processing.
fn draw_hdr(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene) -> Vec<f32> {
    let prepared = prepare(scene);
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, OUTPUT, &settings(), 0);
    let image = passes.image().unwrap().clone();
    read_f16(gpu, &image, 4)
}

pub(crate) fn point(at: Vec3, color: Vec3, intensity: f32, range: f32) -> LocalLight {
    LocalLight {
        position: at,
        shape: LightShape::Point,
        color,
        intensity,
        range,
        casts_shadows: false,
        area: Arc::from("test"),
    }
}

fn mean_abs_error(a: &[[u8; 4]], b: &[[u8; 4]]) -> f64 {
    let sum: f64 = a
        .iter()
        .zip(b)
        .flat_map(|(p, q)| (0..3).map(move |c| f64::from(p[c].abs_diff(q[c])) / 255.0))
        .sum();
    sum / (a.len() * 3) as f64
}

fn mean(image: &[[u8; 4]]) -> f64 {
    let sum: f64 = image
        .iter()
        .flat_map(|p| p[..3].iter().map(|&c| f64::from(c) / 255.0))
        .sum();
    sum / (image.len() * 3) as f64
}

// req: ENG-REN-002
#[test]
#[ignore = "device: GPU"]
fn a_surface_receives_every_light_that_reaches_it_among_256_in_view() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    let (mut scene, wall) = with_mesh(&mut gpu, &mut passes, &quad(30.0, 20.0));
    let material = scene.add_material(Material {
        base_color: Vec4::new(0.8, 0.8, 0.8, 1.0),
        metallic: 0.0,
        roughness: 0.6,
        ..Material::default()
    });
    scene.add_instance(instance(wall, Vec3::new(0.0, 0.0, -10.0), material));

    // 20 lights 1 m in front of the wall, each reaching its center.
    let mut reaching = Vec::new();
    for i in 0..20 {
        let (x, y) = ((i % 5) as f32 - 2.0, (i / 5) as f32 - 1.5);
        let color = Vec3::new(1.0, 0.3 + 0.035 * i as f32, 1.0 - 0.04 * i as f32);
        reaching.push(scene.add_light(point(Vec3::new(x * 1.2, y * 1.2, -9.0), color, 2.0, 6.0)));
    }
    // 236 more in view that reach no surface: between the camera and the wall, with a short
    // range.
    for i in 0..236 {
        let (x, y) = ((i % 20) as f32 - 9.5, (i / 20) as f32 - 5.5);
        let z = -4.0 - (i % 3) as f32 * 0.5;
        scene.add_light(point(Vec3::new(x * 0.25, y * 0.2, z), Vec3::ONE, 0.3, 1.0));
    }
    assert_eq!(prepare(&mut scene).lights.len(), 256);

    let clustered = draw(&mut gpu, &mut passes, &mut scene);
    passes.sum_all_lights(true);
    let reference = draw(&mut gpu, &mut passes, &mut scene);
    passes.sum_all_lights(false);
    assert_no_gpu_errors(&gpu);

    let error = mean_abs_error(&clustered, &reference);
    assert!(error < 0.01, "mean absolute error {error}");

    // The 20 lights make the image: without them it is far darker.
    for h in reaching {
        scene.remove_light(h);
    }
    let unlit = draw(&mut gpu, &mut passes, &mut scene);
    assert!(
        mean(&clustered) > mean(&unlit) + 0.1,
        "lit {} unlit {}",
        mean(&clustered),
        mean(&unlit)
    );
}

/// glTF's BRDF for a point light straight ahead of the surface, seen head-on: n, l, v, and h
/// coincide, so Fresnel is F0 and the visibility term is 1/4.
fn head_on(base: f32, roughness: f32, intensity: f32, distance: f32) -> f32 {
    let f0 = 0.04;
    let a2 = (roughness * roughness).powi(2);
    let distribution = 1.0 / (std::f32::consts::PI * a2);
    let diffuse = (1.0 - f0) * base / std::f32::consts::PI;
    (diffuse + f0 * distribution * 0.25) * intensity / (distance * distance)
}

// Groundwork for ENG-REN-001: tagged once its sample-model comparison runs.
#[test]
#[ignore = "device: GPU"]
fn a_point_light_shades_a_dielectric_as_gltf_brdf_gives() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    let (mut scene, wall) = with_mesh(&mut gpu, &mut passes, &quad(30.0, 20.0));
    let material = scene.add_material(Material {
        base_color: Vec4::new(0.5, 0.5, 0.5, 1.0),
        metallic: 0.0,
        roughness: 0.5,
        ..Material::default()
    });
    scene.add_instance(instance(wall, Vec3::new(0.0, 0.0, -5.0), material));
    scene.add_light(point(Vec3::new(0.0, 0.0, -4.0), Vec3::ONE, 1.0, 100.0));

    let image = draw_hdr(&mut gpu, &mut passes, &mut scene);
    assert_no_gpu_errors(&gpu);
    let center = ((OUTPUT.1 / 2) * OUTPUT.0 + OUTPUT.0 / 2) as usize * 4;
    let expected = head_on(0.5, 0.5, 1.0, 1.0);
    let got = image[center];
    assert!(
        (got - expected).abs() < 0.01 * expected,
        "{got} against {expected}"
    );
}

/// Whether the output's center pixel shows the instance: it is drawn emissive white.
fn center_drawn(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene) -> bool {
    let image = draw(gpu, passes, scene);
    image[((OUTPUT.1 / 2) * OUTPUT.0 + OUTPUT.0 / 2) as usize][0] > 128
}

// Groundwork for ENG-REN-001's alpha modes: tagged once its sample-model comparison runs.
#[test]
#[ignore = "device: GPU"]
fn masked_surfaces_are_drawn_where_alpha_reaches_the_cutoff() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    let (mut scene, wall) = with_mesh(&mut gpu, &mut passes, &quad(30.0, 20.0));
    let material = scene.add_material(Material::default());
    let h = scene.add_instance(instance(wall, Vec3::new(0.0, 0.0, -10.0), material));
    let mut drawn = |alpha: f32, mode: AlphaMode| {
        scene.update_material(
            material,
            Material {
                base_color: Vec4::new(1.0, 1.0, 1.0, alpha),
                emissive: Vec3::ONE,
                alpha: mode,
                ..Material::default()
            },
        );
        center_drawn(&mut gpu, &mut passes, &mut scene)
    };
    let mask = AlphaMode::Mask { cutoff: 0.5 };
    assert!(drawn(0.7, mask));
    assert!(!drawn(0.3, mask));
    assert!(drawn(0.3, AlphaMode::Opaque), "opaque ignores alpha");
    assert!(
        !drawn(1.0, AlphaMode::Blend),
        "blended surfaces wait for the transparent pass"
    );
    assert!(scene.instance(h).is_some());
    assert_no_gpu_errors(&gpu);
}

/// The motion vector at the output's center, in UV units.
fn center_motion(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene) -> Vec2 {
    let prepared = prepare(scene);
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, OUTPUT, &settings(), 0);
    let motion = passes.motion().unwrap().clone();
    let texels = read_f16(gpu, &motion, 2);
    let at = ((OUTPUT.1 / 2) * OUTPUT.0 + OUTPUT.0 / 2) as usize * 2;
    Vec2::new(texels[at], texels[at + 1])
}

fn move_to(scene: &mut Scene, h: InstanceHandle, at: Vec3) {
    let mut desc = scene.instance(h).unwrap().clone();
    desc.transform = Affine3A::from_translation(at);
    scene.update_instance(h, desc);
}

// Groundwork for ENG-REN-007: tagged once skinning, vegetation, and TAA exist.
#[test]
#[ignore = "device: GPU"]
fn the_prepass_writes_where_a_moved_surface_was_in_the_previous_frame() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    let (mut scene, wall) = with_mesh(&mut gpu, &mut passes, &quad(4.0, 4.0));
    let material = scene.add_material(Material::default());
    let h = scene.add_instance(instance(wall, Vec3::new(0.0, 0.0, -5.0), material));

    assert_eq!(
        center_motion(&mut gpu, &mut passes, &mut scene),
        Vec2::ZERO,
        "a new instance has no motion"
    );
    move_to(&mut scene, h, Vec3::new(0.5, 0.0, -5.0));
    let motion = center_motion(&mut gpu, &mut passes, &mut scene);
    // 0.5 m at 5 m, against the view's half-width of 5 · tan 30° · aspect.
    let expected = -0.5 / (2.0 * 5.0 * 30f32.to_radians().tan() * ASPECT);
    assert!(
        (motion.x - expected).abs() < 0.02 * expected.abs() && motion.y.abs() < 1e-3,
        "{motion} against {expected}"
    );
    assert_eq!(
        center_motion(&mut gpu, &mut passes, &mut scene),
        Vec2::ZERO,
        "standing still"
    );

    // A camera cut starts motion over.
    scene.camera.position.x = 0.5;
    scene.camera.cut = true;
    assert_eq!(center_motion(&mut gpu, &mut passes, &mut scene), Vec2::ZERO);
    assert_no_gpu_errors(&gpu);
}

#[test]
#[ignore = "device: GPU"]
fn a_replaced_or_removed_mesh_frees_its_buffers_after_its_frames() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    let (mut scene, wall) = with_mesh(&mut gpu, &mut passes, &quad(4.0, 4.0));
    let material = scene.add_material(Material {
        emissive: Vec3::ONE,
        ..Material::default()
    });
    scene.add_instance(instance(wall, Vec3::new(0.0, 0.0, -5.0), material));
    assert!(center_drawn(&mut gpu, &mut passes, &mut scene));
    assert_eq!(passes.main_view_draws(), 1);

    let before = gpu.pending_releases();
    passes.upload_mesh(&mut gpu, wall, &quad(8.0, 8.0));
    assert_eq!(gpu.pending_releases(), before + 2);
    assert!(
        center_drawn(&mut gpu, &mut passes, &mut scene),
        "the same instance draws the new mesh"
    );
    passes.remove_mesh(&mut gpu, wall);
    assert!(!center_drawn(&mut gpu, &mut passes, &mut scene));
    assert_eq!(passes.main_view_draws(), 0);
    assert_no_gpu_errors(&gpu);
}

/// A wall 10 m ahead, facing the camera, with this material.
fn decal_wall(gpu: &mut Gpu, passes: &mut Passes, material: Material) -> (Scene, MaterialHandle) {
    let (mut scene, wall) = with_mesh(gpu, passes, &quad(30.0, 20.0));
    let h = scene.add_material(material);
    scene.add_instance(instance(wall, Vec3::new(0.0, 0.0, -10.0), h));
    (scene, h)
}

fn grey(base: f32, roughness: f32) -> Material {
    Material {
        base_color: Vec4::new(base, base, base, 1.0),
        metallic: 0.0,
        roughness,
        ..Material::default()
    }
}

/// A 4 m decal box on the wall, projecting onto it.
fn dark_decal() -> Decal {
    Decal {
        position: Vec3::new(0.0, 0.0, -10.0),
        size: Vec3::new(4.0, 4.0, 1.0),
        base_color: Vec4::new(0.2, 0.2, 0.2, 1.0),
        roughness: 0.3,
        ..Decal::default()
    }
}

/// The 3D image's RGB values in the central 40 × 40 pixels, which the decal covers.
fn decal_area(image: &[f32]) -> Vec<f32> {
    let (cx, cy) = (OUTPUT.0 / 2, OUTPUT.1 / 2);
    let mut out = Vec::new();
    for y in cy - 20..cy + 20 {
        for x in cx - 20..cx + 20 {
            let at = (y * OUTPUT.0 + x) as usize * 4;
            out.extend_from_slice(&image[at..at + 3]);
        }
    }
    out
}

/// The largest per-value difference of `a` from `b`, relative to `b`.
fn worst_relative(a: &[f32], b: &[f32]) -> f32 {
    a.iter()
        .zip(b)
        .map(|(x, y)| (x - y).abs() / y.abs().max(1e-6))
        .fold(0.0, f32::max)
}

/// Draws the wall with each light position in turn and returns its decal area per position.
fn lit_across(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene) -> Vec<Vec<f32>> {
    let mut out = Vec::new();
    for x in [-3.0, -1.0, 0.5, 2.0] {
        let h = scene.add_light(point(Vec3::new(x, 0.5, -9.0), Vec3::ONE, 3.0, 8.0));
        out.push(decal_area(&draw_hdr(gpu, passes, scene)));
        scene.remove_light(h);
    }
    out
}

// req: ENG-REN-035
#[test]
#[ignore = "device: GPU"]
fn a_decal_changes_the_surface_which_is_then_lit_like_it() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));

    // The wall as the decal should leave it: its base color and roughness.
    let (mut scene, _) = decal_wall(&mut gpu, &mut passes, grey(0.2, 0.3));
    let reference = lit_across(&mut gpu, &mut passes, &mut scene);
    let (mut scene, _) = decal_wall(&mut gpu, &mut passes, grey(0.8, 0.6));
    let plain = lit_across(&mut gpu, &mut passes, &mut scene);
    scene.add_decal(dark_decal());
    let decaled = lit_across(&mut gpu, &mut passes, &mut scene);
    // A custom-material wall, which receives decals through the engine's lighting function.
    let mirror = passes
        .register_material_shader(&mut gpu, &crate::custom::tests::mirror_shader())
        .unwrap();
    let custom = crate::custom::tests::mirrored(mirror, grey(0.8, 0.6));
    let (mut scene, _) = decal_wall(&mut gpu, &mut passes, custom);
    scene.add_decal(dark_decal());
    let custom_decaled = lit_across(&mut gpu, &mut passes, &mut scene);
    assert_no_gpu_errors(&gpu);
    for decaled in [decaled, custom_decaled] {
        for ((got, want), before) in decaled.iter().zip(&reference).zip(&plain) {
            let error = worst_relative(got, want);
            assert!(error < 0.01, "worst per-pixel error {error}");
            let (sum_got, sum_before): (f32, f32) = (got.iter().sum(), before.iter().sum());
            assert!(sum_got < 0.5 * sum_before, "{sum_got} against {sum_before}");
        }
    }

    // A material that opts out shows no change.
    let (mut scene, _) = decal_wall(
        &mut gpu,
        &mut passes,
        Material {
            receives_decals: false,
            ..grey(0.8, 0.6)
        },
    );
    scene.add_decal(dark_decal());
    let opted_out = lit_across(&mut gpu, &mut passes, &mut scene);
    assert_no_gpu_errors(&gpu);
    for (got, want) in opted_out.iter().zip(&plain) {
        assert_eq!(worst_relative(got, want), 0.0);
    }
}

// req: ENG-REN-035
#[test]
#[ignore = "device: GPU"]
fn a_decal_bends_the_surface_normal_toward_its_own() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    let (mut scene, _) = decal_wall(&mut gpu, &mut passes, grey(0.8, 0.6));
    // A light far off to the right, which the flat wall barely faces.
    let light = scene.add_light(point(Vec3::new(6.0, 0.0, -9.5), Vec3::ONE, 20.0, 20.0));
    let flat = decal_area(&draw_hdr(&mut gpu, &mut passes, &mut scene));
    let tilted = |x: f32| Decal {
        base_color: Vec4::new(0.8, 0.8, 0.8, 1.0),
        roughness: 0.6,
        normal: Vec3::new(x, 0.0, 1.0),
        ..dark_decal()
    };
    let toward = scene.add_decal(tilted(1.0));
    let bent = decal_area(&draw_hdr(&mut gpu, &mut passes, &mut scene));
    scene.remove_decal(toward);
    scene.add_decal(tilted(-1.0));
    let away = decal_area(&draw_hdr(&mut gpu, &mut passes, &mut scene));
    scene.remove_light(light);
    assert_no_gpu_errors(&gpu);
    let sum = |v: &[f32]| v.iter().sum::<f32>();
    assert!(
        sum(&bent) > 1.5 * sum(&flat) && sum(&away) < 0.75 * sum(&flat),
        "toward {} flat {} away {}",
        sum(&bent),
        sum(&flat),
        sum(&away)
    );
}

// req: ENG-REN-036
#[test]
#[ignore = "device: GPU"]
fn a_run_time_decal_fades_out_over_its_fade_time() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    let light = point(Vec3::new(0.5, 0.5, -9.0), Vec3::ONE, 3.0, 8.0);
    let area = |gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene| {
        decal_area(&draw_hdr(gpu, passes, scene))
    };
    let mut reference = Vec::new();
    for base in [0.2, 0.5] {
        let (mut scene, _) = decal_wall(&mut gpu, &mut passes, grey(base, 0.3));
        scene.add_light(light.clone());
        reference.push(area(&mut gpu, &mut passes, &mut scene));
    }

    let (mut scene, _) = decal_wall(&mut gpu, &mut passes, grey(0.8, 0.3));
    scene.add_light(light);
    scene.simulated_seconds = 5.0;
    let hit = scene.spawn_decal(
        Decal {
            roughness: 0.3,
            ..dark_decal()
        },
        10.0,
    );
    let at_once = area(&mut gpu, &mut passes, &mut scene);
    let halfway = area(&mut gpu, &mut passes, &mut scene);
    let unmarked = {
        let (mut plain, _) = decal_wall(&mut gpu, &mut passes, grey(0.8, 0.3));
        plain.add_light(point(Vec3::new(0.5, 0.5, -9.0), Vec3::ONE, 3.0, 8.0));
        area(&mut gpu, &mut passes, &mut plain)
    };
    let gone = area(&mut gpu, &mut passes, &mut scene);
    assert_no_gpu_errors(&gpu);
    assert!(
        worst_relative(&at_once, &reference[0]) < 0.01,
        "visible at once"
    );
    assert!(
        worst_relative(&halfway, &reference[1]) < 0.01,
        "half faded after 5 s"
    );
    assert!(!scene.has_decal(hit));
    assert_eq!(worst_relative(&gone, &unmarked), 0.0, "gone after 10 s");
}
