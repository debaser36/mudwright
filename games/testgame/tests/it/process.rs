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

/// The locale variables SDL reads the OS's UI language from on Linux.
const LOCALE_VARIABLES: [&str; 4] = ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"];

/// A run with no OS UI language, so startup messages are in English unless a test sets one.
fn game(user_data: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_testgame"));
    cmd.arg("--user-data")
        .arg(user_data)
        .args(args)
        .env("SDL_VIDEO_DRIVER", "dummy");
    for key in LOCALE_VARIABLES {
        cmd.env_remove(key);
    }
    cmd
}

fn run(cmd: &mut Command) -> Output {
    cmd.output().expect("start the test game")
}

fn log_of(user_data: &Path) -> String {
    std::fs::read_to_string(user_data.join("log.txt")).unwrap_or_default()
}

/// The panic reports in `dir` and in its report folder.
fn crash_reports(dir: &Path) -> usize {
    [dir.to_path_buf(), dir.join(mudwright::CRASH_REPORTS)]
        .iter()
        .map(|dir| reports_of(dir, "panic").len())
        .sum()
}

/// The reports of a kind in a report folder, sorted by name.
fn reports_of(dir: &Path, kind: &str) -> Vec<PathBuf> {
    let mut reports: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|d| {
            d.filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| {
                    p.extension().is_some_and(|e| e == "txt")
                        && p.file_name().unwrap().to_string_lossy().contains(kind)
                })
                .collect()
        })
        .unwrap_or_default();
    reports.sort();
    reports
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

const RUNNING_DE: &str = "Das Spiel läuft bereits mit dem Benutzerdatenordner";
const RUNNING_EN: &str = "the game is already running with the user data folder";

/// The already-running message of a second instance, from its standard error.
fn second_instance(dir: &Path, lang: Option<&str>) -> String {
    let mut cmd = game(dir, &["--test-hooks", "--test-quit-at-frame", "5"]);
    if let Some(lang) = lang {
        cmd.env("LANG", lang);
    }
    let out = run(&mut cmd);
    assert!(!out.status.success());
    String::from_utf8_lossy(&out.stderr).into_owned()
}

// req: ENG-PLAT-053
#[test]
fn the_already_running_message_shows_in_the_saved_language_else_the_os_one_else_the_default() {
    let dir = Dir::new("language");
    let settings = dir.0.join("settings.toml");
    std::fs::write(&settings, "[localization]\nlanguage = \"de\"\n").unwrap();
    let first = game(
        &dir.0,
        &[
            "--frame-cap",
            "20",
            "--test-hooks",
            "--test-quit-at-frame",
            "400",
        ],
    )
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .spawn()
    .unwrap();
    assert!(wait_for_log(&dir.0, "main_menu"));
    // The saved language, over an OS set to English.
    let saved = second_instance(&dir.0, Some("en_US.UTF-8"));
    // An unreadable settings file: the OS's UI language, then with none, the default.
    std::fs::remove_file(&settings).unwrap();
    std::fs::create_dir(&settings).unwrap();
    // Only Linux's OS language can be set per process; Windows CI runners use English.
    let os = cfg!(unix).then(|| second_instance(&dir.0, Some("de_DE.UTF-8")));
    let neither = second_instance(&dir.0, None);
    kill(first);
    assert!(saved.contains(RUNNING_DE), "{saved}");
    if let Some(os) = os {
        assert!(os.contains(RUNNING_DE), "{os}");
    }
    assert!(neither.contains(RUNNING_EN), "{neither}");
    assert!(!neither.contains(RUNNING_DE), "{neither}");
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

/// Copies a directory's files and folders to `to`.
pub(crate) fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let target = to.join(path.file_name().unwrap());
        if path.is_dir() {
            copy_dir(&path, &target);
        } else {
            std::fs::copy(&path, &target).unwrap();
        }
    }
}

