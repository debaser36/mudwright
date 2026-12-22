//! The crash helper (ENG-DIAG, Crash reports; ADR-0032). Each scenario runs in a child
//! process, which starts the helper as this test binary again in the helper mode; the parent
//! reads the reports and minidumps they leave.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use mudwright_core::crash::{
    DUMP_EXTENSION, KEEP, frame_done, install_panic_hook, register_section, run_helper_if_asked,
    stall_helper_for_test, start_helper, stop_helper,
};
use mudwright_core::logging::{self, LOG_FILE};
use mudwright_core::{LogConfig, LogSink};

const SCENARIO: &str = "MUDWRIGHT_HELPER_SCENARIO";
const DIR: &str = "MUDWRIGHT_HELPER_DIR";
const CHILD: &str = "crash_helper::crash_helper_child";

/// A scenario's user data directory.
struct Run {
    dir: PathBuf,
    out: Output,
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mudwright-helper-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn child(scenario: &str, dir: &Path) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([CHILD, "--exact", "--nocapture", "--test-threads=1"])
        .env(SCENARIO, scenario)
        .env(DIR, dir);
    command
}

impl Run {
    fn new(scenario: &str) -> Self {
        Self::in_dir(scenario, scratch(scenario))
    }

    fn in_dir(scenario: &str, dir: PathBuf) -> Self {
        let out = child(scenario, &dir).output().unwrap();
        Self { dir, out }
    }

    fn reports_dir(&self) -> PathBuf {
        self.dir.join("crash-reports")
    }

    /// The reports, sorted by name, with their text.
    fn reports(&self) -> Vec<(PathBuf, String)> {
        reports(&self.reports_dir())
    }

    fn only_report(&self) -> (PathBuf, String) {
        let reports = self.reports();
        assert_eq!(reports.len(), 1, "{reports:?}\n{}", self.stderr());
        reports.into_iter().next().unwrap()
    }

    fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.out.stderr).into_owned()
    }

    /// The address of the debug command the child ran.
    fn command_address(&self) -> u64 {
        fs::read_to_string(self.dir.join("command"))
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }
}

fn reports(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut paths = files(dir, "txt");
    paths.sort();
    paths
        .into_iter()
        .map(|p| {
            let text = fs::read_to_string(&p).unwrap();
            (p, text)
        })
        .collect()
}

fn files(dir: &Path, extension: &str) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .map(|d| {
            d.map(|e| e.unwrap().path())
                .filter(|p| p.extension().is_some_and(|e| e == extension))
                .collect()
        })
        .unwrap_or_default()
}

/// Waits until `done` holds, at most `limit`; returns whether it did.
fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if done() {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    done()
}

/// Whether the helper of a scenario has exited: it deletes the shared memory then.
fn helper_exited(run: &Run) -> bool {
    wait_until(Duration::from_secs(10), || {
        files(&run.reports_dir(), "shared").is_empty()
    })
}

/// The faulting thread's stack memory in a minidump, read from its exception and thread list
/// streams; also checks the file is a minidump.
fn faulting_stack(dump: &[u8]) -> Vec<u8> {
    let u32_at = |at: usize| u32::from_le_bytes(dump[at..at + 4].try_into().unwrap());
    let u64_at = |at: usize| u64::from_le_bytes(dump[at..at + 8].try_into().unwrap());
    assert_eq!(&dump[..4], b"MDMP", "not a minidump");
    let (count, directory) = (u32_at(8) as usize, u32_at(12) as usize);
    let stream = |kind: u32| {
        (0..count)
            .map(|i| directory + 12 * i)
            .find(|&at| u32_at(at) == kind)
            .map(|at| u32_at(at + 8) as usize)
    };
    const THREAD_LIST: u32 = 3;
    const EXCEPTION: u32 = 6;
    let thread = u32_at(stream(EXCEPTION).expect("no exception stream"));
    let list = stream(THREAD_LIST).expect("no thread list");
    let entry = (0..u32_at(list) as usize)
        .map(|i| list + 4 + 48 * i)
        .find(|&at| u32_at(at) == thread)
        .expect("the faulting thread isn't in the thread list");
    let _start = u64_at(entry + 24);
    let (size, rva) = (u32_at(entry + 32) as usize, u32_at(entry + 36) as usize);
    dump[rva..rva + size].to_vec()
}

