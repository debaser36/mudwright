//! The performance overlay (ENG-DIAG, Performance overlay and diagnostics view): frames per
//! second, frame time with a short graph, and the CPU and GPU time of a frame, shown in every
//! build while the player's setting is on. It is drawn with the UI toolkit, as egui is not in
//! release builds (ADR-0029).
//!
//! The facade hands it the last frame's times each frame through [`Views::frame`]
//! (`crate::Views`). The numbers are means over [`OVERLAY_REFRESH`] and are formatted once
//! per refresh, so they stay readable and cost no formatting in the frames between; the graph
//! shows every frame.

use std::collections::VecDeque;
use std::time::Duration;

use mudwright_content::{Arg, Number};
use mudwright_ui::{Decl, Key, Length, Screen, WidgetId};

use crate::settings::{SettingDef, SettingValue, Settings, SettingsError};
use crate::stack::{ScreenCode, ScreenCx, ScreenDecl, Screens};
use crate::texts::ShownTexts;

/// The performance overlay's name.
pub const PERFORMANCE_SCREEN: &str = "performance";
/// The player setting that shows the overlay, off by default.
pub const PERFORMANCE_OVERLAY: &str = "ui.performance_overlay";
/// The settings screen page the setting is on: the facade's display page.
pub const PERFORMANCE_CATEGORY: &str = "display";
/// How often the overlay's numbers change: each shows its mean over this time.
pub const OVERLAY_REFRESH: Duration = Duration::from_millis(500);
/// The frames the frame-time graph shows, the newest at the right.
pub const GRAPH_FRAMES: usize = 60;
/// The frame time a full-height bar of the graph stands for.
pub const GRAPH_SCALE: Duration = Duration::from_millis(50);
/// The graph's height in UI units.
pub const GRAPH_HEIGHT: f32 = 40.0;

/// The text keys of the overlay's four lines and of GPU time without timestamp queries.
pub const FPS_TEXT: &str = "text.performance_fps";
/// The frame time's line.
pub const FRAME_TEXT: &str = "text.performance_frame";
/// The CPU time's line.
pub const CPU_TEXT: &str = "text.performance_cpu";
/// The GPU time's line.
pub const GPU_TEXT: &str = "text.performance_gpu";
/// The GPU time's line on an adapter without timestamp queries.
pub const GPU_NONE_TEXT: &str = "text.performance_gpu_none";

/// The distance between the graph's bars, a bar and the gap after it, in UI units.
const BAR_STEP: f32 = 3.0;

const PANEL: Key = Key::Name("panel");
const GRAPH: Key = Key::Name("graph");

/// One finished frame's times, as the facade hands them to the overlay.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameReadout {
    /// The interval from the frame's start to the next frame's.
    pub frame_time: Duration,
    /// The frame's main-thread time: the `main_thread` column of a timing capture.
    pub cpu: Duration,
    /// The frame's GPU time from render's timestamp queries; none on an adapter without them.
    pub gpu: Option<Duration>,
}

/// One of the overlay's lines, for [`performance_widget`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PerformanceLine {
    /// Frames per second.
    Fps,
    /// Frame time.
    Frame,
    /// CPU time.
    Cpu,
    /// GPU time.
    Gpu,
}

impl PerformanceLine {
    fn key(self) -> Key {
        Key::Name(match self {
            Self::Fps => "fps",
            Self::Frame => "frame",
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
        })
    }
}

/// The widget of one of the overlay's lines.
pub fn performance_widget(line: PerformanceLine) -> WidgetId {
    WidgetId::root(PERFORMANCE_SCREEN)
        .child(PANEL)
        .child(line.key())
}

/// Registers the overlay's setting, off by default, on the display page. Its apply function
/// does nothing: the overlay reads it through the settings view.
pub fn register_performance_setting<C: ?Sized>(
    settings: &mut Settings<C>,
) -> Result<(), SettingsError> {
    let def = SettingDef::toggle(PERFORMANCE_OVERLAY, false).category(PERFORMANCE_CATEGORY);
    settings.register(def, |_: &mut C, _| {})
}

/// Registers the overlay and shows it in every state; it draws nothing while its setting is
/// off.
pub fn register_performance_overlay(screens: &mut Screens) {
    screens.register(
        PERFORMANCE_SCREEN,
        ScreenDecl::overlay(),
        PerformanceOverlay::default(),
    );
    screens.show_in_every_state(PERFORMANCE_SCREEN);
}

/// The sums of the frames since the last refresh.
#[derive(Default)]
struct Window {
    frames: u32,
    frame_time: Duration,
    cpu: Duration,
    gpu: Duration,
    gpu_frames: u32,
}

