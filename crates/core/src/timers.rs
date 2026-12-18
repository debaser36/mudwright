//! The per-phase timers and timing captures (ENG-CORE, Per-phase timers). Compiled into every
//! build, release included.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::timing::BudgetRow;

/// The steps of ENG-ARCH's frame sequence, 0 to 7.
pub const STEPS: usize = 8;
/// The frames a capture may cover.
pub const CAPTURE_FRAMES: std::ops::RangeInclusive<u32> = 1..=100_000;
/// The rows of the last frames kept for ENG-DIAG's bug report bundles.
pub const RECENT_FRAMES: usize = 300;
/// The most detail timers the timers keep.
pub const MAX_DETAILS: usize = 32;

/// A detail timer: a named time that breaks a budget row down or times work off the main
/// thread (ENG-CORE, Per-phase timers), from [`Timers::register_detail`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetailTimer(usize);

impl DetailTimer {
    /// The timer's place in [`FrameTimes::details`] and among the detail columns.
    pub fn index(self) -> usize {
        self.0
    }
}

/// The row each step's time counts toward when no nested timer claims it (the table in
/// ENG-CORE, Per-phase timers). Step 0 counts toward none.
const STEP_ROWS: [Option<BudgetRow>; STEPS] = [
    None,
    Some(BudgetRow::Platform),
    Some(BudgetRow::WorkerResults),
    Some(BudgetRow::EngineUpkeep),
    Some(BudgetRow::UiUpdate),
    Some(BudgetRow::Render),
    Some(BudgetRow::Audio),
    Some(BudgetRow::Render),
];

/// One frame's times, the row format of a timing capture.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FrameTimes {
    /// The ticks the frame ran.
    pub ticks: u32,
    /// The whole ticks the frame dropped (ENG-ARCH, Main loop and timing).
    pub dropped_ticks: u32,
    /// Each step's time; step 3's summed over the frame's ticks.
    pub steps: [Duration; STEPS],
    /// The save point's time.
    pub save_point: Duration,
    /// The main-thread time, measured on its own.
    pub main_thread: Duration,
    /// Each budget row's time, in [`BudgetRow::ALL`] order; per-tick rows summed over the
    /// frame's ticks.
    pub rows: [Duration; 12],
    /// Each detail timer's time, in the order registered; unregistered ones stay zero.
    pub details: [Duration; MAX_DETAILS],
}

impl FrameTimes {
    /// The time of one budget row.
    pub fn row(&self, row: BudgetRow) -> Duration {
        self.rows[row.index()]
    }

    /// The time of one detail timer.
    pub fn detail(&self, detail: DetailTimer) -> Duration {
        self.details[detail.0]
    }
}

/// The capture file's fixed columns; the detail timers' columns follow them.
pub fn capture_header() -> String {
    let mut columns = vec!["frame".to_owned(), "ticks".into(), "dropped_ticks".into()];
    columns.extend((0..STEPS).map(|i| format!("step_{i}")));
    columns.extend(["save_point".to_owned(), "main_thread".into()]);
    columns.extend(BudgetRow::ALL.iter().map(|r| r.column().to_owned()));
    columns.join(",")
}

fn ms(d: Duration) -> String {
    format!("{:.3}", d.as_secs_f64() * 1_000.0)
}

fn capture_line(frame: u64, t: &FrameTimes, details: usize) -> String {
    let mut line = format!("{frame},{},{}", t.ticks, t.dropped_ticks);
    for d in t
        .steps
        .iter()
        .chain([&t.save_point, &t.main_thread])
        .chain(&t.rows)
        .chain(&t.details[..details])
    {
        let _ = write!(line, ",{}", ms(*d));
    }
    line
}

struct Capture {
    frames: usize,
    rows: Vec<FrameTimes>,
    /// The capture's start in local time, for its file name.
    started: String,
}

/// The frame's running timers.
#[derive(Default)]
struct Running {
    frame_start: Option<Duration>,
    waits: Duration,
    step: Option<(usize, Duration)>,
    step_waits: Duration,
    /// Time nested timers claimed in the running step.
    step_claimed: Duration,
    save_point: Option<Duration>,
}

