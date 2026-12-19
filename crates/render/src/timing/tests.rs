use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mudwright_core::Timers;
use mudwright_core::math::{Quat, Vec3, Vec4};

use std::sync::Arc;

use mudwright_terrain::testkit::{fractal, shaped};

use super::{
    GPU_PASSES, GpuPass, GpuTimes, MainPart, RenderTimers, Span, TerrainShare, pass_spans,
};
use crate::gpu::Gpu;
use crate::material::Material;
use crate::opaque::cover_tests::{scene_with_tufts, tufted};
use crate::opaque::tests::{ASPECT, OUTPUT, instance, point, quad, settings, with_mesh};
use crate::passes::Passes;
use crate::scene::Scene;
use crate::sky::TimeOfDay;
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
    assert_eq!(timers.detail_columns()[..columns.len()], columns);
    assert_eq!(columns.iter().collect::<HashSet<_>>().len(), GPU_PASSES + 3);
}

// req: ENG-TER-023
#[test]
fn terrain_and_ground_cover_have_a_column_and_a_budget_for_every_row_of_their_budget_table() {
    let ms = |m: f64| Duration::from_secs_f64(m / 1_000.0);
    let table = [
        (TerrainShare::Shadows, 0.5, Some(GpuPass::Shadows)),
        (TerrainShare::Prepass, 0.3, Some(GpuPass::Prepass)),
        (TerrainShare::Shading, 1.0, Some(GpuPass::OpaqueShading)),
        (TerrainShare::Cover, 0.8, Some(GpuPass::OpaqueShading)),
        (TerrainShare::Culling, 0.2, None),
    ];
    assert_eq!(TerrainShare::ALL, table.map(|r| r.0));
    for (share, budget, pass) in table {
        assert_eq!(share.budget(), ms(budget), "{share:?}");
        assert_eq!(share.pass(), pass, "{share:?}");
        let row = pass.map_or(MainPart::Submit.budget(), GpuPass::budget);
        assert!(share.budget() < row, "{share:?} fits in its row");
    }

    // Render's columns, then one per row of the terrain's table.
    let mut timers = Timers::new(dir("terrain-columns"));
    assert!(RenderTimers::register(&mut timers).is_some());
    let terrain: Vec<&str> = TerrainShare::ALL.iter().map(|s| s.column()).collect();
    assert_eq!(timers.detail_columns()[GPU_PASSES + 3..], terrain);
    assert_eq!(terrain.iter().collect::<HashSet<_>>().len(), 5);
}

// req: ENG-TER-023
#[test]
fn the_terrain_s_quadtree_walk_has_its_own_main_thread_column() {
    let root = dir("terrain-culling");
    let mut timers = Timers::new(&root);
    let render = RenderTimers::register(&mut timers).unwrap();
    let mut scene = Scene::new();
    scene.terrain = Some(Arc::new(shaped(1601, 1.0, |c, r| {
        fractal(c as f32, r as f32, 50.0)
    })));
    scene.camera.position = Vec3::new(0.0, 60.0, 0.0);
    assert!(timers.start_capture(10));
    let mut walked = Duration::ZERO;
    for _ in 0..10 {
        timers.begin_frame();
        let prepared = scene.prepare(ASPECT, &settings());
        assert!(
            !prepared.terrain.main.is_empty(),
            "the main view draws terrain"
        );
        assert!(prepared.terrain_time > Duration::ZERO);
        render.add_terrain_culling(&mut timers, prepared.terrain_time);
        walked += prepared.terrain_time;
        timers.end_frame();
    }
    let (header, rows) = capture(&root);
    let expected = walked.as_secs_f64() * 1_000.0 / 10.0;
    let column = TerrainShare::Culling.column();
    assert!((mean(&header, &rows, column) - expected).abs() < 0.001);
    // The GPU's terrain columns stay zero in frames that add no GPU times.
    assert_eq!(mean(&header, &rows, "gpu_terrain_shading"), 0.0);
}

/// Draws `frames` frames of `scene`, each in a frame of `timers` that shows the GPU times read
/// back, and returns the newest.
fn timed_frames(
    gpu: &mut Gpu,
    passes: &mut Passes,
    scene: &mut Scene,
    (timers, render): (&mut Timers, &RenderTimers),
    frames: usize,
) -> GpuTimes {
    for _ in 0..frames {
        timers.begin_frame();
        draw(gpu, passes, scene, 1);
        if let Some(times) = passes.gpu_times() {
            render.add_gpu(timers, &times);
        }
        timers.end_frame();
    }
    passes.gpu_times().unwrap()
}

