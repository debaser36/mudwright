use mudwright_core::math::{Vec2, Vec3, Vec4};

use crate::custom::MaterialShader;
use crate::custom::tests::{mirror_shader, mirrored};
use crate::draw2d::{DrawList2d, Rect2d, Texture2d};
use crate::frame::{Particle, ParticleBatch, RibbonBatch, RibbonPoint};
use crate::gpu::{Gpu, GpuOptions, PipelineCacheState};
use crate::material::{AlphaMode, Material};
use crate::mesh::MeshData;
use crate::opaque::tests::{instance, point, with_mesh};
use crate::passes::Passes;
use crate::scene::{Decal, Scene};
use crate::settings::{AntiAliasing, GraphicsSettings, Preset};
use crate::testing::{assert_no_gpu_errors, gpu};

/// A scene that uses every pass: an opaque, a masked, a blended, and a custom-shaded cube
/// casting shadows, a shadowed point light, a decal, particles, and a ribbon.
fn busy_scene(gpu: &mut Gpu, passes: &mut Passes, shader: crate::CustomMaterialId) -> Scene {
    let (mut scene, mesh) = with_mesh(gpu, passes, &MeshData::placeholder());
    let materials = [
        Material::default(),
        Material {
            alpha: AlphaMode::Mask { cutoff: 0.5 },
            ..Material::default()
        },
        Material {
            alpha: AlphaMode::Blend,
            base_color: Vec4::new(1.0, 1.0, 1.0, 0.5),
            ..Material::default()
        },
        mirrored(shader, Material::default()),
    ];
    for (i, m) in materials.into_iter().enumerate() {
        let material = scene.add_material(m);
        let mut cube = instance(mesh, Vec3::new(i as f32 - 1.5, 0.0, -4.0), material);
        cube.casts_shadows = true;
        scene.add_instance(cube);
    }
    let mut light = point(Vec3::new(0.0, 1.0, -3.0), Vec3::ONE, 50.0, 5.0);
    light.casts_shadows = true;
    scene.add_light(light);
    scene.add_decal(Decal {
        position: Vec3::new(0.0, 0.0, -3.5),
        ..Decal::default()
    });
    let glow = scene.add_material(Material {
        alpha: AlphaMode::Blend,
        emissive: Vec3::ONE,
        ..Material::default()
    });
    scene.add_instance(instance(mesh, Vec3::new(0.0, 2.0, -6.0), glow));
    scene
}

/// Draws one frame of `scene` with particles, a ribbon, and a 2D panel.
fn frame(
    gpu: &mut Gpu,
    passes: &mut Passes,
    scene: &mut Scene,
    output: (u32, u32),
    settings: &GraphicsSettings,
) {
    let color = Vec4::new(1.0, 0.5, 0.2, 0.5);
    assert!(scene.submit_particles(ParticleBatch {
        particles: vec![Particle {
            position: Vec3::new(0.5, 0.5, -2.0),
            size: 0.3,
            color,
        }],
        material: None,
    }));
    let at = |x: f32| RibbonPoint {
        position: Vec3::new(x, -0.5, -2.5),
        width: 0.1,
        color,
    };
    assert!(scene.submit_ribbons(RibbonBatch {
        strips: vec![vec![at(-1.0), at(0.0), at(1.0)]],
        material: None,
    }));
    let mut list = DrawList2d::new();
    let panel = Rect2d::new(Vec2::ZERO, Vec2::new(40.0, 20.0));
    list.quad(panel, Rect2d::UNIT, [40, 40, 40, 200], Texture2d::None);
    passes.submit_2d(list);
    let prepared = scene.prepare(output.0 as f32 / output.1 as f32, settings);
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, output, settings, 0);
}

