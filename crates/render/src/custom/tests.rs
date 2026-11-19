use std::f32::consts::FRAC_PI_2;
use std::sync::Arc;

use mudwright_core::math::{Affine3A, Quat, Vec3, Vec4};

use super::{CustomMaterialId, MaterialShader, ShaderError, validate};
use crate::gpu::Gpu;
use crate::material::{CustomMaterial, Material};
use crate::opaque::SHADER;
use crate::opaque::tests::{ASPECT, OUTPUT, instance, point, quad, settings, with_mesh};
use crate::passes::Passes;
use crate::scene::{InteriorVolume, Scene};
use crate::settings::AntiAliasing;
use crate::sky::{Body, TimeOfDay};
use crate::testing::{assert_no_gpu_errors, gpu, read_rgba8, take_errors};

/// A custom material that gives the standard material's result through the engine's lighting
/// function, with its surface from its parameters: base color, emissive and metallic, and
/// roughness.
pub(crate) const MIRROR: &str = "\
fn material_normal(m: MaterialInput) -> vec3<f32> {
    return m.normal;
}

fn material_color(m: MaterialInput) -> vec3<f32> {
    var s = standard_surface(m);
    s.base_color = m.params[0];
    s.emissive = m.params[1].rgb;
    s.metallic = m.params[1].w;
    s.roughness = m.params[2].x;
    return light_surface(m, s);
}
";

pub(crate) fn mirror_shader() -> MaterialShader {
    MaterialShader {
        file: "materials/mirror.wgsl".into(),
        source: MIRROR.into(),
    }
}

/// `m` drawn by the mirror shader `shader`: its factors move into the parameters, and the
/// standard factors become ones that would look different.
pub(crate) fn mirrored(shader: CustomMaterialId, m: Material) -> Material {
    Material {
        base_color: Vec4::new(1.0, 0.0, 1.0, 1.0),
        metallic: 1.0,
        roughness: 1.0,
        emissive: Vec3::ZERO,
        custom: Some(CustomMaterial {
            shader,
            params: [
                m.base_color,
                m.emissive.extend(m.metallic),
                Vec4::new(m.roughness, 0.0, 0.0, 0.0),
                Vec4::ZERO,
            ],
        }),
        ..m
    }
}

fn shader(source: &str) -> MaterialShader {
    MaterialShader {
        file: "materials/test.wgsl".into(),
        source: source.into(),
    }
}

#[test]
fn the_mirror_material_compiles_against_the_engines_interface() {
    assert_eq!(validate(SHADER, &mirror_shader()), Ok(()));
}

// req: ENG-REN-068
#[test]
fn a_syntax_error_names_the_materials_file_line_and_column() {
    let broken = MIRROR.replace(
        "s.roughness = m.params[2].x;",
        "s.roughness = m.params[2].x);",
    );
    let e = validate(SHADER, &shader(&broken)).unwrap_err();
    assert_eq!(
        (e.file.as_str(), e.line, e.column),
        ("materials/test.wgsl", 10, 32),
        "{e}"
    );

    let unknown = MIRROR.replace("return m.normal;", "return m.normal * bogus;");
    let e = validate(SHADER, &shader(&unknown)).unwrap_err();
    assert_eq!((e.line, e.column), (2, 23), "{e}");
}

#[test]
fn a_missing_function_is_placed_after_the_files_last_line() {
    let only_normal =
        "fn material_normal(m: MaterialInput) -> vec3<f32> {\n    return m.normal;\n}";
    let e = validate(SHADER, &shader(only_normal)).unwrap_err();
    assert_eq!(e.line, 4, "{e}");
    assert!(e.message.contains("material_color"), "{e}");
}

