use std::sync::{Arc, mpsc};
use std::time::Duration;

use mudwright_render::{GpuOptions, OutputFrame, Presented};

use super::*;

/// A target that presents at once and reports each frame's number.
struct Reporting(mpsc::Sender<u64>);

impl PresentTarget for Reporting {
    fn present(&mut self, frame: OutputFrame) -> Presented {
        let _ = self.0.send(frame.number);
        Presented::Shown
    }
}

fn renderer() -> (Renderer, mpsc::Receiver<u64>) {
    let gpu = Gpu::new(GpuOptions {
        validation: true,
        ..GpuOptions::default()
    })
    .unwrap();
    let (tx, rx) = mpsc::channel();
    (Renderer::new(gpu, Reporting(tx), true).unwrap(), rx)
}

/// A frame start that never meets the present deadline: device tests check behavior, not
/// timing.
fn far() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

const OUTPUT: (u32, u32) = (64, 36);

// req: ENG-PLAT-007
#[test]
#[ignore = "device: GPU"]
fn a_hidden_window_presents_nothing_and_submits_no_gpu_work() {
    let (mut r, presented) = renderer();
    let mut scene = Scene::new();
    let settings = GraphicsSettings::default();
    assert!(r.frame(FrameView::World, &mut scene, &settings, OUTPUT, far()));
    assert_eq!(presented.recv_timeout(Duration::from_secs(10)), Ok(0));
    let gpu_frames = r.gpu.frame();
    // A save started before minimizing asks for a thumbnail; frames that draw no 3D image give
    // it none, so the save's write doesn't wait for one.
    let thumbnail = r.passes.thumbnails().request();
    for _ in 0..60 {
        assert!(!r.frame(FrameView::Hidden, &mut scene, &settings, OUTPUT, far()));
    }
    assert_eq!(
        r.gpu.frame(),
        gpu_frames,
        "no GPU work submitted while hidden"
    );
    assert_eq!(r.submitted(), 1);
    assert!(thumbnail.is_done());
    assert_eq!(thumbnail.wait(), None);
    // Shown again: the next frame is drawn and presented.
    assert!(r.frame(FrameView::World, &mut scene, &settings, OUTPUT, far()));
    assert_eq!(presented.recv_timeout(Duration::from_secs(10)), Ok(1));
    assert!(
        presented.try_recv().is_err(),
        "no frame presented while hidden"
    );
    assert_eq!(r.gpu.validation_errors(), 0);
}

#[test]
#[ignore = "device: GPU"]
fn a_frame_without_the_world_is_drawn_and_presented_with_its_screens() {
    let (mut r, presented) = renderer();
    let mut scene = Scene::new();
    let settings = GraphicsSettings::default();
    for (n, view) in [
        FrameView::World,
        FrameView::Screens { fade: true },
        FrameView::World,
    ]
    .into_iter()
    .enumerate()
    {
        let gpu_frames = r.gpu.frame();
        assert!(r.frame(view, &mut scene, &settings, OUTPUT, far()));
        assert_eq!(r.gpu.frame(), gpu_frames + 1);
        assert_eq!(
            presented.recv_timeout(Duration::from_secs(10)),
            Ok(n as u64)
        );
    }
    assert_eq!(r.gpu.validation_errors(), 0);
}

// req: ENG-REN-016
#[test]
#[ignore = "device: GPU"]
fn a_world_frame_estimates_the_wanted_levels_of_what_it_draws() {
    use std::sync::Arc;

    use mudwright_core::math::{Affine3A, Vec3};
    use mudwright_render::{Material, MeshInfo, MeshInstance, Sphere, TextureInfo};

    let (mut r, _presented) = renderer();
    let mut scene = Scene::new();
    let settings = GraphicsSettings::default();
    let mesh = scene.add_mesh(MeshInfo {
        bounds: Sphere {
            center: Vec3::ZERO,
            radius: 1.0,
        },
        levels: 1,
        parts: 1,
        uv_density: 1.0,
    });
    let texture = scene.add_texture(TextureInfo::from_size(1024, 1024, 8));
    let mut material = Material::default();
    material.textures.base_color = Some(texture);
    let material = scene.add_material(material);
    scene.add_instance(MeshInstance {
        mesh,
        transform: Affine3A::from_translation(Vec3::new(0.0, 0.0, -5.0)),
        max_draw_distance: None,
        casts_shadows: false,
        skinned: false,
        wears: None,
        hidden: Arc::from([]),
        materials: Arc::from([material]),
    });
    let mut wants = Vec::new();
    for _ in 0..4 {
        assert!(r.frame(FrameView::World, &mut scene, &settings, OUTPUT, far()));
        wants.extend(scene.take_wants());
    }
    assert_eq!(wants.len(), 1, "the instance estimates once in four frames");
    assert_eq!(wants[0].texture, texture);
    assert_eq!(r.gpu.validation_errors(), 0);
}

