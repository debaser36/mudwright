use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mudwright_core::Timers;
use mudwright_core::math::{Quat, Vec3, Vec4};

use super::{GPU_PASSES, GpuPass, MainPart, RenderTimers};
use crate::gpu::Gpu;
use crate::material::Material;
use crate::opaque::tests::{ASPECT, OUTPUT, instance, point, quad, settings, with_mesh};
use crate::passes::Passes;
use crate::scene::Scene;
use crate::testing::{assert_no_gpu_errors, gpu};

fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "mudwright-render-timing-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// The only capture in `root`'s captures folder: its header and rows.
fn capture(root: &Path) -> (Vec<String>, Vec<Vec<f64>>) {
    let folder = root.join("captures");
    let file = std::fs::read_dir(&folder)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let text = std::fs::read_to_string(file).unwrap();
    let mut lines = text.lines();
    let header = lines
        .next()
        .unwrap()
        .split(',')
        .map(str::to_owned)
        .collect();
    let rows = lines
        .map(|l| l.split(',').map(|v| v.parse().unwrap()).collect())
        .collect();
    (header, rows)
}

/// The mean of column `name` over a capture's rows, in milliseconds.
fn mean(header: &[String], rows: &[Vec<f64>], name: &str) -> f64 {
    let i = header.iter().position(|c| c == name).unwrap();
    rows.iter().map(|r| r[i]).sum::<f64>() / rows.len() as f64
}

// req: ENG-REN-039, ENG-REN-052
#[test]
fn render_has_a_column_and_a_budget_for_every_row_of_both_budget_tables() {
    let gpu: Duration = GpuPass::ALL.iter().map(|p| p.budget()).sum();
    assert_eq!(gpu, Duration::from_micros(13_500));
    let main: Duration = MainPart::ALL.iter().map(|p| p.budget()).sum();
    assert_eq!(main, Duration::from_millis(4));
    assert_eq!(
        GpuPass::OpaqueShading.budget(),
        Duration::from_micros(4_500)
    );

    let mut timers = Timers::new(dir("columns"));
    assert!(RenderTimers::register(&mut timers).is_some());
    let columns: Vec<&str> = GpuPass::ALL
        .iter()
        .map(|p| p.column())
        .chain(MainPart::ALL.iter().map(|p| p.column()))
        .collect();
    assert_eq!(timers.detail_columns(), columns);
    assert_eq!(columns.iter().collect::<HashSet<_>>().len(), GPU_PASSES + 3);
}

/// A village street: a ground and two house fronts.
fn street(gpu: &mut Gpu, passes: &mut Passes) -> Scene {
    let (mut scene, wall) = with_mesh(gpu, passes, &quad(60.0, 40.0));
    let material = scene.add_material(Material {
        base_color: Vec4::new(0.7, 0.65, 0.6, 1.0),
        roughness: 0.7,
        ..Material::default()
    });
    scene.add_instance(instance(wall, Vec3::new(0.0, 0.0, -20.0), material));
    let mut ground = instance(wall, Vec3::new(0.0, -3.0, -10.0), material);
    ground.transform = mudwright_core::math::Affine3A::from_rotation_translation(
        Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
        Vec3::new(0.0, -3.0, -10.0),
    );
    scene.add_instance(ground);
    scene
}

/// Draws `frames` frames of `scene` and returns the GPU's frame number after them.
fn draw(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene, frames: usize) -> u64 {
    for _ in 0..frames {
        scene.frame_seconds = 1.0 / 60.0;
        let prepared = scene.prepare(ASPECT, &settings());
        gpu.begin_frame();
        passes.draw_world(gpu, scene, &prepared, OUTPUT, &settings(), 0);
    }
    gpu.frame()
}

