use std::sync::mpsc;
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

// req: ENG-LOOP-053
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
