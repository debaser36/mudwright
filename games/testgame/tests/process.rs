//! The test game as a process: startup failures, a second instance, test hooks, and the log
//! at exit. Runs use SDL's dummy video driver unless a test removes every display.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// A fresh directory, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-process-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = make_writable(&self.0);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
fn make_writable(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn make_writable(_: &Path) -> std::io::Result<()> {
    Ok(())
}

fn game(user_data: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_testgame"));
    cmd.arg("--user-data")
        .arg(user_data)
        .args(args)
        .env("SDL_VIDEO_DRIVER", "dummy");
    cmd
}

fn run(cmd: &mut Command) -> Output {
    cmd.output().expect("start the test game")
}

fn log_of(user_data: &Path) -> String {
    std::fs::read_to_string(user_data.join("log.txt")).unwrap_or_default()
}

fn crash_reports(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|d| {
            d.filter_map(Result::ok)
                .filter(|e| e.file_name().to_string_lossy().contains("panic"))
                .count()
        })
        .unwrap_or(0)
}

/// Every file under a directory with its size and modification time.
fn listing(dir: &Path) -> BTreeMap<PathBuf, (u64, SystemTime)> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).unwrap() {
            let entry = entry.unwrap();
            // The file's own metadata: on Windows, a directory listing's copy can be stale.
            let meta = std::fs::metadata(entry.path()).unwrap();
            if meta.is_dir() {
                stack.push(entry.path());
            }
            out.insert(entry.path(), (meta.len(), meta.modified().unwrap()));
        }
    }
    out
}

/// Waits up to 10 s for the log file to contain `text`.
fn wait_for_log(user_data: &Path, text: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if log_of(user_data).contains(text) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

fn kill(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

// req: ENG-CORE-053
#[test]
fn a_clean_quit_leaves_every_line_in_the_log_file_once() {
    let dir = Dir::new("clean");
    let out = run(&mut game(
        &dir.0,
        &["--test-hooks", "--test-quit-at-frame", "30"],
    ));
    assert!(out.status.success());
    let log = log_of(&dir.0);
    let lines: Vec<&str> = log.lines().collect();
    // The line logged just before the quit is there, once, and no line twice.
    assert_eq!(
        lines
            .iter()
            .filter(|l| l.contains("quitting at frame 30"))
            .count(),
        1
    );
    let mut seen = std::collections::HashSet::new();
    for l in &lines {
        assert!(seen.insert(*l), "{l} written twice");
    }
    assert!(
        lines.last().unwrap().contains("exiting with code 0"),
        "{log}"
    );
}

// req: ENG-CORE-053, ENG-PLAT-046, ENG-ARCH-027
#[test]
fn a_failed_window_is_fatal_named_on_stderr_and_logged() {
    let dir = Dir::new("window");
    let out = run(&mut game(&dir.0, &["--test-hooks", "--test-fail-window"]));
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("the window can't be created"), "{stderr}");
    assert!(log_of(&dir.0).contains("the window can't be created"));
    assert_eq!(crash_reports(&dir.0), 0);
}

// req: ENG-PLAT-046
#[cfg(target_os = "linux")]
#[test]
fn no_display_server_is_fatal_named_on_stderr() {
    let dir = Dir::new("display");
    let out = run(game(&dir.0, &[])
        .env_remove("SDL_VIDEO_DRIVER")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY"));
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("no display server is reachable"),
        "{stderr}"
    );
    assert_eq!(crash_reports(&dir.0), 0);
}

// req: ENG-PLAT-051
#[cfg(unix)]
#[test]
fn a_user_data_folder_that_cant_be_created_is_fatal_naming_it() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Dir::new("readonly");
    let read_only = dir.0.join("ro");
    std::fs::create_dir_all(&read_only).unwrap();
    std::fs::set_permissions(&read_only, std::fs::Permissions::from_mode(0o555)).unwrap();
    if std::fs::write(read_only.join("probe"), "").is_ok() {
        return; // running as root
    }
    let target = read_only.join("data");
    let out = run(&mut game(&target, &[]));
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains(&target.display().to_string()), "{stderr}");
    assert_eq!(crash_reports(&dir.0), 0);
    assert_eq!(crash_reports(&read_only), 0);
}

// req: ENG-PLAT-034
#[test]
fn a_second_instance_shows_a_message_and_writes_nothing() {
    let dir = Dir::new("second");
    let first = game(
        &dir.0,
        &[
            "--frame-cap",
            "20",
            "--test-hooks",
            "--test-quit-at-frame",
            "200",
        ],
    )
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .spawn()
    .unwrap();
    assert!(wait_for_log(&dir.0, "main_menu"));
    let before: BTreeMap<_, _> = listing(&dir.0)
        .into_iter()
        .filter(|(p, _)| !p.ends_with("log.txt"))
        .collect();
    let second = run(&mut game(
        &dir.0,
        &["--test-hooks", "--test-quit-at-frame", "5"],
    ));
    let after: BTreeMap<_, _> = listing(&dir.0)
        .into_iter()
        .filter(|(p, _)| !p.ends_with("log.txt"))
        .collect();
    kill(first);
    assert!(!second.status.success());
    assert!(String::from_utf8_lossy(&second.stderr).contains("already running"));
    assert_eq!(before, after);
    // After the first instance is gone, the next start succeeds.
    let third = run(&mut game(
        &dir.0,
        &["--test-hooks", "--test-quit-at-frame", "5"],
    ));
    assert!(third.status.success());
}