/// A floor at y = 0 seen straight down from 4 m, the screen's x along the world's x, under
/// the noon sun. A roof 8 m up and out of view shades `x` in [-3, 0]; a point light lights
/// the floor around `(1, 0, 0)`; an interior volume without the directional light covers `x`
/// in [2.5, 4.5]. Fog of density 0.05 per meter covers it in part.
fn lit_floor(gpu: &mut Gpu, passes: &mut Passes, material: Material) -> Scene {
    let (mut scene, floor) = with_mesh(gpu, passes, &quad(40.0, 40.0));
    let h = scene.add_material(material);
    let mut desc = instance(floor, Vec3::ZERO, h);
    desc.transform = Affine3A::from_quat(Quat::from_rotation_x(-FRAC_PI_2));
    scene.add_instance(desc);
    scene.camera.position = Vec3::new(0.0, 4.0, 0.0);
    scene.camera.rotation = Quat::from_rotation_x(-FRAC_PI_2);
    scene.time = TimeOfDay {
        day: 0,
        fraction: 0.5,
    };
    scene.weather.fog_density = 0.05;
    let sun = scene.prepare(ASPECT, &settings()).sky.light.unwrap();
    assert_eq!(sun.body, Body::Sun);

    let roof_data = quad(3.0, 40.0);
    let roof = scene.add_mesh(roof_data.info());
    passes.upload_mesh(gpu, roof, &roof_data);
    let center = Vec3::new(-1.5, 0.0, 0.0) + sun.toward * (8.0 / sun.toward.y);
    let mut desc = instance(roof, center, h);
    desc.transform = Affine3A::from_rotation_translation(Quat::from_rotation_x(-FRAC_PI_2), center);
    desc.casts_shadows = true;
    scene.add_instance(desc);

    scene.add_light(point(Vec3::new(1.0, 0.5, 0.0), Vec3::ONE, 20_000.0, 2.0));
    scene.add_volume(InteriorVolume {
        position: Vec3::new(3.5, 0.0, 0.0),
        rotation: Quat::IDENTITY,
        size: Vec3::new(2.0, 4.0, 40.0),
        ambient_color: Vec3::ONE,
        ambient_intensity: 3_000.0,
        exposure_bias: 0.0,
        directional_off: true,
        entry: Arc::from("place"),
        index: 0,
    });
    scene
}

fn floor_material() -> Material {
    Material {
        base_color: Vec4::new(0.6, 0.6, 0.6, 1.0),
        metallic: 0.0,
        roughness: 0.5,
        ..Material::default()
    }
}

/// Draws `frames` frames with this anti-aliasing mode and returns the last output image.
fn draw(
    gpu: &mut Gpu,
    passes: &mut Passes,
    scene: &mut Scene,
    anti_aliasing: AntiAliasing,
    frames: usize,
) -> Vec<[u8; 4]> {
    let settings = crate::settings::GraphicsSettings {
        anti_aliasing,
        ..settings()
    };
    for _ in 0..frames {
        let prepared = scene.prepare(ASPECT, &settings);
        gpu.begin_frame();
        passes.draw_world(gpu, scene, &prepared, OUTPUT, &settings, 0);
    }
    let output = passes.output(0).unwrap().clone();
    read_rgba8(gpu, &output)
}

/// A fresh set of passes with the mirror shader registered and a fixed exposure.
fn passes_with_mirror(gpu: &mut Gpu) -> (Passes, CustomMaterialId) {
    let mut passes = Passes::new(gpu);
    passes.fix_exposure(Some(2e-5));
    let id = passes
        .register_material_shader(gpu, &mirror_shader())
        .unwrap();
    (passes, id)
}

/// The output pixel that shows the floor point `(x, 0, z)`.
fn at(scene: &Scene, x: f32, z: f32) -> usize {
    let clip = crate::opaque::view_proj(&scene.camera, ASPECT) * Vec4::new(x, 0.0, z, 1.0);
    let (u, v) = (clip.x / clip.w * 0.5 + 0.5, 0.5 - clip.y / clip.w * 0.5);
    let (w, h) = OUTPUT;
    let px = ((u * w as f32) as usize).min(w as usize - 1);
    let py = ((v * h as f32) as usize).min(h as usize - 1);
    py * w as usize + px
}

fn luminance(p: [u8; 4]) -> f32 {
    0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2])
}

fn mean_abs_error(a: &[[u8; 4]], b: &[[u8; 4]]) -> f64 {
    let sum: f64 = a
        .iter()
        .zip(b)
        .flat_map(|(p, q)| (0..3).map(move |c| f64::from(p[c].abs_diff(q[c])) / 255.0))
        .sum();
    sum / (a.len() * 3) as f64
}