// req: ENG-TER-023
#[test]
#[ignore = "device: GPU"]
fn terrain_s_and_ground_cover_s_draws_have_gpu_times_of_their_own_within_their_passes() {
    let mut gpu = gpu();
    assert!(
        gpu.has_timestamps(),
        "the reference GPU has timestamp queries"
    );
    let mut passes = Passes::new(&mut gpu);
    let terrain = tufted(1.0);
    let ground = terrain.sample_height(128, 128).unwrap();
    let mut scene = scene_with_tufts(&mut gpu, &mut passes, terrain);
    scene.time = TimeOfDay {
        day: 0,
        fraction: 0.5,
    };
    scene.camera.position = Vec3::new(0.3, ground + 1.7, 0.2);
    scene.camera.rotation = Quat::from_rotation_x(-0.35);
    let prepared = scene.prepare(ASPECT, &settings());
    assert!(!prepared.terrain.main.is_empty());
    assert!(prepared.terrain.cascades.iter().any(|c| !c.is_empty()));

    let root = dir("terrain-gpu");
    let mut timers = Timers::new(&root);
    let render = RenderTimers::register(&mut timers).unwrap();
    assert!(timers.start_capture(8));
    let times = timed_frames(&mut gpu, &mut passes, &mut scene, (&mut timers, &render), 8);
    assert_no_gpu_errors(&gpu);
    for share in TerrainShare::ALL.into_iter().filter(|s| s.pass().is_some()) {
        assert!(
            times.share(share) > Duration::ZERO,
            "{share:?} has a GPU time"
        );
    }
    // Each share is part of its pass's time.
    let share = |s| times.share(s);
    assert!(share(TerrainShare::Shadows) <= times.pass(GpuPass::Shadows));
    assert!(share(TerrainShare::Prepass) <= times.pass(GpuPass::Prepass));
    let opaque = share(TerrainShare::Shading) + share(TerrainShare::Cover);
    assert!(opaque <= times.pass(GpuPass::OpaqueShading));
    let (header, rows) = capture(&root);
    for share in TerrainShare::ALL.into_iter().filter(|s| s.pass().is_some()) {
        assert!(mean(&header, &rows, share.column()) > 0.0, "{share:?}");
    }

    // Without the terrain, no share has a time.
    scene.terrain = None;
    let mut timers = Timers::new(dir("terrain-gpu-none"));
    let render = RenderTimers::register(&mut timers).unwrap();
    let times = timed_frames(&mut gpu, &mut passes, &mut scene, (&mut timers, &render), 6);
    for share in TerrainShare::ALL {
        assert_eq!(times.share(share), Duration::ZERO, "{share:?}");
    }
    assert!(times.pass(GpuPass::OpaqueShading) > Duration::ZERO);
    assert_no_gpu_errors(&gpu);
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
    // Uploads holds the skinning pass, the frame's first.
    for pass in [
        GpuPass::Uploads,
        GpuPass::Shadows,
        GpuPass::Prepass,
        GpuPass::Clusters,
        GpuPass::OpaqueShading,
        GpuPass::Post,
    ] {
        assert!(times.pass(pass) > Duration::ZERO, "{pass:?} has a GPU time");
    }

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

// req: ENG-DIAG-024
#[test]
fn each_pass_is_one_gpu_span_on_the_profiler_s_timeline_with_its_terrain_shares_inside() {
    let span = |pass, share| Span { pass, share };
    let passes = [
        span(GpuPass::Uploads, None),
        span(GpuPass::Shadows, None),
        span(GpuPass::Shadows, Some(TerrainShare::Shadows)),
        span(GpuPass::Shadows, None),
        span(GpuPass::Prepass, Some(TerrainShare::Prepass)),
        span(GpuPass::OpaqueShading, None),
    ];
    let ticks = [100, 110, 150, 170, 200, 260, 400];
    assert_eq!(
        pass_spans(&passes, &ticks),
        [
            (GpuPass::Uploads, 100, 110),
            (GpuPass::Shadows, 110, 200),
            (GpuPass::Prepass, 200, 260),
            (GpuPass::OpaqueShading, 260, 400),
        ]
    );
    assert!(pass_spans(&[], &[5]).is_empty());
}