impl Window {
    fn add(&mut self, r: &FrameReadout) {
        self.frames += 1;
        self.frame_time += r.frame_time;
        self.cpu += r.cpu;
        if let Some(gpu) = r.gpu {
            self.gpu += gpu;
            self.gpu_frames += 1;
        }
    }

    /// The window's four lines in the current language.
    fn lines(&self, t: ShownTexts<'_>) -> [String; 4] {
        let n = self.frames.max(1);
        let fps = if self.frame_time.is_zero() {
            0
        } else {
            (f64::from(self.frames) / self.frame_time.as_secs_f64()).round() as i64
        };
        let gpu = if self.gpu_frames == 0 {
            t.engine(GPU_NONE_TEXT)
        } else {
            ms_text(t, GPU_TEXT, self.gpu / self.gpu_frames)
        };
        [
            t.engine_with(FPS_TEXT, &[("fps", Arg::Number(Number::Int(fps)))]),
            ms_text(t, FRAME_TEXT, self.frame_time / n),
            ms_text(t, CPU_TEXT, self.cpu / n),
            gpu,
        ]
    }
}

/// A line with a time in milliseconds, to one decimal.
fn ms_text(t: ShownTexts<'_>, key: &str, time: Duration) -> String {
    let ms = (time.as_secs_f64() * 10_000.0).round() / 10.0;
    t.engine_with(key, &[("ms", Arg::Number(Number::Float(ms)))])
}

#[derive(Default)]
struct PerformanceOverlay {
    window: Window,
    /// The lines shown, none until the first frame's times arrive.
    shown: Option<[String; 4]>,
    /// The frame times of the graph, oldest first.
    graph: VecDeque<Duration>,
}

impl PerformanceOverlay {
    /// Counts the frame's times, and refreshes the lines once the window covers
    /// [`OVERLAY_REFRESH`], or at the first frame.
    fn take(&mut self, readout: FrameReadout, t: ShownTexts<'_>) {
        // The first frame has no interval yet.
        if readout.frame_time.is_zero() {
            return;
        }
        self.window.add(&readout);
        if self.graph.len() == GRAPH_FRAMES {
            self.graph.pop_front();
        }
        self.graph.push_back(readout.frame_time);
        if self.shown.is_none() || self.window.frame_time >= OVERLAY_REFRESH {
            self.shown = Some(self.window.lines(t));
            self.window = Window::default();
        }
    }

    /// Forgets the times, so turning the overlay on again starts afresh.
    fn reset(&mut self) {
        *self = Self::default();
    }
}

impl ScreenCode for PerformanceOverlay {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, s: &mut Screen<'_>) {
        let on = matches!(
            cx.settings().value(PERFORMANCE_OVERLAY),
            Some(SettingValue::Toggle(true))
        );
        if !on {
            if self.shown.is_some() {
                self.reset();
            }
            return;
        }
        if let Some(readout) = cx.frame() {
            self.take(readout, cx.texts());
        }
        let Some(lines) = &self.shown else {
            return;
        };
        // A column at the top left.
        let panel = Decl::new()
            .key(PANEL)
            .style("performance_overlay")
            .padding(8.0)
            .gap(2.0)
            .width(Length::Units(GRAPH_FRAMES as f32 * BAR_STEP + 16.0));
        let lines_of = [
            PerformanceLine::Fps,
            PerformanceLine::Frame,
            PerformanceLine::Cpu,
            PerformanceLine::Gpu,
        ];
        s.panel(panel, |s| {
            for (line, text) in lines_of.iter().zip(lines) {
                s.label(Decl::new().key(line.key()), text);
            }
            let graph = Decl::new()
                .key(GRAPH)
                .size(GRAPH_FRAMES as f32 * BAR_STEP, GRAPH_HEIGHT);
            s.panel(graph, |s| {
                // Empty slots first, so the newest frame stays at the right.
                let empty = GRAPH_FRAMES - self.graph.len();
                let full = GRAPH_SCALE.as_secs_f32();
                for (i, time) in self.graph.iter().enumerate() {
                    let share = (time.as_secs_f32() / full).min(1.0);
                    let slot = empty + i;
                    let bar = Decl::new()
                        .key(Key::Data(slot as u64))
                        .style("performance_bar")
                        .at(slot as f32 * BAR_STEP, GRAPH_HEIGHT * (1.0 - share))
                        .size(BAR_STEP - 1.0, GRAPH_HEIGHT * share);
                    s.panel(bar, |_| {});
                }
            });
        });
    }
}

#[cfg(test)]
mod tests;
