//! The performance overlay over frames whose times the test sets, read back from the texts
//! it shows in English.

use std::cell::Cell;
use std::rc::Rc;

use mudwright_core::Timers;
use mudwright_ui::{Ui, Viewport};

use super::*;
use crate::settings::Settings;
use crate::stack::{StateClass, Views};
use crate::texts::tests::TestTexts;

struct Harness {
    screens: Screens,
    ui: Ui,
    settings: Settings<()>,
    texts: TestTexts,
}

impl Harness {
    /// The overlay shown in a state without screens of its own, its setting off.
    fn new() -> Self {
        let mut screens = Screens::new();
        register_performance_overlay(&mut screens);
        screens.set_state(&[], false, false);
        let mut settings = Settings::new();
        register_performance_setting(&mut settings).unwrap();
        Self {
            screens,
            ui: Ui::new(),
            settings,
            texts: TestTexts::new(),
        }
    }

    fn set_on(&mut self, on: bool) {
        self.settings
            .set(&mut (), PERFORMANCE_OVERLAY, SettingValue::Toggle(on))
            .unwrap();
    }

    /// Step 4 of a frame that hands the overlay `readout`.
    fn frame(&mut self, readout: FrameReadout) {
        self.ui.set_frame_time(readout.frame_time.as_secs_f32());
        self.ui.begin_frame(Viewport::new(1920, 1080));
        let views = Views::new(&self.settings)
            .with_texts(&self.texts)
            .with_frame(readout);
        self.screens.declare(&mut self.ui, views);
        self.ui.end_frame();
        self.screens.end_update(StateClass::Paused, false);
    }

    fn lines(&self) -> Vec<&str> {
        self.ui.texts(PERFORMANCE_SCREEN)
    }

    /// The milliseconds a line shows, such as 16.7 from `Frame 16.7 ms`.
    fn ms(&self, line: PerformanceLine) -> f64 {
        let i = line as usize;
        let text = self.lines()[i];
        let number = text
            .split(' ')
            .nth(1)
            .unwrap_or_else(|| panic!("no number in {text:?}"));
        number.parse().unwrap()
    }
}

fn ms(ms: f64) -> Duration {
    Duration::from_secs_f64(ms / 1_000.0)
}

fn readout(frame: f64, cpu: f64, gpu: Option<f64>) -> FrameReadout {
    FrameReadout {
        frame_time: ms(frame),
        cpu: ms(cpu),
        gpu: gpu.map(ms),
    }
}

// req: ENG-DIAG-011
#[test]
fn the_setting_shows_frames_per_second_frame_time_and_cpu_and_gpu_time() {
    let mut h = Harness::new();
    // Off by default: nothing is drawn.
    for _ in 0..5 {
        h.frame(readout(16.0, 6.0, Some(9.0)));
    }
    assert!(h.lines().is_empty());
    assert!(
        h.ui.rect(PERFORMANCE_SCREEN, performance_widget(PerformanceLine::Fps))
            .is_none()
    );

    h.set_on(true);
    h.frame(readout(16.0, 6.25, Some(9.0)));
    assert_eq!(
        h.lines(),
        ["63 FPS", "Frame 16 ms", "CPU 6.3 ms", "GPU 9 ms"]
    );
    for line in [
        PerformanceLine::Fps,
        PerformanceLine::Frame,
        PerformanceLine::Cpu,
        PerformanceLine::Gpu,
    ] {
        assert!(
            h.ui.rect(PERFORMANCE_SCREEN, performance_widget(line))
                .is_some()
        );
    }
    // The lines hold until the next refresh, then show the means since the last one: 25
    // frames of 20 ms make 500 ms.
    for _ in 0..24 {
        h.frame(readout(20.0, 8.0, Some(11.0)));
    }
    assert_eq!(h.lines()[0], "63 FPS");
    h.frame(readout(20.0, 8.0, Some(11.0)));
    assert_eq!(
        h.lines(),
        ["50 FPS", "Frame 20 ms", "CPU 8 ms", "GPU 11 ms"]
    );

    // On an adapter without timestamp queries, GPU time shows "n/a".
    for _ in 0..25 {
        h.frame(readout(20.0, 8.0, None));
    }
    assert_eq!(h.lines(), ["50 FPS", "Frame 20 ms", "CPU 8 ms", "GPU n/a"]);

    // Off again: nothing is drawn, and turning it on starts afresh.
    h.set_on(false);
    h.frame(readout(20.0, 8.0, None));
    assert!(h.lines().is_empty());
    h.set_on(true);
    h.frame(readout(10.0, 4.0, Some(5.0)));
    assert_eq!(
        h.lines(),
        ["100 FPS", "Frame 10 ms", "CPU 4 ms", "GPU 5 ms"]
    );
}

/// A seeded generator of numbers in `0..1`.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

// req: ENG-DIAG-011
#[test]
fn cpu_and_frame_time_match_a_capture_of_the_same_600_frames() {
    let dir = std::env::temp_dir().join(format!("mudwright-overlay-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let clock = Rc::new(Cell::new(Duration::ZERO));
    let mut timers = {
        let clock = clock.clone();
        Timers::with_clock(&dir, move || clock.get())
    };
    let mut h = Harness::new();
    h.set_on(true);
    assert!(timers.start_capture(600));

    // 600 frames of varying main-thread work, a heavy stretch among them, each followed by a
    // wait that is not main-thread time, such as the frame cap's.
    let mut rng = Lcg(21);
    let mut starts = Vec::new();
    let (mut cpu_shown, mut frame_shown) = (Vec::new(), Vec::new());
    for f in 0..=600 {
        let start = clock.get();
        starts.push(start);
        if f > 0 {
            // Step 4 shows the last frame's times, as the facade hands them over.
            let last = starts[f - 1];
            h.frame(FrameReadout {
                frame_time: start - last,
                cpu: timers.last().main_thread,
                gpu: Some(ms(7.0)),
            });
            cpu_shown.push(h.ms(PerformanceLine::Cpu));
            frame_shown.push(h.ms(PerformanceLine::Frame));
        }
        if f == 600 {
            break;
        }
        timers.begin_frame();
        let heavy = (200..320).contains(&f);
        let work = if heavy { 12.0 } else { 4.0 } + 3.0 * rng.next();
        clock.set(clock.get() + ms(work));
        timers.end_frame();
        let wait = 16.667 - work;
        clock.set(clock.get() + ms(wait.max(0.0) + 2.0 * rng.next()));
    }

    // The capture's `main_thread` column.
    let file = std::fs::read_dir(dir.join("captures"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "csv"))
        .expect("the capture file");
    let text = std::fs::read_to_string(file).unwrap();
    let mut lines = text.lines();
    let header: Vec<&str> = lines.next().unwrap().split(',').collect();
    let column = header.iter().position(|c| *c == "main_thread").unwrap();
    let captured: Vec<f64> = lines
        .map(|l| l.split(',').nth(column).unwrap().parse().unwrap())
        .collect();
    assert_eq!(captured.len(), 600);
    // The intervals between the frames' starts.
    let intervals: Vec<f64> = starts
        .windows(2)
        .map(|w| (w[1] - w[0]).as_secs_f64() * 1_000.0)
        .collect();

    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let cpu = (mean(&cpu_shown), mean(&captured));
    let frame = (mean(&frame_shown), mean(&intervals));
    assert!((cpu.0 - cpu.1).abs() <= 0.5, "CPU time {cpu:?}");
    assert!((frame.0 - frame.1).abs() <= 0.5, "frame time {frame:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