/// Checks a minidump: at most 16 MB (ENG-DIAG-003), and its faulting thread's stack holds a
/// return address into the debug command, so its backtrace reaches it.
fn check_dump(path: &Path, command: u64) {
    let dump = fs::read(path).unwrap();
    assert!(dump.len() <= 16 << 20, "{} bytes", dump.len());
    let stack = faulting_stack(&dump);
    let reaches = stack
        .as_chunks::<8>()
        .0
        .iter()
        .map(|w| u64::from_le_bytes(*w))
        .any(|word| (command..command + 1024).contains(&word));
    assert!(
        reaches,
        "no return address into the debug command at {command:#x}"
    );
}

// req: ENG-DIAG-021, ENG-DIAG-003
#[test]
fn a_panic_on_the_main_thread_leaves_a_report_and_a_minidump_reaching_the_command() {
    let run = Run::new("panic_main");
    let (report, text) = run.only_report();
    assert!(text.contains("Panic: debug command: panic"), "{text}");
    assert!(text.contains("the last line before the panic"), "{text}");
    check_dump(
        &report.with_extension(DUMP_EXTENSION),
        run.command_address(),
    );
}

// req: ENG-DIAG-021, ENG-DIAG-003
#[test]
fn a_panic_on_a_worker_thread_leaves_a_report_and_a_minidump_reaching_the_command() {
    let run = Run::new("panic_worker");
    let (report, text) = run.only_report();
    assert!(text.contains("Thread: worker"), "{text}");
    check_dump(
        &report.with_extension(DUMP_EXTENSION),
        run.command_address(),
    );
}

#[cfg(unix)]
const SEGV: &str = "Crash: signal 11 (SIGSEGV)";
#[cfg(windows)]
const SEGV: &str = "Crash: exception 0xC0000005 (EXCEPTION_ACCESS_VIOLATION)";

// req: ENG-DIAG-003
#[test]
fn a_fault_in_a_c_library_call_leaves_a_crash_report_and_a_minidump() {
    let run = Run::new("segv");
    let (report, text) = run.only_report();
    assert!(
        report.to_str().unwrap().ends_with("-crash.txt"),
        "{report:?}"
    );
    assert!(text.contains(SEGV), "{text}");
    for expected in [
        "Build version:\n1.2.3",
        "Active mods:\nbase, extra",
        "Application state:\nplay",
        "the last line before the crash",
    ] {
        assert!(text.contains(expected), "{expected}: {text}");
    }
    let dump = report.with_extension(DUMP_EXTENSION);
    assert!(text.contains(&format!(
        "Minidump: {}",
        dump.file_name().unwrap().to_str().unwrap()
    )));
    check_dump(&dump, run.command_address());
}

#[test]
fn a_stack_overflow_leaves_a_crash_report_and_a_minidump() {
    let run = Run::new("overflow");
    let (report, text) = run.only_report();
    #[cfg(unix)]
    assert!(text.contains("Crash: signal 11 (SIGSEGV)"), "{text}");
    #[cfg(windows)]
    assert!(text.contains("EXCEPTION_STACK_OVERFLOW"), "{text}");
    let dump = fs::read(report.with_extension(DUMP_EXTENSION)).unwrap();
    assert!(dump.starts_with(b"MDMP") && dump.len() <= 16 << 20);
}

#[test]
fn a_killed_game_leaves_a_lost_report_with_the_last_lines() {
    let dir = scratch("lost");
    let mut game = child("lost", &dir).spawn().unwrap();
    assert!(wait_until(Duration::from_secs(10), || dir
        .join("ready")
        .exists()));
    // SIGKILL on Linux, TerminateProcess on Windows.
    game.kill().unwrap();
    game.wait().unwrap();
    let reports_dir = dir.join("crash-reports");
    // The helper writes the report when it sees the game end, then exits.
    assert!(wait_until(Duration::from_secs(10), || {
        files(&reports_dir, "shared").is_empty()
    }));
    let all = reports(&reports_dir);
    assert_eq!(all.len(), 1);
    let (report, text) = &all[0];
    assert!(
        report.to_str().unwrap().ends_with("-lost.txt"),
        "{report:?}"
    );
    assert!(text.contains("the last line before the kill"), "{text}");
    assert!(text.contains("Application state:\nplay"), "{text}");
    assert!(files(&reports_dir, DUMP_EXTENSION).is_empty());
}

