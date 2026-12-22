//! The per-phase timers and timing captures (ENG-CORE, Per-phase timers). Frames are
//! simulated as the frame sequence times them, on a fake clock that each piece of simulated
//! work advances by its exact length.

use std::cell::Cell;
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, Once};
use std::time::Duration;

use log::{Level, Log, Metadata, Record};
use mudwright_core::timers::{FrameTimes, capture_header};
use mudwright_core::{BudgetRow, JobClass, Timers, WorkerPool};

fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mudwright-timers-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

thread_local! {
    /// The fake clock the timers read: simulated work advances it by exactly its length.
    static CLOCK: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

/// Simulated work of `micros` microseconds; returns its length.
fn spin(micros: u64) -> Duration {
    let d = Duration::from_micros(micros);
    CLOCK.with(|c| c.set(c.get() + d));
    d
}

/// Timers on the fake clock.
fn timers(root: impl AsRef<std::path::Path>) -> Timers {
    Timers::with_clock(root, || CLOCK.with(Cell::get))
}

/// One simulated frame: every step does a little work, step 3 runs `ticks` ticks with a
/// physics system and engine work, step 5 has a visual-effects system, a save point when
/// asked, and step 2 applies the pool's results.
fn frame(t: &mut Timers, pool: &mut WorkerPool<()>, ticks: u32, save: bool) {
    frame_with(t, pool, ticks, save, |_| {});
}

/// [`frame`], with `during` run after the frame starts.
fn frame_with(
    t: &mut Timers,
    pool: &mut WorkerPool<()>,
    ticks: u32,
    save: bool,
    during: impl FnOnce(&mut Timers),
) {
    t.begin_frame();
    during(t);
    for step in 0..8 {
        if step == 3 {
            for _ in 0..ticks {
                t.count_tick();
                t.begin_step(3);
                let physics = spin(600);
                t.add_row(BudgetRow::Physics, physics);
                spin(200); // the tick loop's own work: engine upkeep
                t.end_step();
            }
            if save {
                t.begin_save_point();
                spin(2_000);
                t.end_save_point();
            }
            continue;
        }
        t.begin_step(step);
        spin(400);
        if step == 2 {
            pool.apply_results(&mut (), || true);
        }
        if step == 5 {
            let vfx = spin(300);
            t.add_row(BudgetRow::Vfx, vfx);
        }
        t.end_step();
    }
    t.end_frame();
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1_000.0
}

fn csv_rows(path: &PathBuf) -> (String, Vec<Vec<String>>) {
    let text = fs::read_to_string(path).unwrap();
    let mut lines = text.lines();
    let header = lines.next().unwrap().to_owned();
    let rows = lines
        .map(|l| l.split(',').map(str::to_owned).collect())
        .collect();
    (header, rows)
}

// req: ENG-CORE-063
#[test]
fn a_capture_s_header_lists_the_columns_in_order() {
    let root = dir("header");
    let mut t = timers(&root);
    let mut pool = WorkerPool::new();
    assert!(t.start_capture(10));
    for _ in 0..10 {
        frame(&mut t, &mut pool, 1, false);
    }
    let (header, rows) = csv_rows(&newest(&root.join("captures")));
    let expected = "frame,ticks,dropped_ticks,step_0,step_1,step_2,step_3,step_4,step_5,step_6,\
                    step_7,save_point,main_thread,physics,ai,animation,content_logic,\
                    other_gameplay,engine_upkeep,platform,worker_results,ui_update,audio,vfx,render";
    assert_eq!(header, expected);
    assert_eq!(capture_header(), expected);
    assert_eq!(rows.len(), 10);
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row.len(), 25);
        assert_eq!(row[0], i.to_string(), "frames count from 0");
        assert!(row.iter().all(|v| !v.is_empty()));
        assert!(
            row[3..]
                .iter()
                .all(|v| v.split_once('.').is_some_and(|(_, d)| d.len() == 3))
        );
    }
}

/// The newest capture file in a captures folder.
fn newest(captures: &PathBuf) -> PathBuf {
    let mut files: Vec<PathBuf> = fs::read_dir(captures)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    files.pop().unwrap()
}

