//! The panic hook and the crash report it writes (ENG-CORE, Logging; ENG-ARCH, Error
//! handling and panics), and the crash helper that writes minidumps and the reports of crashes
//! that are not panics (ENG-DIAG, Crash reports).

mod client;
mod debug;
mod hang;
mod helper;
mod region;
pub(crate) mod reports;

pub(crate) use region::Region;

pub use client::{
    HangPause, HelperError, frame_done, pause_hang_watch, simulate_suspend_for_test,
    stall_helper_for_test, start_helper, stop_helper,
};
pub use debug::{Allocator, DebugCrash, debug_crash};
pub use helper::run_helper_if_asked;
pub use reports::{
    DUMP_EXTENSION, KEEP, Kind, REPORT_EXTENSION, SEEN_FILE, mark_seen, unseen_report,
};

use std::backtrace::Backtrace;
use std::fmt::Write as _;
use std::io::{self, Write};
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, TryLockError};
use std::time::SystemTime;

use crate::logging::LogSink;

/// A crash report section that a crate above core registered, with its latest text.
#[derive(Clone)]
pub struct Section {
    index: usize,
    name: &'static str,
    text: Arc<Mutex<String>>,
}

impl Section {
    /// Replaces the section's text.
    pub fn set(&self, text: impl Into<String>) {
        let mut current = self.text.lock().unwrap_or_else(PoisonError::into_inner);
        *current = text.into();
        if let Some(region) = client::region() {
            region.put_section(self.index, self.name, &current);
        }
    }
}

fn sections() -> &'static Mutex<Vec<(&'static str, Section)>> {
    static SECTIONS: OnceLock<Mutex<Vec<(&'static str, Section)>>> = OnceLock::new();
    SECTIONS.get_or_init(Mutex::default)
}

/// Registers a crash report section, such as the build version or the active mods; the hook
/// writes each section's latest text in registration order.
pub fn register_section(name: &'static str, text: impl Into<String>) -> Section {
    let mut sections = sections().lock().unwrap_or_else(PoisonError::into_inner);
    let section = Section {
        index: sections.len(),
        name,
        text: Arc::new(Mutex::new(String::new())),
    };
    sections.push((name, section.clone()));
    drop(sections);
    section.set(text);
    section
}

/// Copies every section into the shared memory, which mirrors them from then on.
fn mirror_sections(region: &Region) {
    let sections = sections().lock().unwrap_or_else(PoisonError::into_inner);
    for (name, section) in sections.iter() {
        let text = section.text.lock().unwrap_or_else(PoisonError::into_inner);
        region.put_section(section.index, name, &text);
    }
}

/// The log ring buffer's mirror in the shared memory, if the crash helper runs; the ring
/// buffer writes each line there under its slot's lock.
pub(crate) fn mirror_line(seq: u64, line: &str) {
    if let Some(region) = client::region() {
        region.put_line(seq, line);
    }
}

/// The ring buffer's capacity is the shared memory's, so a line has the same slot in both.
const _: () = assert!(crate::logging::RING_LINES == region::LINES);

/// Where the hook writes reports: a directory in the user data directory, with the system's
/// temporary directory as the fallback.
struct Hook {
    sink: Arc<LogSink>,
    dir: PathBuf,
}

/// Held while a report is written, so a second panicking thread waits for the first report.
/// Where a panic aborts, the first report keeps it until the process ends, so a thread that
/// panics meanwhile writes no second report, partial or whole.
static REPORTING: Mutex<()> = Mutex::new(());

/// Installs the panic hook: it flushes the log file unless another thread holds the log
/// buffer, then writes the crash report to `dir`, or to the temporary directory if that
/// fails, and to standard error.
pub fn install_panic_hook(sink: Arc<LogSink>, dir: impl Into<PathBuf>) {
    let hook = Hook {
        sink,
        dir: dir.into(),
    };
    std::panic::set_hook(Box::new(move |info| hook.run(info)));
}

impl Hook {
    fn run(&self, info: &PanicHookInfo<'_>) {
        let first = REPORTING.lock().unwrap_or_else(PoisonError::into_inner);
        // The backtrace can take seconds to resolve. A panic that gets stuck still leaves a hang
        // report, 10 s from here.
        client::restart_hang_watch();
        // The flush first, so the ring buffer has the count of repeats it writes.
        self.sink.try_flush();
        let report = report(info, &self.sink.ring_lines());
        let report = self.sink.redactor().apply(&report).into_owned();
        let mut written = write_report(&self.dir, &report);
        if written.is_none() {
            written = write_report(&std::env::temp_dir(), &report);
        }
        let mut stderr = io::stderr();
        // Standard error may be missing (Windows GUI builds); the file has the report then.
        let _ = stderr.write_all(report.as_bytes());
        if let Some(path) = &written {
            let _ = writeln!(stderr, "crash report written to {}", path.display());
        }
        client::dump_for_panic(written.as_deref());
        // The abort follows the hook; until it does, every other panicking thread waits.
        if cfg!(panic = "abort") {
            std::mem::forget(first);
        }
    }
}

/// The report's text: the panic message and where it happened, a backtrace, every
/// registered section, and the ring buffer's log lines.
fn report(info: &PanicHookInfo<'_>, lines: &[String]) -> String {
    let message = info
        .payload()
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| info.payload().downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(no message)".to_owned());
    let thread = std::thread::current();
    let mut out = String::new();
    let _ = writeln!(out, "Panic: {message}");
    if let Some(at) = info.location() {
        let _ = writeln!(out, "At: {at}");
    }
    let _ = writeln!(out, "Thread: {}", thread.name().unwrap_or("unnamed"));
    let _ = writeln!(out, "\nBacktrace:\n{}", Backtrace::force_capture());
    match sections().try_lock() {
        Ok(sections) => write_sections(&mut out, &sections),
        Err(TryLockError::Poisoned(p)) => write_sections(&mut out, &p.into_inner()),
        Err(TryLockError::WouldBlock) => out.push_str("\n(sections unavailable)\n"),
    }
    let _ = writeln!(out, "\nLast {} log lines:", lines.len());
    for line in lines {
        out.push_str(line);
    }
    out
}

fn write_sections(out: &mut String, sections: &[(&'static str, Section)]) {
    for (name, section) in sections {
        let text = match section.text.try_lock() {
            Ok(t) => t.clone(),
            Err(TryLockError::Poisoned(p)) => p.into_inner().clone(),
            Err(TryLockError::WouldBlock) => "(unavailable)".to_owned(),
        };
        let _ = writeln!(out, "\n{name}:\n{text}");
    }
}

/// Writes the report to a new file in `dir`; returns its path, or none if it can't.
fn write_report(dir: &Path, report: &str) -> Option<PathBuf> {
    let (mut file, path) = reports::create(dir, Kind::Panic, SystemTime::now()).ok()?;
    file.write_all(report.as_bytes()).ok().map(|()| path)
}