/// The test game's German `engine` translations with the main menu's "New game" as `shown`.
pub(crate) fn german_new_game(content: &Path, shown: &str) {
    let path = content.join("lang/de/engine.po");
    // A checkout may have Windows line ends.
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace("\r\n", "\n");
    let start = text.find("msgctxt \"text.menu_new_game\"").unwrap();
    // The entry ends at the blank line before the next one.
    let end = start + text[start..].find("\n\n").unwrap() + 1;
    let translated =
        format!("msgctxt \"text.menu_new_game\"\nmsgid \"New game\"\nmsgstr \"{shown}\"\n");
    let text = format!("{}{translated}{}", &text[..start], &text[end..]);
    std::fs::write(&path, text).unwrap();
}

// req: ENG-LOC-021
#[test]
fn a_saved_german_translation_shows_on_the_main_menu_within_1_s() {
    // The `--test-log-texts` log line stands in for the drawn text until the test hook script (M22).
    let dir = Dir::new("po-reload");
    let content = dir.0.join("content");
    copy_dir(
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/content")),
        &content,
    );
    german_new_game(&content, "Neues Spiel");
    std::fs::write(
        dir.0.join("settings.toml"),
        "[localization]\nlanguage = \"de\"\n",
    )
    .unwrap();
    let child = game(
        &dir.0,
        &[
            "--test-hooks",
            "--test-content-root",
            content.to_str().unwrap(),
            "--test-log-texts",
            "main_menu",
        ],
    )
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .spawn()
    .unwrap();
    // The main menu draws its text through the active content's localizer, in German.
    let german = wait_for_log(&dir.0, "Neues Spiel");
    let log = log_of(&dir.0);
    if !german {
        kill(child);
        panic!("{log}");
    }

    // The translator saves one changed German translation.
    let saved = Instant::now();
    german_new_game(&content, "Neues Abenteuer");
    let shown = wait_for_log(&dir.0, "Neues Abenteuer");
    let elapsed = saved.elapsed();
    let log = log_of(&dir.0);
    kill(child);
    assert!(shown, "{log}");
    assert!(elapsed <= Duration::from_secs(1), "{elapsed:?}");
    assert!(!log.contains("ERROR"), "{log}");
}

/// The text of the one panic report in the report folder of `dir`.
fn crash_report(dir: &Path) -> String {
    let reports = reports_of(&dir.join(mudwright::CRASH_REPORTS), "panic");
    assert_eq!(reports.len(), 1, "{reports:?}");
    std::fs::read_to_string(&reports[0]).unwrap()
}

/// Standard error up to the crash report, which repeats the ring buffer's lines.
fn log_lines(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    text.split("Panic: ").next().unwrap_or_default().to_owned()
}

// req: ENG-CORE-046
#[test]
fn an_unwritable_log_file_leaves_standard_error_and_the_crash_report() {
    const WARNING: &str = "can't write the log file";
    const MAIN_MENU: &str = "application state: boot -> main_menu";
    // At start: the file is never written.
    let dir = Dir::new("log-at-start");
    let out = run(&mut game(
        &dir.0,
        &[
            "--test-hooks",
            "--test-unwritable-log",
            "--test-panic-at-frame",
            "20",
        ],
    ));
    assert!(!out.status.success());
    let stderr = log_lines(&out.stderr);
    assert_eq!(stderr.matches(WARNING).count(), 1, "{stderr}");
    assert!(stderr.contains(MAIN_MENU), "{stderr}");
    let report = crash_report(&dir.0);
    assert!(
        report.contains(WARNING) && report.contains(MAIN_MENU),
        "{report}"
    );
    assert!(log_of(&dir.0).is_empty());

    // After start: lines logged before reach the file, and later ones only standard error
    // and the crash report.
    let dir = Dir::new("log-after-start");
    let out = run(&mut game(
        &dir.0,
        &[
            "--test-hooks",
            "--test-unwritable-log-at-frame",
            "10",
            "--test-panic-at-frame",
            "20",
        ],
    ));
    assert!(!out.status.success());
    let stderr = log_lines(&out.stderr);
    const LATER: &str = "the log file is unwritable from frame 10";
    assert_eq!(stderr.matches(WARNING).count(), 1, "{stderr}");
    assert!(
        stderr.contains(MAIN_MENU) && stderr.contains(LATER),
        "{stderr}"
    );
    let report = crash_report(&dir.0);
    assert!(report.contains(LATER), "{report}");
    let log = log_of(&dir.0);
    assert!(log.contains(MAIN_MENU) && !log.contains(LATER), "{log}");
}