// req: ENG-PLAT-065
#[test]
fn a_failed_gamepad_subsystem_is_logged_and_the_game_runs() {
    let dir = Dir::new("pads");
    let out = run(&mut game(
        &dir.0,
        &[
            "--test-hooks",
            "--test-fail-gamepads",
            "--test-quit-at-frame",
            "10",
        ],
    ));
    assert!(out.status.success());
    let log = log_of(&dir.0);
    assert!(
        log.contains("gamepads and joysticks are unavailable"),
        "{log}"
    );
    assert!(log.contains("main_menu -> exit"));
}

// req: ENG-ARCH-040
#[test]
fn hooks_without_the_activating_option_are_ignored_once_each() {
    let dir = Dir::new("hooks");
    let child = game(
        &dir.0,
        &["--test-panic-at-frame", "3", "--test-fail-gamepads"],
    )
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .spawn()
    .unwrap();
    assert!(wait_for_log(&dir.0, "main_menu"));
    // Well past frame 3 without a panic.
    std::thread::sleep(Duration::from_millis(500));
    let log = log_of(&dir.0);
    kill(child);
    for option in ["--test-panic-at-frame", "--test-fail-gamepads"] {
        let n = log
            .lines()
            .filter(|l| l.contains(&format!("ignored the test hook `{option}`")))
            .count();
        assert_eq!(n, 1, "{option}: {log}");
    }
    assert!(!log.contains("gamepads and joysticks are unavailable"));
    assert_eq!(crash_reports(&dir.0), 0);
}

// req: ENG-LOOP-060
#[test]
fn exits_on_exit_hook_runs_before_the_engines_shutdown() {
    let dir = Dir::new("exit-hook");
    let out = run(&mut game(
        &dir.0,
        &["--test-hooks", "--test-quit-at-frame", "5"],
    ));
    assert!(out.status.success());
    let log = log_of(&dir.0);
    let at = |text: &str| {
        log.find(text)
            .unwrap_or_else(|| panic!("no `{text}` in {log}"))
    };
    assert!(at("testgame: exit hook") < at("shutting down the platform"));
    // Startup reports the game settings (ENG-DLG-057).
    assert!(at("dialogue settings: ") < at("testgame: exit hook"));
    assert!(at("shutting down the platform") < at("shutting down the worker pool"));
}

// req: ENG-LOOP-048, ENG-ASSET-050, ENG-ARCH-027
#[test]
fn a_missing_required_package_is_fatal_naming_it() {
    let dir = Dir::new("package");
    let out = run(&mut game(
        &dir.0,
        &[
            "--test-hooks",
            "--test-require-package",
            "mudwright-missing-base.pak",
        ],
    ));
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("mudwright-missing-base.pak"), "{stderr}");
    assert_eq!(crash_reports(&dir.0), 0);
}

// req: ENG-LOOP-048
#[test]
fn a_base_package_with_a_damaged_header_is_fatal_naming_it() {
    let dir = Dir::new("damaged");
    let package = dir.0.join("mudwright-damaged-base.pak");
    std::fs::write(&package, b"not a package at all, just text").unwrap();
    let out = run(&mut game(
        &dir.0,
        &[
            "--test-hooks",
            "--test-require-package",
            package.to_str().unwrap(),
        ],
    ));
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("mudwright-damaged-base.pak"), "{stderr}");
    assert_eq!(crash_reports(&dir.0), 0);
}

// req: ENG-PLAT-017
#[test]
fn editing_the_bindings_file_while_running_reloads_the_bindings_within_2_s() {
    let dir = Dir::new("bindings-reload");
    let content = dir.0.join("content");
    std::fs::create_dir_all(&content).unwrap();
    let original = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/content/bindings.toml"
    ))
    .unwrap();
    std::fs::write(content.join("bindings.toml"), &original).unwrap();
    let child = game(
        &dir.0,
        &[
            "--test-hooks",
            "--test-content-root",
            content.to_str().unwrap(),
        ],
    )
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .spawn()
    .unwrap();
    assert!(wait_for_log(&dir.0, "main_menu"));
    let edited = original.replace("key = \"Space\"", "key = \"J\"");
    assert_ne!(edited, original);
    let written = Instant::now();
    std::fs::write(content.join("bindings.toml"), edited).unwrap();
    let reloaded = wait_for_log(&dir.0, "bindings reloaded");
    let elapsed = written.elapsed();
    let log = log_of(&dir.0);
    kill(child);
    assert!(reloaded, "{log}");
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    assert!(!log.contains("ERROR"), "{log}");
}