// req: ENG-REN-008
#[test]
#[ignore = "device: GPU"]
fn a_custom_material_through_the_lighting_function_renders_like_the_standard_one() {
    let mut gpu = gpu();
    for mode in [AntiAliasing::Off, AntiAliasing::Smaa, AntiAliasing::Taa] {
        let (mut passes, _) = passes_with_mirror(&mut gpu);
        let mut scene = lit_floor(&mut gpu, &mut passes, floor_material());
        let standard = draw(&mut gpu, &mut passes, &mut scene, mode, 4);

        let (mut passes, id) = passes_with_mirror(&mut gpu);
        let mut scene = lit_floor(&mut gpu, &mut passes, mirrored(id, floor_material()));
        let custom = draw(&mut gpu, &mut passes, &mut scene, mode, 4);
        assert_no_gpu_errors(&gpu);

        // The scene shows each feature: the roof's shadow, the local light, the volume that
        // switches the directional light off, and the fog.
        let l = |x, z| luminance(standard[at(&scene, x, z)]);
        assert!(l(-1.5, 0.0) < 0.5 * l(-3.7, 0.0), "shadow");
        assert!(l(1.0, 0.0) > 1.2 * l(1.0, -2.1), "local light");
        assert!(l(3.5, 0.0) < 0.5 * l(-3.7, 0.0), "interior volume");
        let (mut clear_passes, _) = passes_with_mirror(&mut gpu);
        let mut clear = lit_floor(&mut gpu, &mut clear_passes, floor_material());
        clear.weather.fog_density = 0.0;
        let unfogged = draw(&mut gpu, &mut clear_passes, &mut clear, mode, 4);
        let fog = mean_abs_error(&standard, &unfogged);
        assert!(fog > 0.01, "{mode:?}: fog changes the image by {fog}");

        let error = mean_abs_error(&custom, &standard);
        assert!(error < 0.005, "{mode:?}: mean absolute error {error}");
    }

    // The custom shader really draws it: its own parameters show, not the standard factors.
    let (mut passes, id) = passes_with_mirror(&mut gpu);
    let darker = Material {
        base_color: Vec4::new(0.2, 0.2, 0.2, 1.0),
        ..floor_material()
    };
    let mut scene = lit_floor(&mut gpu, &mut passes, mirrored(id, darker));
    let dark = draw(&mut gpu, &mut passes, &mut scene, AntiAliasing::Off, 1);
    let mut scene = lit_floor(&mut gpu, &mut passes, mirrored(id, floor_material()));
    let light = draw(&mut gpu, &mut passes, &mut scene, AntiAliasing::Off, 1);
    assert_no_gpu_errors(&gpu);
    assert!(mean_abs_error(&dark, &light) > 0.05);
}

// Applying the change when the file is saved needs the shader file watched in a development
// build (`later:M22` in impl/deferred.toml).
// req: ENG-REN-032
#[test]
#[ignore = "device: GPU"]
fn a_reloaded_material_shader_changes_the_next_frame() {
    let mut gpu = gpu();
    let (mut passes, id) = passes_with_mirror(&mut gpu);
    let mut scene = lit_floor(&mut gpu, &mut passes, mirrored(id, floor_material()));
    let before = draw(&mut gpu, &mut passes, &mut scene, AntiAliasing::Off, 1);
    let halved = MIRROR.replace(
        "s.base_color = m.params[0];",
        "s.base_color = m.params[0] * 0.5;",
    );
    assert_eq!(
        passes.reload_material_shader(&mut gpu, id, &halved),
        Ok(true)
    );
    let after = draw(&mut gpu, &mut passes, &mut scene, AntiAliasing::Off, 1);
    assert_no_gpu_errors(&gpu);
    let mean = |image: &[[u8; 4]]| image.iter().map(|&p| luminance(p)).sum::<f32>();
    assert!(mean(&after) < 0.9 * mean(&before));
}

// Saving the file needs the shader file watched in a development build (`later:M22` in
// impl/deferred.toml).
// req: ENG-REN-068
#[test]
#[ignore = "device: GPU"]
fn a_reloaded_shader_that_fails_to_compile_keeps_the_image_and_logs_one_error() {
    let mut gpu = gpu();
    let (mut passes, id) = passes_with_mirror(&mut gpu);
    let mut scene = lit_floor(&mut gpu, &mut passes, mirrored(id, floor_material()));
    let before = draw(&mut gpu, &mut passes, &mut scene, AntiAliasing::Off, 1);
    let broken = MIRROR.replace(
        "s.roughness = m.params[2].x;",
        "s.roughness = m.params[2].x);",
    );
    let result = passes.reload_material_shader(&mut gpu, id, &broken);
    let after = draw(&mut gpu, &mut passes, &mut scene, AntiAliasing::Off, 1);
    let Err(ShaderError {
        file, line, column, ..
    }) = result
    else {
        panic!("the broken shader compiled");
    };
    assert_eq!(
        (file.as_str(), line, column),
        ("materials/mirror.wgsl", 10, 32)
    );
    let logged = take_errors("mudwright_render");
    assert_eq!(logged.len(), 1, "{logged:#?}");
    assert!(
        logged[0].contains("materials/mirror.wgsl:10:32"),
        "{}",
        logged[0]
    );
    assert_no_gpu_errors(&gpu);
    assert_eq!(after, before);
}