/// Runs the test game on a display server of `tools/devices.sh`, with `env` changed, presses
/// Down at frame 30 and Return at frame 40, and quits at frame 60. Returns the log.
fn on_display(name: &str, env: &[(&str, Option<&str>)]) -> String {
    let dir = Dir::new(name);
    let mut cmd = game(
        &dir.0,
        &[
            "--test-hooks",
            "--test-key-at-frame",
            "30",
            "Down",
            "--test-key-at-frame",
            "40",
            "Return",
            "--test-quit-at-frame",
            "60",
        ],
    );
    cmd.env_remove("SDL_VIDEO_DRIVER");
    for (key, value) in env {
        match value {
            Some(v) => cmd.env(key, v),
            None => cmd.env_remove(key),
        };
    }
    let out = run(&mut cmd);
    let log = log_of(&dir.0);
    assert!(out.status.success(), "{log}");
    assert!(
        log.contains("application state: boot -> main_menu"),
        "{log}"
    );
    // Focus starts on Continue, disabled without a save; Down moves it to New game, which
    // Return activates.
    assert!(
        log.contains("no world session runs to start a new game"),
        "{log}"
    );
    log
}

// req: ENG-PLAT-001
#[test]
#[ignore = "device: Wayland display"]
fn the_test_game_runs_on_wayland_without_display() {
    let log = on_display("wayland", &[("DISPLAY", None)]);
    assert!(log.contains("display server: wayland"), "{log}");
}

// req: ENG-PLAT-001
#[test]
#[ignore = "device: X11 display"]
fn the_test_game_runs_on_x11() {
    let log = on_display("x11", &[("WAYLAND_DISPLAY", None)]);
    assert!(log.contains("display server: x11"), "{log}");
}

// req: ENG-PLAT-059
#[test]
#[ignore = "device: X11 display"]
fn the_test_game_falls_back_to_x11_when_wayland_fails() {
    let log = on_display(
        "fallback",
        &[("WAYLAND_DISPLAY", Some("mudwright-no-such-socket"))],
    );
    assert!(log.contains("display server: x11"), "{log}");
    assert!(
        log.contains("Wayland connection to `mudwright-no-such-socket` failed"),
        "{log}"
    );
}

/// The hang reports of a run.
fn hangs(dir: &Path) -> Vec<PathBuf> {
    reports_of(&dir.join(mudwright::CRASH_REPORTS), "hang")
}

