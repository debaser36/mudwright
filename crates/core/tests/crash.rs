//! The panic hook and the crash report (ENG-CORE, Logging). The hook is global, so each
//! scenario runs in a child process: the parent runs this test binary again with the
//! scenario's name and directory, lets the child panic, and reads what it left.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::thread;

use mudwright_core::crash::{install_panic_hook, register_section};
use mudwright_core::logging::{self, LOG_FILE};
use mudwright_core::{LogConfig, LogSink, WorkerPool};

const SCENARIO: &str = "MUDWRIGHT_CRASH_SCENARIO";
const DIR: &str = "MUDWRIGHT_CRASH_DIR";

/// The user data directory of a scenario, which the child logs into and reports to.
struct Child {
    dir: PathBuf,
}

impl Child {
    fn run(scenario: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("mudwright-crash-{}-{scenario}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["crash_child", "--exact", "--nocapture", "--test-threads=1"])
            .env(SCENARIO, scenario)
            .env(DIR, &dir)
            .output()
            .unwrap();
        assert!(!out.status.success(), "the child panicked");
        Self { dir }
    }

    fn reports(&self) -> Vec<String> {
        let dir = self.dir.join("crash-reports");
        let mut paths: Vec<PathBuf> = fs::read_dir(&dir)
            .map(|d| d.map(|e| e.unwrap().path()).collect())
            .unwrap_or_default();
        paths.sort();
        paths
            .iter()
            .map(|p| fs::read_to_string(p).unwrap())
            .collect()
    }

    fn log(&self) -> String {
        fs::read_to_string(self.dir.join(LOG_FILE)).unwrap_or_default()
    }
}

/// Starts the child's sink and hook, as a game start does.
fn start(dir: &Path, log_dir: &Path) -> Arc<LogSink> {
    let sink = LogSink::start(LogConfig {
        dir: log_dir.to_path_buf(),
        cook: false,
        filter: Some("trace".to_owned()),
        stderr: None,
    });
    logging::install(Arc::clone(&sink));
    install_panic_hook(Arc::clone(&sink), dir.join("crash-reports"));
    sink
}

/// Runs a scenario when the parent asked for one; otherwise does nothing.
#[test]
fn crash_child() {
    let Ok(scenario) = std::env::var(SCENARIO) else {
        return;
    };
    let dir = PathBuf::from(std::env::var(DIR).unwrap());
    match scenario.as_str() {
        "sources" => {
            let sink = start(&dir, &dir);
            let mut pool = WorkerPool::<()>::new();
            log::info!(target: "mudwright_render", "line from an engine crate");
            log::info!(target: "testgame", "line from the test game");
            log::info!(target: "wgpu_core::device", "line from a third-party crate");
            let audio = sink.audio_logger();
            thread::spawn(move || audio.log("line from the audio callback"))
                .join()
                .unwrap();
            sink.drain_audio(); // step 1 of the next frame
            sink.submit_writer(&mut pool); // end of step 7
            panic!("test hook: panic one frame later");
        }
        "unwritable" => {
            // The user data directory is a file, so the log file can't be opened.
            let blocked = dir.join("not-a-directory");
            fs::write(&blocked, b"").unwrap();
            let _sink = start(&dir, &blocked);
            log::info!(target: "testgame", "line while the log file is unwritable");
            panic!("test hook: panic with an unwritable log file");
        }
        "sections" => {
            let _sink = start(&dir, &dir);
            let version = register_section("Build version", "0.0.0-old");
            register_section("Active mods", "the mod list has not been read yet");
            version.set("1.2.3-updated");
            log::info!(target: "testgame", "the last line before the panic");
            panic!("test hook: panic after a section update");
        }
        "held" => {
            let sink = start(&dir, &dir);
            log::info!(target: "testgame", "a line before the hold");
            sink.hold_next_log_call();
            let holder = Arc::clone(&sink);
            thread::spawn(move || {
                log::info!(target: "testgame", "a line whose call is held");
                drop(holder);
            });
            sink.wait_until_held();
            panic!("test hook: panic while another thread is inside a log call");
        }
        other => panic!("unknown scenario {other}"),
    }
}

// req: ENG-CORE-011
#[test]
fn lines_from_every_source_reach_the_log_file_and_the_report() {
    let child = Child::run("sources");
    let reports = child.reports();
    assert_eq!(reports.len(), 1);
    let log = child.log();
    for line in [
        "line from an engine crate",
        "line from the test game",
        "line from a third-party crate",
        "line from the audio callback",
    ] {
        assert!(log.contains(line), "log file: {line}");
        assert!(reports[0].contains(line), "crash report: {line}");
    }
    assert!(reports[0].contains("test hook: panic one frame later"));
    assert!(reports[0].contains("Backtrace:"));
}

// req: ENG-CORE-046
#[test]
fn with_an_unwritable_log_file_the_report_still_has_the_lines() {
    let child = Child::run("unwritable");
    let reports = child.reports();
    assert_eq!(reports.len(), 1);
    assert!(reports[0].contains("line while the log file is unwritable"));
    assert_eq!(reports[0].matches("can't write the log file").count(), 1);
}

// req: ENG-CORE-060
#[test]
fn the_report_has_every_section_s_latest_text_and_the_ring_buffer() {
    let child = Child::run("sections");
    let report = &child.reports()[0];
    assert!(report.contains("Build version:\n1.2.3-updated"), "{report}");
    assert!(!report.contains("0.0.0-old"));
    let version = report.find("Build version").unwrap();
    let mods = report.find("Active mods").unwrap();
    assert!(version < mods, "in registration order");
    assert!(report.contains("the last line before the panic"));

    let child = Child::run("held");
    let reports = child.reports();
    assert_eq!(reports.len(), 1, "the hook didn't wait for the held buffer");
    assert!(reports[0].contains("a line before the hold"));
}