#[test]
fn a_clean_exit_leaves_no_report() {
    let run = Run::new("clean");
    assert!(run.out.status.success(), "{}", run.stderr());
    assert!(helper_exited(&run));
    assert!(run.reports().is_empty());
}

// req: ENG-DIAG-020
#[test]
fn without_a_helper_a_panic_still_writes_its_report() {
    let run = Run::new("no_helper");
    let log = fs::read_to_string(run.dir.join(LOG_FILE)).unwrap();
    assert_eq!(
        log.matches("the crash helper can't start").count(),
        1,
        "{log}"
    );
    let warning = log
        .lines()
        .find(|l| l.contains("the crash helper can't start"))
        .unwrap();
    assert_eq!(warning.split_whitespace().nth(1), Some("WARN"), "{warning}");
    let (report, text) = run.only_report();
    assert!(text.contains("Panic: debug command: panic"), "{text}");
    assert!(!report.with_extension(DUMP_EXTENSION).exists());
}

// req: ENG-DIAG-020
#[test]
fn with_the_helper_stalled_a_panic_ends_the_process_within_6_s_with_its_report() {
    let run = Run::new("stalled");
    // The frame signal never waits on the helper: 10,000 frames' signals take as long
    // stalled as before, far under a frame's time either way.
    let took = |name: &str| -> Duration {
        Duration::from_nanos(
            fs::read_to_string(run.dir.join(name))
                .unwrap()
                .parse()
                .unwrap(),
        )
    };
    let (before, after) = (took("signals before"), took("signals stalled"));
    assert!(
        after <= before * 4 + Duration::from_millis(1),
        "{before:?} {after:?}"
    );
    let ended = SystemTime::now();
    let (report, text) = run.only_report();
    // From the written report, which the wait for the helper follows: a development build on a
    // slow Windows runner takes seconds to resolve the backtrace before it.
    let written = fs::metadata(&report).unwrap().modified().unwrap();
    let took = ended.duration_since(written).unwrap();
    assert!(took <= Duration::from_secs(6), "{took:?}");
    assert!(text.contains("Panic: debug command: panic"), "{text}");
}

// The panic comes 7 s after the last frame, as after a backtrace that takes seconds to resolve,
// and waits its 5 s for the stalled helper: 12 s without a frame, but the game is ending.
// req: ENG-DIAG-002
#[test]
fn a_panic_over_10_s_after_the_last_frame_is_not_reported_as_a_hang_too() {
    let run = Run::new("stalled_late");
    let (_, text) = run.only_report();
    assert!(text.contains("Panic: debug command: panic"), "{text}");
}

// req: ENG-DIAG-007
#[test]
fn after_12_panics_the_next_start_keeps_the_10_newest_reports_with_their_minidumps() {
    let dir = scratch("retention");
    let mut names = Vec::new();
    for _ in 0..12 {
        let run = Run::in_dir("panic_main", dir.clone());
        // Names come from the panic hook: a pruned report's name can come again.
        let stderr = run.stderr();
        let newest = stderr
            .lines()
            .find_map(|l| l.strip_prefix("crash report written to "))
            .map(PathBuf::from)
            .unwrap_or_else(|| panic!("no report: {stderr}"));
        assert!(
            newest.with_extension(DUMP_EXTENSION).exists(),
            "no minidump for {newest:?}: {stderr}\n{}",
            fs::read_to_string(dir.join(LOG_FILE)).unwrap_or_default()
        );
        names.push(newest);
    }
    let run = Run::in_dir("clean", dir.clone());
    assert!(helper_exited(&run));
    let kept: Vec<PathBuf> = run.reports().into_iter().map(|(p, _)| p).collect();
    let mut newest = names[12 - KEEP..].to_vec();
    newest.sort();
    assert_eq!(kept, newest);
    for report in &kept {
        assert!(report.with_extension(DUMP_EXTENSION).exists(), "{report:?}");
    }
    assert_eq!(files(&run.reports_dir(), DUMP_EXTENSION).len(), KEEP);
}