/// Waits until the crash helper of a run has exited: it deletes the shared memory then.
fn helper_exited(dir: &Path) -> bool {
    let reports = dir.join(mudwright::CRASH_REPORTS);
    let deadline = Instant::now() + Duration::from_secs(10);
    let shared = || {
        std::fs::read_dir(&reports)
            .map(|d| {
                d.filter_map(Result::ok)
                    .any(|e| e.path().extension().is_some_and(|x| x == "shared"))
            })
            .unwrap_or(false)
    };
    while shared() {
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

// req: ENG-DIAG-002
#[test]
fn a_main_thread_blocked_35_s_gives_one_hang_report_within_12_s_and_the_game_runs_on() {
    const BLOCKED: &str = "blocks the main thread for 35 s";
    let dir = Dir::new("hang");
    let child = game(
        &dir.0,
        &[
            "--test-hooks",
            "--test-block-at-frame",
            "30",
            "35",
            "--test-key-at-frame",
            "40",
            "Down",
            "--test-key-at-frame",
            "50",
            "Return",
            "--test-quit-at-frame",
            "80",
        ],
    )
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .spawn()
    .unwrap();
    assert!(wait_for_log(&dir.0, BLOCKED), "{}", log_of(&dir.0));
    let blocked = Instant::now();
    let mut first = None;
    while blocked.elapsed() < Duration::from_secs(20) {
        if first.is_none() && !hangs(&dir.0).is_empty() {
            first = Some(blocked.elapsed());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let out = child.wait_with_output().unwrap();
    let log = log_of(&dir.0);
    assert!(out.status.success(), "{log}");
    let first = first.expect("no hang report");
    assert!(first <= Duration::from_secs(12), "{first:?}");
    // The game took input after the block: Return on New game.
    let after = log
        .split("the main thread runs again")
        .nth(1)
        .unwrap_or_default();
    assert!(
        after.contains("no world session runs to start a new game"),
        "{log}"
    );
    assert!(helper_exited(&dir.0));
    let hangs = hangs(&dir.0);
    assert_eq!(hangs.len(), 1, "{hangs:?}");
    let text = std::fs::read_to_string(&hangs[0]).unwrap();
    assert!(text.starts_with("Hang: "), "{text}");
    assert!(text.contains(BLOCKED), "{text}");
    let dump = std::fs::read(hangs[0].with_extension("dmp")).unwrap();
    assert!(dump.starts_with(b"MDMP"), "{text}");
    assert_eq!(crash_reports(&dir.0), 0);
}

// req: ENG-DIAG-002
#[test]
fn a_message_box_held_15_s_in_exit_gives_no_hang_report() {
    let dir = Dir::new("hang-message-box");
    let out = run(&mut game(
        &dir.0,
        &[
            "--test-hooks",
            "--test-fatal-at-frame",
            "30",
            "--test-hold-message-box",
            "15",
        ],
    ));
    let log = log_of(&dir.0);
    assert!(!out.status.success(), "{log}");
    assert!(log.contains("the message box stays open for 15 s"), "{log}");
    assert!(helper_exited(&dir.0));
    assert!(hangs(&dir.0).is_empty(), "{log}");
}

// req: ENG-DIAG-002
#[test]
fn a_simulated_60_s_suspend_gives_no_hang_report() {
    let dir = Dir::new("hang-suspend");
    let out = run(&mut game(
        &dir.0,
        &[
            "--test-hooks",
            "--test-suspend-at-frame",
            "30",
            "--test-quit-at-frame",
            "60",
        ],
    ));
    let log = log_of(&dir.0);
    assert!(out.status.success(), "{log}");
    assert!(log.contains("a 60 s suspend at frame 30"), "{log}");
    assert!(helper_exited(&dir.0));
    assert!(hangs(&dir.0).is_empty(), "{log}");
}

// req: ENG-DIAG-020
#[test]
fn without_the_crash_helper_the_game_reaches_the_main_menu_and_a_panic_writes_its_report() {
    let dir = Dir::new("no-helper");
    let out = run(&mut game(
        &dir.0,
        &[
            "--test-hooks",
            "--test-fail-crash-helper",
            "--test-panic-at-frame",
            "30",
        ],
    ));
    assert!(!out.status.success());
    let log = log_of(&dir.0);
    assert!(
        log.contains("application state: boot -> main_menu"),
        "{log}"
    );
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
    let report = crash_report(&dir.0);
    assert!(
        report.contains("a debug command panics on purpose"),
        "{report}"
    );
}

// req: ENG-DIAG-020
#[test]
fn with_the_crash_helper_stalled_a_panic_ends_the_game_within_6_s_with_its_report() {
    use std::io::BufRead as _;
    let dir = Dir::new("stalled-helper");
    let mut child = game(
        &dir.0,
        &[
            "--test-hooks",
            "--test-stall-crash-helper-at-frame",
            "10",
            "--test-panic-at-frame",
            "40",
        ],
    )
    .stdout(Stdio::null())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
    // The panic hook prints where it wrote the report just before it asks for the minidump.
    let stderr = std::io::BufReader::new(child.stderr.take().unwrap());
    let mut reported = None;
    for line in stderr.lines() {
        let line = line.unwrap();
        if line.starts_with("crash report written to") {
            reported = Some(Instant::now());
        }
    }
    let status = child.wait().unwrap();
    let ended = Instant::now();
    assert!(!status.success());
    let reported = reported.expect("no crash report on standard error");
    let took = ended - reported;
    assert!(took <= Duration::from_secs(6), "{took:?}");
    let log = log_of(&dir.0);
    // The frames after the stall ran as before it: the game reached the panic's frame.
    assert!(
        log.contains("the crash helper stops answering at frame 10"),
        "{log}"
    );
    let report = crash_report(&dir.0);
    assert!(
        report.contains("a debug command panics on purpose"),
        "{report}"
    );
}

/// The faulting thread's stack memory in a minidump, read from its exception and thread list
/// streams; also checks the file is a minidump.
fn faulting_stack(dump: &[u8]) -> Vec<u8> {
    let u32_at = |at: usize| u32::from_le_bytes(dump[at..at + 4].try_into().unwrap());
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
    let (size, rva) = (u32_at(entry + 32) as usize, u32_at(entry + 36) as usize);
    dump[rva..rva + size].to_vec()
}

/// Whether the faulting thread's stack in a minidump holds a return address into the
/// function at `command`, so a debugger's backtrace with the build's symbols reaches it.
fn reaches(dump: &[u8], command: u64) -> bool {
    faulting_stack(dump)
        .as_chunks::<8>()
        .0
        .iter()
        .map(|w| u64::from_le_bytes(*w))
        .any(|word| (command..command + 1024).contains(&word))
}

/// Runs a crash debug command at frame 30 in the main menu and returns the crash report's
/// text and its minidump.
fn crash_run(kind: &str) -> (String, Vec<u8>) {
    let dir = Dir::new(&format!("crash-{kind}"));
    write_mods(&dir.0);
    let out = run(&mut game(
        &dir.0,
        &[
            "--test-hooks",
            "--test-log-lines",
            "300",
            "--test-crash-at-frame",
            "30",
            kind,
            "--mods",
            "zeta,alpha",
        ],
    ));
    assert!(!out.status.success());
    assert!(helper_exited(&dir.0));
    let reports_dir = dir.0.join(mudwright::CRASH_REPORTS);
    let reports = reports_of(&reports_dir, "crash");
    assert_eq!(reports.len(), 1, "{reports:?}: {}", log_of(&dir.0));
    assert!(reports_of(&reports_dir, "lost").is_empty());
    assert_eq!(crash_reports(&dir.0), 0);
    let text = std::fs::read_to_string(&reports[0]).unwrap();
    let dump = std::fs::read(reports[0].with_extension("dmp")).unwrap();
    for expected in [
        &format!("Active mods:\n1. {}\n2. {}\n", MODS[0], MODS[1]),
        "Application state:\nmain_menu",
        "Last 200 log lines:\n",
        "test hook: line 300 of 300",
        "application state: boot -> main_menu",
    ] {
        assert!(text.contains(expected), "{expected}: {text}");
    }
    let lines = text.split("Last 200 log lines:\n").nth(1).unwrap();
    assert_eq!(lines.lines().count(), 200, "{lines}");
    // The command's line is the last before the crash, so it is in the report.
    let address = text
        .lines()
        .find_map(|l| l.split(" crashes at 0x").nth(1))
        .and_then(|a| u64::from_str_radix(a.trim(), 16).ok())
        .unwrap_or_else(|| panic!("no debug command line: {text}"));
    assert!(reaches(&dump, address), "{text}");
    (text, dump)
}

#[cfg(unix)]
const C_NULL: &str = "Crash: signal 11 (SIGSEGV)";
#[cfg(windows)]
const C_NULL: &str = "Crash: exception 0xC0000005 (EXCEPTION_ACCESS_VIOLATION)";
#[cfg(unix)]
const OVERFLOW: &str = "Crash: signal 11 (SIGSEGV)";
#[cfg(windows)]
const OVERFLOW: &str = "Crash: exception 0xC00000FD (EXCEPTION_STACK_OVERFLOW)";
#[cfg(unix)]
const NO_MEMORY: &str = "Crash: signal 6 (SIGABRT)";
#[cfg(windows)]
const NO_MEMORY: &str = "Crash: exception 0xC0000017 (STATUS_NO_MEMORY)";

// req: ENG-DIAG-001
#[test]
fn a_null_pointer_in_a_c_library_call_leaves_a_report_and_a_minidump_reaching_the_command() {
    let (text, _) = crash_run("c-null");
    assert!(text.contains(C_NULL), "{text}");
}

// req: ENG-DIAG-001
#[test]
fn a_main_thread_stack_overflow_leaves_a_report_and_a_minidump_reaching_the_command() {
    let (text, _) = crash_run("stack-overflow");
    assert!(text.contains(OVERFLOW), "{text}");
}

// req: ENG-DIAG-001
#[test]
fn an_abort_on_a_failed_allocation_leaves_a_report_and_a_minidump_reaching_the_command() {
    let (text, _) = crash_run("allocation");
    assert!(text.contains(NO_MEMORY), "{text}");
}

// req: ENG-DIAG-001
#[test]
fn a_killed_game_leaves_a_lost_report_with_the_last_log_lines() {
    let dir = Dir::new("lost");
    let mut child = game(&dir.0, &[])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // The log file is written in batches; the state change is in the shared memory by then.
    assert!(
        wait_for_log(&dir.0, "application state: boot -> main_menu"),
        "{}",
        log_of(&dir.0)
    );
    // SIGKILL on Linux, TerminateProcess on Windows.
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(helper_exited(&dir.0));
    let reports_dir = dir.0.join(mudwright::CRASH_REPORTS);
    let lost = reports_of(&reports_dir, "lost");
    assert_eq!(lost.len(), 1, "{lost:?}");
    let text = std::fs::read_to_string(&lost[0]).unwrap();
    for expected in [
        "Application state:\nmain_menu",
        "application state: boot -> main_menu",
    ] {
        assert!(text.contains(expected), "{expected}: {text}");
    }
    assert!(!lost[0].with_extension("dmp").exists());
}

/// Save files with known bytes in a run's save folder, as a playthrough's saves.
fn write_saves(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let folder = dir.join("saves").join("0123456789abcdef0123456789abcdef");
    std::fs::create_dir_all(&folder).unwrap();
    let mut saves = BTreeMap::new();
    for (i, name) in ["quick", "auto-1", "manual-1"].into_iter().enumerate() {
        let bytes: Vec<u8> = (0..4096u32).map(|b| (b * 7 + i as u32) as u8).collect();
        std::fs::write(folder.join(name), &bytes).unwrap();
        saves.insert(folder.join(name), bytes);
    }
    saves
}

/// Asserts every save file still holds the bytes it had before the run.
fn assert_saves_unchanged(saves: &BTreeMap<PathBuf, Vec<u8>>) {
    for (path, bytes) in saves {
        let now = std::fs::read(path).unwrap();
        assert!(&now == bytes, "{} changed", path.display());
    }
}

/// Two mods, given in a load order that isn't alphabetical.
const MODS: [&str; 2] = ["zeta", "alpha"];

/// Installs [`MODS`] in a run's user data directory.
fn write_mods(dir: &Path) {
    for id in MODS {
        let root = dir.join("mods").join(id);
        std::fs::create_dir_all(&root).unwrap();
        let manifest = format!("id = \"{id}\"\nname = \"Mod {id}\"\nversion = \"1\"\n");
        std::fs::write(root.join("mod.toml"), manifest).unwrap();
    }
}

/// A run with the two mods and 300 lines logged at Boot, ended by a debug panic on `thread`
/// at frame 30; returns its output.
fn panic_run(dir: &Path, thread: &str) -> Output {
    write_mods(dir);
    let mut cmd = game(
        dir,
        &[
            "--test-hooks",
            "--test-log-lines",
            "300",
            "--test-panic-at-frame-on",
            "30",
            thread,
            "--mods",
            "zeta,alpha",
        ],
    );
    run(&mut cmd)
}

/// Asserts a panic report has the panic's message, a backtrace through the debug command, the
/// last 200 log lines, the build version, and the active mods in load order.
fn assert_complete(report: &str, message: &str) {
    let expected = [
        format!("Panic: {message}"),
        "\nBacktrace:\n".to_owned(),
        "debug_panic".to_owned(),
        format!("Build version:\n{} (", env!("CARGO_PKG_VERSION")),
        format!("Active mods:\n1. {}\n2. {}\n", MODS[0], MODS[1]),
        "Last 200 log lines:\n".to_owned(),
        "test hook: line 300 of 300".to_owned(),
    ];
    for text in &expected {
        assert!(report.contains(text.as_str()), "no `{text}` in {report}");
    }
    let lines = report.split("Last 200 log lines:\n").nth(1).unwrap();
    assert_eq!(lines.lines().count(), 200, "{lines}");
    // The first 100 of the 300 lines, and more, were pushed out by the later ones.
    assert!(!lines.contains("line 100 of 300\n"), "{lines}");
}

// req: ENG-ARCH-004
#[test]
fn a_panic_on_the_main_a_worker_and_the_audio_thread_each_writes_a_complete_report() {
    for (thread, message) in [
        ("main", "on the main thread at frame 30"),
        ("worker", "on a worker thread at frame 30"),
        ("audio", "in the audio callback"),
    ] {
        let dir = Dir::new(&format!("panic-{thread}"));
        let saves = write_saves(&dir.0);
        let out = panic_run(&dir.0, thread);
        assert!(!out.status.success(), "{thread}");
        let report = crash_report(&dir.0);
        assert_complete(
            &report,
            &format!("test hook: a debug command panics on purpose {message}"),
        );
        assert!(helper_exited(&dir.0), "{thread}");
        assert_saves_unchanged(&saves);
    }
}

// req: ENG-ARCH-004
#[test]
fn two_threads_panicking_at_once_write_one_complete_report() {
    for run_index in 0..3 {
        let dir = Dir::new(&format!("panic-two-{run_index}"));
        let saves = write_saves(&dir.0);
        let out = panic_run(&dir.0, "two");
        assert!(!out.status.success());
        let report = crash_report(&dir.0);
        let message = report.lines().next().unwrap();
        assert!(message.contains("of two at frame 30"), "{report}");
        assert_complete(&report, message.trim_start_matches("Panic: "));
        assert!(helper_exited(&dir.0));
        assert_eq!(crash_reports(&dir.0), 1);
        assert_saves_unchanged(&saves);
    }
}

// req: ENG-ARCH-004
#[cfg(unix)]
#[test]
fn with_the_user_data_directory_read_only_the_report_goes_to_the_temporary_directory() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Dir::new("panic-read-only");
    let temp = Dir::new("panic-read-only-temp");
    // A first run creates the folders and files a run writes to.
    let out = run(&mut game(
        &dir.0,
        &["--test-hooks", "--test-quit-at-frame", "10"],
    ));
    assert!(out.status.success(), "{}", log_of(&dir.0));
    let saves = write_saves(&dir.0);
    let read_only = |mode| {
        for d in [
            dir.0.clone(),
            dir.0.join(mudwright::CRASH_REPORTS),
            dir.0.join("saves"),
        ] {
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    read_only(0o555);
    let out = run(game(
        &dir.0,
        &["--test-hooks", "--test-panic-at-frame-on", "30", "worker"],
    )
    .env("TMPDIR", &temp.0));
    read_only(0o755);
    assert!(!out.status.success());
    assert!(
        reports_of(&dir.0.join(mudwright::CRASH_REPORTS), "panic").is_empty(),
        "a report in the read-only folder"
    );
    let reports = reports_of(&temp.0, "panic");
    assert_eq!(reports.len(), 1, "{reports:?}");
    let report = std::fs::read_to_string(&reports[0]).unwrap();
    assert!(
        report.contains("panics on purpose on a worker thread at frame 30"),
        "{report}"
    );
    assert_saves_unchanged(&saves);
}
