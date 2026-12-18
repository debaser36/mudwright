//! The panic hook and the crash report it writes (ENG-CORE, Logging; ENG-ARCH, Error
//! handling and panics).

use std::backtrace::Backtrace;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, TryLockError};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::logging::LogSink;

/// A crash report section that a crate above core registered, with its latest text.
#[derive(Clone)]
pub struct Section {
    text: Arc<Mutex<String>>,
}

impl Section {
    /// Replaces the section's text.
    pub fn set(&self, text: impl Into<String>) {
        *self.text.lock().unwrap_or_else(PoisonError::into_inner) = text.into();
    }
}

fn sections() -> &'static Mutex<Vec<(&'static str, Section)>> {
    static SECTIONS: OnceLock<Mutex<Vec<(&'static str, Section)>>> = OnceLock::new();
    SECTIONS.get_or_init(Mutex::default)
}

/// Registers a crash report section, such as the build version or the active mods; the hook
/// writes each section's latest text in registration order.
pub fn register_section(name: &'static str, text: impl Into<String>) -> Section {
    let section = Section {
        text: Arc::new(Mutex::new(text.into())),
    };
    sections()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((name, section.clone()));
    section
}

/// Where the hook writes reports: a directory in the user data directory, with the system's
/// temporary directory as the fallback.
struct Hook {
    sink: Arc<LogSink>,
    dir: PathBuf,
}

/// Held while a report is written, so a second panicking thread waits for the first report.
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
        let _first = REPORTING.lock().unwrap_or_else(PoisonError::into_inner);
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
        if let Some(path) = written {
            let _ = writeln!(stderr, "crash report written to {}", path.display());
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
    fs::create_dir_all(dir).ok()?;
    let stem = format!("{}-panic", utc_stamp(SystemTime::now()));
    for n in 1..1_000 {
        let name = if n == 1 {
            format!("{stem}.txt")
        } else {
            format!("{stem}-{n}.txt")
        };
        let path = dir.join(name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => return file.write_all(report.as_bytes()).ok().map(|()| path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
    }
    None
}

/// `YYYYMMDD-HHMMSS` in UTC.
fn utc_stamp(time: SystemTime) -> String {
    let secs = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rest) = (secs / 86_400, secs % 86_400);
    let (year, month, day) = civil_from_days(days as i64);
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

/// The proleptic Gregorian date of a day count since 1970-01-01 (Howard Hinnant's
/// algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn utc_stamps_follow_the_calendar() {
        let at = |secs| utc_stamp(UNIX_EPOCH + Duration::from_secs(secs));
        assert_eq!(at(0), "19700101-000000");
        assert_eq!(at(951_782_400), "20000229-000000");
        assert_eq!(at(1_794_095_999), "20261107-235959");
    }
}