// req: ENG-REN-030
#[test]
#[ignore = "device: GPU"]
fn after_boot_only_a_reloaded_shader_creates_pipelines() {
    let mut gpu = gpu();
    // Boot: the passes and the game's custom material shaders.
    let mut passes = Passes::new(&mut gpu);
    let shader = passes
        .register_material_shader(&mut gpu, &mirror_shader())
        .unwrap();
    let boot = gpu.pipelines_created();
    assert!(boot > 0);

    // Play: every preset and anti-aliasing mode, both vsync values, render scales, effects
    // switched off and on, and output sizes, each drawn twice.
    let mut scene = busy_scene(&mut gpu, &mut passes, shader);
    let mut variants = Vec::new();
    for preset in Preset::ALL {
        for vsync in [true, false] {
            variants.push(GraphicsSettings::preset_values(preset, vsync));
        }
    }
    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Smaa, AntiAliasing::Taa] {
        variants.push(GraphicsSettings {
            anti_aliasing,
            render_scale: 50,
            ssao: false,
            bloom: false,
            shadow_cascades: 1,
            shadowed_local_lights: 0,
            ..GraphicsSettings::default()
        });
    }
    for (i, settings) in variants.iter().enumerate() {
        let output = if i % 2 == 0 { (320, 180) } else { (200, 150) };
        for _ in 0..2 {
            frame(&mut gpu, &mut passes, &mut scene, output, settings);
        }
        // Without world geometry, as in a loading screen.
        gpu.begin_frame();
        passes.draw(&mut gpu, output, settings, 1);
    }
    gpu.wait_idle();
    assert_eq!(gpu.pipelines_created(), boot, "no pipeline after Boot");

    // A hot-reloaded shader recreates its own pipelines, and nothing else does.
    let MaterialShader { source, .. } = mirror_shader();
    assert!(
        passes
            .reload_material_shader(&mut gpu, shader, &source)
            .unwrap()
    );
    let reloaded = gpu.pipelines_created();
    assert!(reloaded > boot);
    frame(
        &mut gpu,
        &mut passes,
        &mut scene,
        (320, 180),
        &GraphicsSettings::default(),
    );
    gpu.wait_idle();
    assert_eq!(gpu.pipelines_created(), reloaded);
    assert_no_gpu_errors(&gpu);
}

// req: ENG-REN-031
#[test]
#[ignore = "device: GPU"]
fn boot_after_an_earlier_launch_reads_the_pipeline_cache() {
    let dir =
        std::env::temp_dir().join(format!("mudwright-render-pipelines-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let launch = || {
        crate::testing::gpu_with(GpuOptions {
            validation: true,
            pipeline_cache: Some(dir.clone()),
            ..GpuOptions::default()
        })
    };

    // The first launch has no cache file and writes one after Boot.
    let mut first = launch();
    assert_eq!(first.pipeline_cache(), PipelineCacheState::Empty);
    drop(Passes::new(&mut first));
    assert!(first.pipeline_time() > std::time::Duration::ZERO);
    assert!(first.save_pipeline_cache());
    assert_no_gpu_errors(&first);
    drop(first);
    let files: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
    assert_eq!(files.len(), 1, "one cache file, no temporary left");

    // The next launch reads it, and its pipelines draw.
    let mut second = launch();
    assert_eq!(second.pipeline_cache(), PipelineCacheState::Loaded);
    let mut passes = Passes::new(&mut second);
    second.begin_frame();
    passes.draw(&mut second, (64, 64), &GraphicsSettings::default(), 0);
    second.wait_idle();
    assert_no_gpu_errors(&second);
    drop(passes);
    drop(second);

    // A damaged file is discarded, and the cache is rebuilt and written again.
    let file = std::fs::read_dir(&dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut bytes = std::fs::read(&file).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    std::fs::write(&file, &bytes).unwrap();
    let mut third = launch();
    assert_eq!(third.pipeline_cache(), PipelineCacheState::Discarded);
    drop(Passes::new(&mut third));
    assert!(third.save_pipeline_cache());
    drop(third);
    assert_eq!(launch().pipeline_cache(), PipelineCacheState::Loaded);

    // Without a cache directory there is no cache.
    let none = gpu();
    assert_eq!(none.pipeline_cache(), PipelineCacheState::Off);
    assert!(!none.save_pipeline_cache());
    let _ = std::fs::remove_dir_all(&dir);
}
