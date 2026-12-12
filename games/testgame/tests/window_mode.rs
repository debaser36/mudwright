//! Switching the window mode on the test game's settings screen, by keys alone, as a process
//! on a display server (ENG-PLAT-005): into borderless fullscreen and back to windowed, with
//! no restart, each within 1 s of the key press.

#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// A fresh directory, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-window-mode-{name}-{}-{}",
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

/// A private Xvfb display of 1920×1080 with openbox as its window manager, which borderless
/// fullscreen on X11 needs; both stop on drop.
struct X11 {
    name: String,
    server: Child,
    wm: Child,
}

impl X11 {
    fn start() -> Self {
        let mut server = Command::new("Xvfb")
            .args(["-displayfd", "1", "-screen", "0", "1920x1080x24"])
            .args(["-nolisten", "tcp", "-noreset"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("Xvfb runs (inside the dev shell)");
        let mut line = String::new();
        BufReader::new(server.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let name = format!(":{}", line.trim());
        let started = Dir::new("wm");
        let marker = started.0.join("started");
        let wm = Command::new("openbox")
            .args(["--sm-disable", "--startup"])
            .arg(format!("touch {}", marker.display()))
            .env("DISPLAY", &name)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("openbox runs (inside the dev shell)");
        // Up to 5 s for the window manager to finish starting.
        for _ in 0..500 {
            if marker.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Self { name, server, wm }
    }
}

impl Drop for X11 {
    fn drop(&mut self) {
        for child in [&mut self.wm, &mut self.server] {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// The keys from the main menu: settings, the display tab, down to the window mode, right to
/// borderless fullscreen, keep; right again to windowed, keep.
const KEYS: [(u64, &str); 13] = [
    (30, "Down"),
    (40, "Down"),
    (50, "Down"),
    (60, "Return"),
    (70, "Right"),
    (80, "Return"),
    (90, "Down"),
    (100, "Right"),
    (110, "Left"),
    (120, "Return"),
    (140, "Right"),
    (150, "Left"),
    (160, "Return"),
];

/// Runs the test game on the display `env` names, presses [`KEYS`], and quits at frame 220.
/// Returns the log.
fn switch_both_ways(name: &str, env: &[(&str, Option<&str>)]) -> String {
    let dir = Dir::new(name);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_testgame"));
    cmd.arg("--user-data").arg(&dir.0).arg("--test-hooks");
    for (frame, key) in KEYS {
        cmd.args(["--test-key-at-frame", &frame.to_string(), key]);
    }
    cmd.args(["--test-quit-at-frame", "220"]);
    cmd.env_remove("SDL_VIDEO_DRIVER");
    for (key, value) in env {
        match value {
            Some(v) => cmd.env(key, v),
            None => cmd.env_remove(key),
        };
    }
    let out = cmd.output().expect("start the test game");
    let log = std::fs::read_to_string(dir.0.join("log.txt")).unwrap_or_default();
    assert!(out.status.success(), "{log}");
    // One process throughout: no restart.
    assert_eq!(log.matches("boot -> main_menu").count(), 1, "{log}");
    assert!(log.contains("quitting at frame 220"), "{log}");
    // Kept both times: the settings file holds windowed again.
    let settings = std::fs::read_to_string(dir.0.join("settings.toml")).unwrap();
    assert!(settings.contains("mode = \"windowed\""), "{settings}");
    log
}

/// The seconds a log line is stamped with.
fn stamp(line: &str) -> f64 {
    line.split_whitespace().next().unwrap().parse().unwrap()
}

/// The window mode lines, each with its seconds after the key press that caused it.
fn switches(log: &str) -> Vec<(String, f64)> {
    let mut pressed = None;
    let mut out = Vec::new();
    for line in log.lines() {
        if line.contains("test hook: Right pressed") {
            pressed = Some(stamp(line));
        }
        if let Some((_, rest)) = line.split_once("window mode ") {
            out.push((rest.to_owned(), stamp(line) - pressed.unwrap()));
        }
    }
    out
}

// req: ENG-PLAT-005
#[test]
#[ignore = "device: X11 display"]
fn the_settings_screen_switches_the_window_mode_both_ways_on_x11() {
    let display = X11::start();
    let log = switch_both_ways(
        "x11",
        &[("DISPLAY", Some(&display.name)), ("WAYLAND_DISPLAY", None)],
    );
    assert!(log.contains("display server: x11"), "{log}");
    let switches = switches(&log);
    let modes: Vec<&str> = switches.iter().map(|(m, _)| m.as_str()).collect();
    // Borderless fullscreen covers the display at its own resolution; windowed restores the
    // size and place the window opened with: the default size, centered.
    assert_eq!(
        modes,
        [
            "BorderlessFullscreen: 1920x1080 at (0, 0)",
            "Windowed: 1280x720 at (320, 180)"
        ],
        "{log}"
    );
    for (mode, after) in switches {
        assert!(after < 1.0, "{mode} took {after} s");
    }
}

// req: ENG-PLAT-005
#[test]
#[ignore = "device: Wayland display"]
fn the_settings_screen_switches_into_borderless_fullscreen_on_wayland() {
    let log = switch_both_ways("wayland", &[("DISPLAY", None)]);
    assert!(log.contains("display server: wayland"), "{log}");
    let switches = switches(&log);
    // Weston's headless backend keeps a window fullscreen once it is, so only the switch
    // into borderless fullscreen shows a size here.
    assert_eq!(switches.len(), 2, "{log}");
    assert_eq!(
        switches[0].0, "BorderlessFullscreen: 1920x1080 at (0, 0)",
        "{log}"
    );
    assert!(switches[1].0.starts_with("Windowed: "), "{log}");
    for (mode, after) in switches {
        assert!(after < 1.0, "{mode} took {after} s");
    }
}
