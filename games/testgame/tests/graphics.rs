//! The graphics settings and the frame cap in the test game as a process: their values on a
//! fresh install, the cap the main menu runs at, and the `--frame-cap` and `--vsync` options,
//! which change neither setting. Runs use SDL's dummy video driver.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

/// A fresh directory, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-graphics-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn settings(&self) -> toml::Table {
        let text = std::fs::read_to_string(self.0.join("settings.toml")).unwrap();
        text.parse().unwrap()
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.0.join("log.txt")).unwrap_or_default()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs the test game in `user_data` until the quit hook at `quit_at`, and returns its log.
fn run(user_data: &Dir, args: &[&str], quit_at: u64) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_testgame"))
        .arg("--user-data")
        .arg(&user_data.0)
        .args(args)
        .args(["--test-hooks", "--test-quit-at-frame", &quit_at.to_string()])
        .env("SDL_VIDEO_DRIVER", "dummy")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    user_data.log()
}

/// The seconds a log line is stamped with, of the first line containing `text`.
fn stamp(log: &str, text: &str) -> f64 {
    let line = log.lines().find(|l| l.contains(text)).unwrap();
    line.split_whitespace().next().unwrap().parse().unwrap()
}

/// Whether the tests run on the shared Windows CI runner.
fn shared_windows() -> bool {
    cfg!(windows) && std::env::var_os("CI").is_some()
}

/// The main menu's mean frame time in seconds over 60 frames: two runs that differ only in
/// their quit frame, each timed from entering the main menu to the quit hook, so startup and
/// the frames before the hook's count cancel out. On the shared Windows CI runner, late
/// wake-ups only ever lengthen a span, so each span is the shortest of three runs.
fn main_menu_frame_time(user_data: &Dir, args: &[&str]) -> f64 {
    let tries = if shared_windows() { 3 } else { 1 };
    let span = |quit_at: u64| {
        (0..tries)
            .map(|_| {
                let log = run(user_data, args, quit_at);
                stamp(&log, &format!("quitting at frame {quit_at}")) - stamp(&log, "-> main_menu")
            })
            .fold(f64::INFINITY, f64::min)
    };
    (span(71) - span(11)) / 60.0
}

/// Checks a mean frame time against a cap of `fps` within `bound` seconds. On the shared
/// Windows CI runner, wake-ups late enough to make frames end after their targets lengthen
/// the mean, so there it may run up to 10 % slow, never faster; the bound itself is checked
/// on a Windows machine (ENG-PLAT-025's deferral).
fn assert_mean(mean: f64, fps: f64, bound: f64) {
    let period = 1.0 / fps;
    let slow = if shared_windows() {
        period * 0.1
    } else {
        bound
    };
    eprintln!("mean frame time {mean} s at {fps}");
    assert!(
        mean >= period - bound && mean <= period + slow,
        "mean frame time {mean} s at {fps}"
    );
}

fn get<'a>(table: &'a toml::Table, path: &str) -> &'a toml::Value {
    let mut parts = path.split('.');
    let first = parts.next().unwrap();
    parts.fold(&table[first], |v, p| &v[p])
}

// req: ENG-REN-038
#[test]
fn a_fresh_install_has_high_selected_with_the_settings_tables_values() {
    let dir = Dir::new("fresh");
    run(&dir, &[], 3);
    let file = dir.settings();
    let expected: [(&str, toml::Value); 10] = [
        ("render.preset", "high".into()),
        ("render.render_scale", 100.into()),
        ("render.anti_aliasing", "taa".into()),
        ("render.shadow_cascades", 4.into()),
        ("render.shadowed_local_lights", 4.into()),
        ("render.ssao", true.into()),
        ("render.bloom", true.into()),
        ("render.texture_quality", "full".into()),
        ("render.draw_distance", 100.into()),
        ("render.vsync", true.into()),
    ];
    for (name, value) in expected {
        assert_eq!(get(&file, name), &value, "{name}");
    }
}

// req: ENG-PLAT-025
#[test]
fn the_main_menu_runs_at_the_cap_in_the_settings() {
    let dir = Dir::new("cap");
    let write = |cap: &str| {
        let text = format!("[platform]\nframe_cap = \"{cap}\"\n[render]\nvsync = false\n");
        std::fs::write(dir.0.join("settings.toml"), text).unwrap();
    };
    write("60");
    let mean = main_menu_frame_time(&dir, &[]);
    assert_mean(mean, 60.0, 0.000_1);
    write("30");
    let mean = main_menu_frame_time(&dir, &[]);
    assert_mean(mean, 30.0, 0.000_2);
}

// req: ENG-PLAT-057
#[test]
fn frame_cap_sets_the_cap_for_one_run_and_leaves_the_setting() {
    let dir = Dir::new("option");
    std::fs::write(
        dir.0.join("settings.toml"),
        "[platform]\nframe_cap = \"60\"\n",
    )
    .unwrap();
    let mean = main_menu_frame_time(&dir, &["--frame-cap", "30"]);
    assert_mean(mean, 30.0, 0.000_2);
    assert_eq!(
        get(&dir.settings(), "platform.frame_cap").as_str(),
        Some("60")
    );
    // 0 runs it unlimited.
    let log = run(&dir, &["--frame-cap", "0"], 3);
    assert!(log.contains("frame cap 0 (0 for unlimited)"), "{log}");
    assert_eq!(
        get(&dir.settings(), "platform.frame_cap").as_str(),
        Some("60")
    );
}

// req: ENG-REN-083
#[test]
fn vsync_sets_vsync_for_one_run_and_leaves_the_setting() {
    let dir = Dir::new("vsync");
    std::fs::write(dir.0.join("settings.toml"), "[render]\nvsync = true\n").unwrap();
    let log = run(&dir, &["--vsync", "off", "--frame-cap", "0"], 3);
    assert!(log.contains("this run: vsync off, frame cap 0"), "{log}");
    assert_eq!(get(&dir.settings(), "render.vsync").as_bool(), Some(true));
    // A bad value ends the start, naming the option.
    let out = Command::new(env!("CARGO_BIN_EXE_testgame"))
        .arg("--user-data")
        .arg(&dir.0)
        .args(["--vsync", "maybe"])
        .env("SDL_VIDEO_DRIVER", "dummy")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("`--vsync`"), "{stderr}");
}

// req: ENG-REN-040
#[test]
fn the_test_games_settings_offer_no_color_grading_option() {
    let game = testgame::game();
    let graphics: Vec<&str> = game
        .settings
        .defs()
        .filter(|d| d.category == "graphics")
        .map(|d| d.name.as_str())
        .collect();
    assert!(graphics.contains(&"render.preset"), "{graphics:?}");
    for def in game.settings.defs() {
        let text = format!("{} {}", def.name, def.label);
        assert!(
            !text.contains("grading") && !text.contains("color"),
            "{text}"
        );
    }
}