/// Starts the child's sink, panic hook, and helper, as a game start does; returns whether the
/// helper started.
fn start(dir: &Path, helper: Command) -> (Arc<LogSink>, bool) {
    let sink = LogSink::start(LogConfig {
        dir: dir.to_path_buf(),
        cook: false,
        filter: Some("trace".to_owned()),
        stderr: None,
        home: None,
    });
    logging::install(Arc::clone(&sink));
    let reports = dir.join("crash-reports");
    install_panic_hook(Arc::clone(&sink), &reports);
    register_section("Build version", "1.2.3");
    register_section("Active mods", "base, extra");
    let started = start_helper(helper, &reports, &sink).is_ok();
    register_section("Application state", "play");
    (sink, started)
}

fn note(dir: &Path, name: &str, text: impl ToString) {
    fs::write(dir.join(name), text.to_string()).unwrap();
}

#[inline(never)]
fn panic_command() {
    panic!("debug command: panic");
}

unsafe extern "C" {
    fn strlen(s: *const std::ffi::c_char) -> usize;
}

#[inline(never)]
fn c_library_call(s: *const std::ffi::c_char) -> usize {
    // SAFETY: not safe at all: the debug command passes a null pointer on purpose, so the C
    // library faults.
    let n = unsafe { strlen(std::hint::black_box(s)) };
    std::hint::black_box(n)
}

#[inline(never)]
fn segv_command() {
    // Not a tail call, so the command's frame stays on the stack.
    std::hint::black_box(c_library_call(std::ptr::null()));
}

#[inline(never)]
fn overflow(depth: u64) -> u64 {
    let frame = std::hint::black_box([depth; 512]);
    if frame[1] == u64::MAX {
        return 0;
    }
    frame[0] + overflow(depth + 1)
}

/// Runs a scenario when the parent asked for one, or the helper when the child started it;
/// otherwise does nothing.
#[test]
fn crash_helper_child() {
    if run_helper_if_asked().is_some() {
        std::process::exit(0);
    }
    let Ok(scenario) = std::env::var(SCENARIO) else {
        return;
    };
    let dir = PathBuf::from(std::env::var(DIR).unwrap());
    let helper = child("helper", &dir);
    match scenario.as_str() {
        "panic_main" => {
            let (_sink, started) = start(&dir, helper);
            assert!(started);
            log::info!(target: "testgame", "the last line before the panic");
            note(&dir, "command", panic_command as fn() as usize);
            panic_command();
        }
        "panic_worker" => {
            let (_sink, started) = start(&dir, helper);
            assert!(started);
            note(&dir, "command", panic_command as fn() as usize);
            let worker = thread::Builder::new()
                .name("worker".to_owned())
                .spawn(panic_command)
                .unwrap();
            let _ = worker.join();
            std::process::exit(1);
        }
        "segv" => {
            let (_sink, started) = start(&dir, helper);
            assert!(started);
            log::info!(target: "testgame", "the last line before the crash");
            note(&dir, "command", segv_command as fn() as usize);
            segv_command();
        }
        "overflow" => {
            let (_sink, started) = start(&dir, helper);
            assert!(started);
            std::hint::black_box(overflow(0));
        }
        "lost" => {
            let (_sink, started) = start(&dir, helper);
            assert!(started);
            log::info!(target: "testgame", "the last line before the kill");
            note(&dir, "ready", "");
            loop {
                thread::park();
            }
        }
        "clean" => {
            let (sink, started) = start(&dir, helper);
            assert!(started);
            sink.flush();
            stop_helper();
        }
        "no_helper" => {
            let (sink, started) = start(&dir, Command::new(dir.join("no-such-helper")));
            assert!(!started);
            sink.flush();
            panic_command();
        }
        "stalled" => {
            let (_sink, started) = start(&dir, helper);
            assert!(started);
            let signals = || {
                let start = Instant::now();
                for _ in 0..10_000 {
                    frame_done();
                }
                start.elapsed().as_nanos()
            };
            note(&dir, "signals before", signals());
            stall_helper_for_test();
            note(&dir, "signals stalled", signals());
            panic_command();
        }
        "stalled_late" => {
            let (_sink, started) = start(&dir, helper);
            assert!(started);
            frame_done();
            stall_helper_for_test();
            thread::sleep(Duration::from_secs(7));
            panic_command();
        }
        other => panic!("unknown scenario {other}"),
    }
}