// req: ENG-REN-039
#[test]
#[ignore = "device: GPU"]
fn each_pass_s_gpu_time_is_read_back_without_waiting_and_shown_by_the_timers() {
    let mut gpu = gpu();
    assert!(
        gpu.has_timestamps(),
        "the reference GPU has timestamp queries"
    );
    let mut passes = Passes::new(&mut gpu);
    let mut scene = street(&mut gpu, &mut passes);
    scene.add_light(point(Vec3::new(0.0, 0.0, -15.0), Vec3::ONE, 50.0, 20.0));
    assert_eq!(
        passes.gpu_times(),
        None,
        "nothing read back before the first frame"
    );

    let root = dir("gpu");
    let mut timers = Timers::new(&root);
    let render = RenderTimers::register(&mut timers).unwrap();
    assert!(timers.start_capture(8));
    let mut read = 0;
    for _ in 0..8 {
        timers.begin_frame();
        let frame = draw(&mut gpu, &mut passes, &mut scene, 1);
        if let Some(times) = passes.gpu_times() {
            assert!(times.frame < frame, "an earlier frame's times");
            render.add_gpu(&mut timers, &times);
            read += 1;
        }
        timers.end_frame();
    }
    assert_no_gpu_errors(&gpu);
    assert!(
        read >= 4,
        "the readback lags at most a few frames: {read} of 8"
    );
    let times = passes.gpu_times().unwrap();
    for pass in [
        GpuPass::Shadows,
        GpuPass::Prepass,
        GpuPass::Clusters,
        GpuPass::OpaqueShading,
        GpuPass::Post,
    ] {
        assert!(times.pass(pass) > Duration::ZERO, "{pass:?} has a GPU time");
    }
    assert_eq!(
        times.pass(GpuPass::Uploads),
        Duration::ZERO,
        "skinning runs outside the frame's commands"
    );

    let (header, rows) = capture(&root);
    assert_eq!(rows.len(), 8);
    for pass in [GpuPass::Prepass, GpuPass::OpaqueShading, GpuPass::Post] {
        assert!(mean(&header, &rows, pass.column()) > 0.0, "{pass:?}");
    }
}

// req: ENG-REN-043
#[test]
#[ignore = "device: GPU"]
fn opaque_shading_has_a_gpu_time_with_256_lights_in_view_and_none_left_out() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = street(&mut gpu, &mut passes);
    // 256 lights in front of the house front at -20 m, 16 rows of 16, each reaching 1 m.
    for i in 0..256 {
        let (x, y) = ((i % 16) as f32 - 7.5, (i / 16) as f32 - 7.5);
        let at = Vec3::new(x, y * 0.6, -12.0);
        scene.add_light(point(at, Vec3::new(1.0, 0.8, 0.6), 0.5, 1.0));
    }
    assert_eq!(scene.prepare(ASPECT, &settings()).lights.len(), 256);

    draw(&mut gpu, &mut passes, &mut scene, 6);
    assert_no_gpu_errors(&gpu);
    assert_eq!(
        passes.cluster_overflow(),
        [],
        "no cluster holds more than 64 lights"
    );
    let times = passes.gpu_times().unwrap();
    assert!(times.pass(GpuPass::OpaqueShading) > Duration::ZERO);
}

// req: ENG-REN-052
#[test]
fn render_s_main_thread_parts_are_shown_by_the_per_phase_timers() {
    let root = dir("main");
    let mut timers = Timers::new(&root);
    let render = RenderTimers::register(&mut timers).unwrap();
    let mut scene = Scene::new();
    let mesh = scene.add_mesh(quad(1.0, 1.0).info());
    let material = scene.add_material(Material::default());
    for i in 0..500 {
        let at = Vec3::new(
            (i % 25) as f32 * 2.0 - 25.0,
            0.0,
            -5.0 - (i / 25) as f32 * 2.0,
        );
        scene.add_instance(instance(mesh, at, material));
    }

    assert!(timers.start_capture(10));
    let mut submit = Duration::ZERO;
    for _ in 0..10 {
        timers.begin_frame();
        render.add(&mut timers, MainPart::Extract, Duration::from_micros(900));
        render.add(
            &mut timers,
            MainPart::WantedLevels,
            Duration::from_micros(200),
        );
        // Culling and sorting: the CPU side of the frame.
        let start = Instant::now();
        let prepared = scene.prepare(ASPECT, &settings());
        let took = start.elapsed();
        assert!(!prepared.main.is_empty());
        render.add(&mut timers, MainPart::Submit, took);
        submit += took;
        timers.end_frame();
    }
    let (header, rows) = capture(&root);
    assert_eq!(rows.len(), 10);
    assert!((mean(&header, &rows, "render_extract") - 0.9).abs() < 1e-9);
    assert!((mean(&header, &rows, "wanted_levels") - 0.2).abs() < 1e-9);
    let expected = submit.as_secs_f64() * 1_000.0 / 10.0;
    assert!((mean(&header, &rows, "render_submit") - expected).abs() < 0.001);
    // The GPU columns stay zero in frames that add no GPU times.
    assert_eq!(mean(&header, &rows, "gpu_opaque"), 0.0);
}