/// The per-phase timers of the main thread.
pub struct Timers {
    captures_dir: PathBuf,
    current: FrameTimes,
    running: Running,
    last: FrameTimes,
    recent: VecDeque<FrameTimes>,
    /// The frames ended so far; the next frame's number.
    frames: u64,
    capture: Option<Capture>,
    fail_writes: bool,
    /// The detail timers' column names, in the order registered.
    details: Vec<&'static str>,
    /// The time since a fixed point; the real clock, or a test's.
    clock: Box<dyn Fn() -> Duration>,
}

impl Timers {
    /// Timers whose captures go to the `captures` folder of `user_data`.
    pub fn new(user_data: impl AsRef<Path>) -> Self {
        Self {
            captures_dir: user_data.as_ref().join("captures"),
            current: FrameTimes::default(),
            running: Running::default(),
            last: FrameTimes::default(),
            recent: VecDeque::with_capacity(RECENT_FRAMES),
            frames: 0,
            capture: None,
            fail_writes: false,
            details: Vec::new(),
            clock: {
                let start = Instant::now();
                Box::new(move || start.elapsed())
            },
        }
    }

    /// Timers that read `clock` instead of the real one: a test hook, so a test knows every
    /// time exactly.
    #[doc(hidden)]
    pub fn with_clock(user_data: impl AsRef<Path>, clock: impl Fn() -> Duration + 'static) -> Self {
        Self {
            clock: Box::new(clock),
            ..Self::new(user_data)
        }
    }

    fn now(&self) -> Duration {
        (self.clock)()
    }

    /// Starts the frame: the first of the main-thread time's two clock reads, at the start of
    /// step 0.
    pub fn begin_frame(&mut self) {
        self.current = FrameTimes::default();
        self.running = Running {
            frame_start: Some(self.now()),
            ..Running::default()
        };
    }

    /// Starts timing a step. Steps don't overlap; step 3 is started once per tick.
    pub fn begin_step(&mut self, step: usize) {
        self.running.step = Some((step, self.now()));
        self.running.step_waits = Duration::ZERO;
        self.running.step_claimed = Duration::ZERO;
    }

    /// Ends the running step. Its time, less its waits, is added to the step; what nested
    /// timers didn't claim counts toward the step's own budget row.
    pub fn end_step(&mut self) {
        let Some((step, start)) = self.running.step.take() else {
            return;
        };
        let time = (self.now() - start).saturating_sub(self.running.step_waits);
        self.current.steps[step] += time;
        if let Some(row) = STEP_ROWS[step] {
            self.current.rows[row.index()] += time.saturating_sub(self.running.step_claimed);
        }
    }

    /// Adds time measured inside the running step to a budget row, such as a system's run.
    pub fn add_row(&mut self, row: BudgetRow, time: Duration) {
        self.current.rows[row.index()] += time;
        self.running.step_claimed += time;
    }

    /// Records a wait for the GPU or presentation, which is excluded from its step and from
    /// the main-thread time.
    pub fn add_wait(&mut self, wait: Duration) {
        self.running.waits += wait;
        self.running.step_waits += wait;
    }

    /// Adds a detail timer whose capture column is `column`; the same column again gives the
    /// same timer. Refused with a warning while a capture runs and past [`MAX_DETAILS`].
    pub fn register_detail(&mut self, column: &'static str) -> Option<DetailTimer> {
        if let Some(i) = self.details.iter().position(|c| *c == column) {
            return Some(DetailTimer(i));
        }
        if self.capture.is_some() {
            log::warn!("detail timer {column} refused: a timing capture is running");
            return None;
        }
        if self.details.len() == MAX_DETAILS {
            log::warn!("detail timer {column} refused: {MAX_DETAILS} detail timers exist");
            return None;
        }
        self.details.push(column);
        Some(DetailTimer(self.details.len() - 1))
    }

    /// The detail timers' column names, in the order registered.
    pub fn detail_columns(&self) -> &[&'static str] {
        &self.details
    }

    /// Adds `time` to a detail timer's time in this frame. It counts toward no budget row and
    /// not toward the main-thread time.
    pub fn add_detail(&mut self, detail: DetailTimer, time: Duration) {
        self.current.details[detail.0] += time;
    }

    /// Counts one tick of the frame.
    pub fn count_tick(&mut self) {
        self.current.ticks += 1;
    }

    /// Sets the frame's dropped-tick count.
    pub fn set_dropped_ticks(&mut self, dropped: u32) {
        self.current.dropped_ticks = dropped;
    }

    /// Starts timing the save point, between steps 3 and 4.
    pub fn begin_save_point(&mut self) {
        self.running.save_point = Some(self.now());
    }

