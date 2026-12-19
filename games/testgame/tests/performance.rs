//! The performance overlay in the test game: off by default, and its four lines shown once
//! the player's setting turns it on (ENG-DIAG-011).

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

/// The log line of the overlay's texts, from the text-logging hook.
const SHOWS: &str = "test hook: performance shows: ";

/// A fresh user data folder, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-performance-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs the test game for 90 frames with SDL's dummy video driver, logging the overlay's
/// texts, and returns its log.
fn run(dir: &Dir) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_testgame"))
        .arg("--user-data")
        .arg(&dir.0)
        .args(["--test-hooks", "--test-log-texts", "performance"])
        .args(["--test-quit-at-frame", "90"])
        .env("SDL_VIDEO_DRIVER", "dummy")
        .output()
        .expect("start the test game");
    let log = std::fs::read_to_string(dir.0.join("log.txt")).unwrap_or_default();
    assert!(out.status.success(), "{log}");
    log
}

// req: ENG-DIAG-011
#[test]
fn the_overlay_setting_shows_the_four_values_in_the_test_game() {
    let dir = Dir::new("off");
    let log = run(&dir);
    assert!(!log.contains(SHOWS), "{log}");

    let dir = Dir::new("on");
    std::fs::write(
        dir.0.join(mudwright_screens::SETTINGS_FILE),
        "[ui]\nperformance_overlay = true\n",
    )
    .unwrap();
    let log = run(&dir);
    let shown = log
        .lines()
        .rev()
        .find_map(|l| l.split_once(SHOWS).map(|(_, t)| t))
        .unwrap_or_else(|| panic!("the overlay shows nothing:\n{log}"));
    let lines: Vec<&str> = shown.split(" | ").collect();
    assert_eq!(lines.len(), 4, "{shown}");
    let number = |line: &str, prefix: &str, suffix: &str| -> f64 {
        let n = line
            .strip_prefix(prefix)
            .and_then(|l| l.strip_suffix(suffix))
            .unwrap_or_else(|| panic!("{line:?} isn't {prefix}…{suffix}"));
        // English groups thousands with commas, as an uncapped frame rate may need.
        n.replace(',', "")
            .parse()
            .unwrap_or_else(|_| panic!("{line:?} has no number"))
    };
    let fps = number(lines[0], "", " FPS");
    let frame = number(lines[1], "Frame ", " ms");
    let cpu = number(lines[2], "CPU ", " ms");
    assert!(fps > 0.0 && frame > 0.0, "{shown}");
    // The frame's main-thread time lies within its interval.
    assert!(cpu <= frame + 0.1, "{shown}");
    // The test game draws no world yet, so it has no GPU time to show.
    assert_eq!(lines[3], "GPU n/a");
}
