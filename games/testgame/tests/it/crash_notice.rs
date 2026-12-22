//! The crash notice: the first start after a run that left a crash or hang report tells the
//! player, over the main menu, and offers to open the report folder (ENG-DIAG-005).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// The log line of the notice's texts, from the text-logging hook.
const SHOWS: &str = "test hook: crash_notice shows: ";
/// The start of the notice's message in English.
const MESSAGE: &str = "A problem in an earlier run";

/// A fresh user data folder, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-crash-notice-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.0.join("log.txt")).unwrap_or_default()
    }

    fn reports(&self) -> PathBuf {
        self.0.join(mudwright::CRASH_REPORTS)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A run of the test game with SDL's dummy video driver, the test hooks on, and the notice's
/// texts logged.
fn run(dir: &Dir, hooks: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_testgame"))
        .arg("--user-data")
        .arg(&dir.0)
        .args(["--test-hooks", "--test-log-texts", "crash_notice"])
        .args(hooks)
        .env("SDL_VIDEO_DRIVER", "dummy")
        .output()
        .expect("start the test game")
}

/// The report files in the report folder, by name.
fn reports(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|d| {
            d.filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".txt"))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// Waits until the crash helper of the last run has exited: it deletes the shared memory
/// then, so it writes no report later.
fn helper_exited(dir: &Dir) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let shared = || {
        std::fs::read_dir(dir.reports()).is_ok_and(|d| {
            d.filter_map(Result::ok)
                .any(|e| e.path().extension().is_some_and(|x| x == "shared"))
        })
    };
    while shared() {
        assert!(Instant::now() < deadline, "the crash helper still runs");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A run that quits at frame 30, showing no notice.
fn assert_no_notice(dir: &Dir) {
    let out = run(dir, &["--test-quit-at-frame", "30"]);
    let log = dir.log();
    assert!(out.status.success(), "{log}");
    assert!(!log.contains(SHOWS), "{log}");
}

// req: ENG-DIAG-005
#[test]
fn the_start_after_a_panic_tells_the_player_once_and_opens_the_report_folder() {
    let dir = Dir::new("panic");
    // A first start has no report to tell of.
    assert_no_notice(&dir);
    let out = run(&dir, &["--test-panic-at-frame", "10"]);
    assert!(!out.status.success(), "{}", dir.log());
    helper_exited(&dir);
    let before = reports(&dir.reports());
    assert!(before.iter().any(|n| n.contains("-panic")), "{before:?}");

    // The notice holds focus over the main menu: Left reaches its open-folder button, and
    // Return opens the folder and closes the notice.
    let out = run(
        &dir,
        &[
            "--test-key-on-text",
            "crash_notice",
            MESSAGE,
            "Left",
            "--test-key-on-text",
            "crash_notice",
            MESSAGE,
            "Return",
            "--test-quit-at-frame",
            "60",
        ],
    );
    let log = dir.log();
    assert!(out.status.success(), "{log}");
    let menu = log
        .find("application state: boot -> main_menu")
        .expect(&log);
    let shown = log.find(&format!("{SHOWS}{MESSAGE}")).expect(&log);
    assert!(menu < shown, "{log}");
    // The log names the home folder by its placeholder, which holds the temporary folder on
    // Windows.
    let opened = log[shown..]
        .lines()
        .position(|l| {
            l.contains("test hook: opens the folder ") && l.ends_with(mudwright::CRASH_REPORTS)
        })
        .expect(&log);
    let closed = log[shown..]
        .lines()
        .skip(opened)
        .any(|l| l.trim_end().ends_with(SHOWS.trim_end()));
    assert!(closed, "the notice closes: {log}");
    // The next start tells of nothing: the report was told.
    assert_eq!(reports(&dir.reports()), before);
    assert_no_notice(&dir);
}

// req: ENG-DIAG-005
#[test]
fn the_start_after_a_recovered_hang_tells_the_player() {
    let dir = Dir::new("hang");
    // A 12 s block: a hang report after 10 s, and the game runs on and quits.
    let out = run(
        &dir,
        &[
            "--test-block-at-frame",
            "10",
            "12",
            "--test-quit-at-frame",
            "40",
        ],
    );
    assert!(out.status.success(), "{}", dir.log());
    assert!(!dir.log().contains(SHOWS), "{}", dir.log());
    helper_exited(&dir);
    let left = reports(&dir.reports());
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].contains("-hang"), "{left:?}");

    let out = run(&dir, &["--test-quit-at-frame", "30"]);
    let log = dir.log();
    assert!(out.status.success(), "{log}");
    assert!(log.contains(&format!("{SHOWS}{MESSAGE}")), "{log}");
    assert_no_notice(&dir);
}