// req: ENG-CORE-012
#[test]
fn a_capture_of_600_frames_has_every_column_of_every_frame() {
    let root = dir("600");
    let mut t = timers(&root);
    let mut pool = WorkerPool::new();
    assert!(t.start_capture(600));
    for i in 0..600 {
        frame(&mut t, &mut pool, (i % 3) as u32, i == 300);
    }
    assert!(!t.capturing(), "written when complete");
    let (_, rows) = csv_rows(&newest(&root.join("captures")));
    assert_eq!(rows.len(), 600);
    assert!(rows.iter().all(|r| r.len() == 25));
    assert_eq!(rows[4][1], "1", "the tick count");
    assert!(
        rows[300][11].parse::<f64>().unwrap() > 0.0,
        "the save point"
    );
}

// req: ENG-CORE-051
#[test]
fn main_thread_time_equals_the_sum_of_steps_and_save_point() {
    let mut t = timers(dir("sum"));
    let mut pool = WorkerPool::new();
    for i in 0..60 {
        frame(&mut t, &mut pool, 1 + (i % 2), i == 30);
    }
    let frames: Vec<FrameTimes> = t.recent().copied().collect();
    for (i, f) in frames.iter().enumerate() {
        let sum: Duration = f.steps.iter().sum::<Duration>() + f.save_point;
        let error = (ms(f.main_thread) - ms(sum)).abs() / ms(f.main_thread);
        assert!(
            error < 0.01,
            "frame {i}: {:?} against {sum:?}",
            f.main_thread
        );
    }
    assert!(frames[30].save_point > Duration::ZERO);
}

// req: ENG-CORE-056
#[test]
fn the_rows_account_for_the_whole_main_thread_time() {
    let mut t = timers(dir("rows"));
    let mut pool = WorkerPool::new();
    for i in 0..60 {
        frame(&mut t, &mut pool, 1 + (i % 2), i == 30);
    }
    for (i, f) in t.recent().enumerate() {
        let rows: Duration = f.rows.iter().sum();
        let total = rows + f.steps[0] + f.save_point;
        let error = (ms(f.main_thread) - ms(total)).abs() / ms(f.main_thread);
        assert!(
            error < 0.01,
            "frame {i}: {:?} against {total:?}",
            f.main_thread
        );
    }

    // A job result that takes 2 ms to apply raises only the worker-results time.
    frame(&mut t, &mut pool, 1, false);
    let before = *t.last();
    pool.submit(
        JobClass::Urgent,
        || (),
        |(), ()| {
            spin(2_000);
        },
    );
    pool.wait_for_results(1);
    frame(&mut t, &mut pool, 1, false);
    let after = *t.last();
    for row in BudgetRow::ALL {
        let raise = ms(after.row(row)) - ms(before.row(row));
        if row == BudgetRow::WorkerResults {
            assert!((raise - 2.0).abs() <= 0.1, "worker results rose {raise} ms");
        } else {
            assert!(raise.abs() <= 0.1, "{row} rose {raise} ms");
        }
    }
}

/// A logger that keeps the warnings.
struct Warnings(Mutex<Vec<String>>);

static WARNINGS: Warnings = Warnings(Mutex::new(Vec::new()));

impl Log for Warnings {
    fn enabled(&self, m: &Metadata<'_>) -> bool {
        m.level() <= Level::Warn
    }

    fn log(&self, r: &Record<'_>) {
        if r.level() <= Level::Warn {
            self.0.lock().unwrap().push(r.args().to_string());
        }
    }

    fn flush(&self) {}
}

fn warnings() -> usize {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        log::set_logger(&WARNINGS).unwrap();
        log::set_max_level(log::LevelFilter::Warn);
    });
    WARNINGS.0.lock().unwrap().len()
}

/// A frame with no work.
fn empty_frame(t: &mut Timers) {
    t.begin_frame();
    for step in 0..8 {
        t.begin_step(step);
        t.end_step();
    }
    t.end_frame();
}