/// A terrain of the maximum size, 8,001 × 8,001 samples, with a hole mask and weights at half
/// resolution: 216 MB of GPU data.
fn maximum_terrain() -> mudwright_terrain::Terrain {
    use mudwright_terrain::{WeightPoint, WeightResolution};
    let mut t = mudwright_terrain::Terrain {
        width: 8001,
        depth: 8001,
        spacing: 1.0,
        origin: [-4000.0, -4000.0],
        height_range: (-500.0, 500.0),
        heights: (0..8001usize * 8001).map(|i| (i % 65_536) as u16).collect(),
        holes: Vec::new(),
        quadtree: mudwright_terrain::Quadtree::default(),
        weight_resolution: WeightResolution::Half,
        weights: Vec::new(),
        strongest: Vec::new(),
        layers: Vec::new(),
        far_shading_distance: 150.0,
        cover_distance: 60.0,
        color_map: None,
    };
    let cells = (t.cells_x() * t.cells_z()) as usize;
    t.holes = (0..cells.div_ceil(8))
        .map(|i| (i % 251 == 0) as u8)
        .collect();
    let (px, pz) = t.weight_points();
    t.weights = vec![WeightPoint::new([0, 1, 2, 3], [100, 80, 50]); (px * pz) as usize];
    t
}

// req: ENG-TER-031
#[test]
#[ignore = "device: GPU"]
fn a_maximum_size_terrain_uploads_at_most_64_mb_per_frame_in_hold_and_4_mb_in_a_hot_reload_in_play()
{
    use mudwright_render::{TERRAIN_UPLOAD_CAP_LOADING, TERRAIN_UPLOAD_CAP_OTHER};
    let (mut r, _presented) = renderer();
    let settings = GraphicsSettings::default();
    let mut scene = Scene::new();
    let terrain = Arc::new(maximum_terrain());
    // As Hold's frames draw: its fade beneath the screens, and no world.
    let hold = FrameView::Screens { fade: true };
    scene.terrain_upload_cap = TERRAIN_UPLOAD_CAP_LOADING;
    scene.terrain = Some(Arc::clone(&terrain));
    let mut log = Vec::new();
    while !scene.terrain_uploaded(&terrain) {
        assert!(log.len() < 100, "the upload never ends: {log:?}");
        assert!(r.frame(hold, &mut scene, &settings, OUTPUT, far()));
        log.push(r.passes.terrain_upload_bytes());
    }
    assert!(scene.rendered);
    // The heights, hole mask, and weights: about 4 frames at the cap.
    let total = 8001 * 8001 * 2 + 250 * 4 * 8000 + 4001 * 4001 * 5;
    assert_eq!(log.iter().sum::<u64>(), total);
    assert!(log.iter().all(|&b| b <= 64_000_000), "{log:?}");
    assert_eq!(log.len(), 4, "{log:?}");

    // A hot reload in Play, whose frames draw the world: the edited terrain uploads at most
    // 4 MB per frame, in about 55 frames, while the old one stays the drawn one.
    scene.terrain_upload_cap = TERRAIN_UPLOAD_CAP_OTHER;
    let edited = Arc::new(maximum_terrain());
    scene.next_terrain = Some(Arc::clone(&edited));
    let mut log = Vec::new();
    while !scene.terrain_uploaded(&edited) {
        assert!(log.len() < 100, "the upload never ends: {log:?}");
        assert!(r.frame(FrameView::World, &mut scene, &settings, OUTPUT, far()));
        log.push(r.passes.terrain_upload_bytes());
        assert!(
            scene.terrain_uploaded(&terrain),
            "the old terrain left first"
        );
    }
    assert_eq!(log.iter().sum::<u64>(), total);
    assert!(log.iter().all(|&b| b <= 4_000_000), "{log:?}");
    assert!((55..=56).contains(&log.len()), "{} frames", log.len());
    // The swap: the next frame draws it, uploading nothing more.
    scene.terrain = Some(Arc::clone(&edited));
    scene.next_terrain = None;
    assert!(r.frame(FrameView::World, &mut scene, &settings, OUTPUT, far()));
    assert_eq!(r.passes.terrain_upload_bytes(), 0);
    assert!(scene.terrain_uploaded(&edited));
    assert!(!scene.terrain_uploaded(&terrain));
    assert_eq!(r.gpu.validation_errors(), 0);
    assert_eq!(r.gpu.failure(), None);
}