    /// Ends timing the save point.
    pub fn end_save_point(&mut self) {
        if let Some(start) = self.running.save_point.take() {
            self.current.save_point += self.now() - start;
        }
    }

    /// Ends the frame at the end of step 7: the second clock read. The frame's row joins the
    /// recent frames and a running capture, which is written once it is complete.
    pub fn end_frame(&mut self) {
        if let Some(start) = self.running.frame_start.take() {
            self.current.main_thread = (self.now() - start).saturating_sub(self.running.waits);
        }
        self.last = self.current;
        if self.recent.len() == RECENT_FRAMES {
            self.recent.pop_front();
        }
        self.recent.push_back(self.current);
        self.frames += 1;
        if let Some(capture) = &mut self.capture {
            capture.rows.push(self.current);
            if capture.rows.len() == capture.frames {
                self.finish_capture();
            }
        }
    }

    /// The last finished frame's times, for other crates such as an overlay.
    pub fn last(&self) -> &FrameTimes {
        &self.last
    }

    /// The rows of the last frames, oldest first, at most [`RECENT_FRAMES`].
    pub fn recent(&self) -> impl Iterator<Item = &FrameTimes> {
        self.recent.iter()
    }

    /// The rows of the last frames in the capture format, numbered by frame since start: the
    /// timing capture of a bug report bundle (ENG-DIAG, Bug reports).
    pub fn recent_capture(&self) -> String {
        let mut text = self.header_line();
        let first = self.frames - self.recent.len() as u64;
        for (frame, row) in (first..).zip(&self.recent) {
            text.push_str(&capture_line(frame, row, self.details.len()));
            text.push('\n');
        }
        text
    }

    /// The capture's header, with the detail timers' columns, and a line break.
    fn header_line(&self) -> String {
        let mut text = capture_header();
        for column in &self.details {
            text.push(',');
            text.push_str(column);
        }
        text.push('\n');
        text
    }

    /// Starts a capture of `frames` frames from the next frame on; returns whether it
    /// started. A count outside [`CAPTURE_FRAMES`], or a capture while one runs, is
    /// ignored with a warning.
    pub fn start_capture(&mut self, frames: u32) -> bool {
        if !CAPTURE_FRAMES.contains(&frames) {
            log::warn!(
                "timing capture of {frames} frames rejected: a capture covers {} to {} frames",
                CAPTURE_FRAMES.start(),
                CAPTURE_FRAMES.end()
            );
            return false;
        }
        if self.capture.is_some() {
            log::warn!("timing capture of {frames} frames ignored: a capture is running");
            return false;
        }
        let started = jiff::Zoned::now().strftime("%Y%m%d-%H%M%S").to_string();
        self.capture = Some(Capture {
            frames: frames as usize,
            rows: Vec::with_capacity(frames as usize),
            started,
        });
        true
    }

    /// Whether a capture is running.
    pub fn capturing(&self) -> bool {
        self.capture.is_some()
    }

    /// Ends a running capture and writes its rows, as a clean exit does with the rows
    /// captured so far; returns the file written. A capture whose file or folder can't be
    /// written is dropped with a warning.
    pub fn finish_capture(&mut self) -> Option<PathBuf> {
        let capture = self.capture.take()?;
        match self.write_capture(&capture) {
            Ok(path) => Some(path),
            Err(e) => {
                log::warn!("timing capture dropped: can't write it: {e}");
                None
            }
        }
    }

    /// Makes capture files unwritable: a test hook for ENG-CORE-068.
    #[doc(hidden)]
    pub fn fail_capture_writes(&mut self) {
        self.fail_writes = true;
    }

    fn write_capture(&self, capture: &Capture) -> io::Result<PathBuf> {
        if self.fail_writes {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "test hook"));
        }
        fs::create_dir_all(&self.captures_dir)?;
        let mut text = self.header_line();
        for (i, row) in (0..).zip(&capture.rows) {
            text.push_str(&capture_line(i, row, self.details.len()));
            text.push('\n');
        }
        for n in 1u32.. {
            let name = match n {
                1 => format!("timing-{}.csv", capture.started),
                n => format!("timing-{}-{n}.csv", capture.started),
            };
            let path = self.captures_dir.join(name);
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut file) => {
                    file.write_all(text.as_bytes())?;
                    return Ok(path);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        unreachable!("some numbered name is free")
    }
}