// req: ENG-CORE-068
#[test]
fn bad_capture_requests_are_dropped_with_a_warning() {
    let root = dir("bad");
    let mut t = timers(&root);
    let start = warnings();
    assert!(!t.start_capture(0));
    assert!(!t.start_capture(100_001));
    assert_eq!(warnings(), start + 2);

    assert!(t.start_capture(600));
    empty_frame(&mut t);
    assert!(!t.start_capture(10));
    assert_eq!(warnings(), start + 3);
    for _ in 1..600 {
        empty_frame(&mut t);
    }
    let (_, rows) = csv_rows(&newest(&root.join("captures")));
    assert_eq!(rows.len(), 600, "the first capture's file is complete");

    let root = dir("unwritable");
    let mut t = timers(&root);
    t.fail_capture_writes();
    assert!(t.start_capture(5));
    for _ in 0..5 {
        empty_frame(&mut t);
    }
    assert_eq!(warnings(), start + 4);
    assert!(!root.join("captures").exists(), "no file");
    empty_frame(&mut t); // the game keeps running
}

// req: ENG-CORE-013
/// A reference-machine benchmark: it measures only when `MUDWRIGHT_TIMER_PAIRS` holds the
/// timer pairs per frame of a benchmark-scene capture, and passes without it. (Ignored tests
/// are the device tests, which `just test-devices` runs.)
#[test]
fn timer_cost_fits_its_budget() {
    let Ok(pairs) = std::env::var("MUDWRIGHT_TIMER_PAIRS") else {
        return;
    };
    let pairs_per_frame: f64 = pairs.parse().expect("MUDWRIGHT_TIMER_PAIRS is a number");
    let mut t = Timers::new(dir("cost"));
    t.begin_frame();
    // 1,000,000 pairs in 1,000 batches; the median batch gives the median pair cost.
    let mut batches: Vec<Duration> = (0..1_000)
        .map(|_| {
            let start = std::time::Instant::now();
            for _ in 0..1_000 {
                t.begin_step(3);
                t.end_step();
            }
            start.elapsed() / 1_000
        })
        .collect();
    batches.sort_unstable();
    let median = batches[batches.len() / 2];
    let per_frame = median.as_secs_f64() * 1_000.0 * pairs_per_frame;
    println!("median pair {median:?}, {per_frame:.4} ms per frame");
    assert!(per_frame <= 0.05, "{per_frame} ms per frame");
}

#[test]
fn detail_timers_add_columns_after_the_fixed_ones_and_count_toward_no_row() {
    let root = dir("details");
    let mut t = timers(&root);
    let mut pool = WorkerPool::new();
    let gpu = t.register_detail("gpu_shadows").unwrap();
    let extract = t.register_detail("render_extract").unwrap();
    assert_eq!(
        t.register_detail("gpu_shadows"),
        Some(gpu),
        "same column, same timer"
    );
    assert_eq!(t.detail_columns(), ["gpu_shadows", "render_extract"]);
    assert!(t.start_capture(3));
    assert_eq!(
        t.register_detail("late"),
        None,
        "refused while a capture runs"
    );
    for _ in 0..3 {
        frame_with(&mut t, &mut pool, 1, false, |t| {
            t.add_detail(gpu, Duration::from_micros(2_500));
            t.add_detail(extract, Duration::from_micros(700));
            t.add_detail(extract, Duration::from_micros(300));
        });
    }
    let last = *t.last();
    assert_eq!(last.detail(extract), Duration::from_millis(1));
    let without = {
        let mut u = timers(dir("details-none"));
        frame(&mut u, &mut pool, 1, false);
        *u.last()
    };
    assert_eq!(last.rows, without.rows, "details count toward no row");
    assert_eq!(last.main_thread, without.main_thread);

    let (header, rows) = csv_rows(&newest(&root.join("captures")));
    assert_eq!(
        header,
        format!("{},gpu_shadows,render_extract", capture_header())
    );
    for row in &rows {
        assert_eq!(row.len(), 27);
        assert_eq!(row[25], "2.500");
        assert_eq!(row[26], "1.000");
    }

    let mut full = timers(dir("details-full"));
    let names: Vec<&'static str> = (0..=mudwright_core::timers::MAX_DETAILS)
        .map(|i| &*format!("d{i}").leak())
        .collect();
    let registered = names.iter().filter(|n| full.register_detail(n).is_some());
    assert_eq!(registered.count(), mudwright_core::timers::MAX_DETAILS);
}
