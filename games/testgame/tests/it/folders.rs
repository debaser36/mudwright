//! Where the test game writes: the OS folders by default, portable folders next to the
//! executable, a `--user-data` folder, never the install directory, and a cache directory
//! that may be deleted between runs (ENG-PLAT, File system paths).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use mudwright_screens::SETTINGS_FILE;

use crate::process::{copy_dir, german_new_game};

/// The test game's registered directory name.
const GAME: &str = "mudwright-testgame";

/// A fresh directory, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-folders-{name}-{}-{}",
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
        set_read_only(&self.0, false);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
fn set_read_only(dir: &Path, read_only: bool) {
    use std::os::unix::fs::PermissionsExt;
    let mode = if read_only { 0o555 } else { 0o755 };
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode));
}

#[cfg(windows)]
fn set_read_only(dir: &Path, read_only: bool) {
    if let Ok(meta) = std::fs::metadata(dir) {
        let mut p = meta.permissions();
        p.set_readonly(read_only);
        let _ = std::fs::set_permissions(dir, p);
    }
}

/// The names in a directory, empty if it is absent.
fn names(dir: &Path) -> BTreeSet<String> {
    std::fs::read_dir(dir)
        .map(|d| {
            d.filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// A copy of the test game installed in `install`: the executable and, on Windows, the
/// libraries beside it.
fn install(install: &Path) -> PathBuf {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_testgame"));
    let from = exe.parent().unwrap();
    for name in names(from) {
        if name.ends_with(".dll") {
            std::fs::copy(from.join(&name), install.join(&name)).unwrap();
        }
    }
    let to = install.join(exe.file_name().unwrap());
    std::fs::copy(&exe, &to).unwrap();
    to
}

/// A run of `exe` with `home` as the OS's home folders, so the OS defaults lie under it.
fn command(exe: &Path, home: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .env("SDL_VIDEO_DRIVER", "dummy")
        .env("HOME", home)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CACHE_HOME")
        .env("LOCALAPPDATA", home.join("local"))
        .env("APPDATA", home.join("roaming"));
    cmd
}

/// Runs `exe` for 5 frames, which writes the settings at exit, and returns its log.
fn run(exe: &Path, home: &Path, user_data: &Path, args: &[&str]) -> String {
    let mut all = vec!["--test-hooks", "--test-quit-at-frame", "5"];
    all.extend(args);
    let out = command(exe, home, &all).output().unwrap();
    let log = std::fs::read_to_string(user_data.join("log.txt")).unwrap_or_default();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{}\n{stderr}\n{log}", out.status);
    assert!(!log.contains("ERROR"), "{log}");
    assert!(log.contains("main_menu"), "the main menu is reached\n{log}");
    log
}

/// The OS default user data and cache directories under `home`.
fn os_dirs(home: &Path) -> (PathBuf, PathBuf) {
    if cfg!(windows) {
        let local = home.join("local").join(GAME);
        (local.join("data"), local.join("cache"))
    } else {
        (
            home.join(".local").join("share").join(GAME),
            home.join(".cache").join(GAME),
        )
    }
}

/// The OS default folders under `home` are absent, and so are the folders that hold them.
fn assert_untouched(home: &Path) {
    let (data, cache) = os_dirs(home);
    assert!(!data.exists() && !cache.exists());
    for dir in [".local", ".cache", "local", "roaming"] {
        assert!(!home.join(dir).exists(), "{dir}: {:?}", names(home));
    }
}

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_testgame"))
}

// req: ENG-PLAT-026
#[test]
fn a_fresh_install_writes_settings_and_log_to_the_os_user_data_folder_and_nothing_to_appdata() {
    let home = Dir::new("os");
    let (data, cache) = os_dirs(&home.0);
    run(&exe(), &home.0, &data, &[]);
    assert!(data.join(SETTINGS_FILE).is_file(), "{:?}", names(&data));
    assert!(data.join("log.txt").is_file(), "{:?}", names(&data));
    assert!(cache.is_dir());
    // On Windows nothing under %APPDATA%; on Linux the data and cache homes hold only the
    // game's folders. Others, such as the audio server client's `.config/pulse`, aren't
    // the engine's.
    assert!(names(&home.0.join("roaming")).is_empty());
    if cfg!(unix) {
        let game: BTreeSet<String> = [GAME.to_owned()].into();
        assert_eq!(names(&home.0.join(".local").join("share")), game);
        assert_eq!(names(&home.0.join(".cache")), game);
    }
}

// req: ENG-PLAT-027
#[test]
fn a_deleted_cache_directory_leaves_the_settings_and_the_next_run_reaches_the_main_menu() {
    let home = Dir::new("cache");
    let (data, cache) = os_dirs(&home.0);
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join(SETTINGS_FILE), "[testgame]\nhints = false\n").unwrap();
    run(&exe(), &home.0, &data, &[]);
    let settings = std::fs::read_to_string(data.join(SETTINGS_FILE)).unwrap();
    std::fs::remove_dir_all(&cache).unwrap();
    // The second run starts without its cache, recreates it, and keeps the settings.
    run(&exe(), &home.0, &data, &[]);
    assert!(cache.is_dir());
    assert_eq!(
        std::fs::read_to_string(data.join(SETTINGS_FILE)).unwrap(),
        settings
    );
    assert!(settings.contains("hints = false"), "{settings}");
}

// req: ENG-PLAT-028
#[test]
fn in_portable_mode_the_os_folders_stay_absent_and_the_folders_lie_next_to_the_executable() {
    let home = Dir::new("portable-home");
    let dir = Dir::new("portable");
    let exe = install(&dir.0);
    std::fs::write(dir.0.join("portable"), "").unwrap();
    let data = dir.0.join("data");
    run(&exe, &home.0, &data, &[]);
    assert!(data.join(SETTINGS_FILE).is_file(), "{:?}", names(&data));
    assert!(dir.0.join("cache").is_dir());
    assert_untouched(&home.0);
}

// req: ENG-PLAT-003
#[test]
fn a_copy_with_its_content_beside_it_reaches_the_main_menu_with_that_content() {
    let home = Dir::new("download-home");
    let dir = Dir::new("download");
    let exe = install(&dir.0);
    let content = dir.0.join(testgame::INSTALLED_CONTENT);
    copy_dir(
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/content")),
        &content,
    );
    // A text that only the copy has tells it from the checkout's content.
    german_new_game(&content, "Neues Spiel nebenan");
    let (data, _) = os_dirs(&home.0);
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join(SETTINGS_FILE),
        "[localization]\nlanguage = \"de\"\n",
    )
    .unwrap();
    let log = run(&exe, &home.0, &data, &["--test-log-texts", "main_menu"]);
    assert!(log.contains("Neues Spiel nebenan"), "{log}");
}

// req: ENG-PLAT-029
#[test]
fn with_a_read_only_install_directory_the_test_game_starts_and_writes_its_settings() {
    let home = Dir::new("readonly-home");
    let dir = Dir::new("readonly");
    let exe = install(&dir.0);
    let before = names(&dir.0);
    set_read_only(&dir.0, true);
    let (data, _) = os_dirs(&home.0);
    run(&exe, &home.0, &data, &[]);
    set_read_only(&dir.0, false);
    assert!(data.join(SETTINGS_FILE).is_file());
    assert_eq!(
        names(&dir.0),
        before,
        "nothing written to the install directory"
    );
}

// req: ENG-PLAT-056
#[test]
fn user_data_puts_settings_and_log_in_the_folder_and_the_cache_in_its_cache_subfolder() {
    // With the test-hook option, also in portable mode, which the option overrides.
    let home = Dir::new("option-home");
    let dir = Dir::new("option-install");
    let portable = install(&dir.0);
    std::fs::write(dir.0.join("portable"), "").unwrap();
    for exe in [exe(), portable] {
        let folder = Dir::new("option");
        run(
            &exe,
            &home.0,
            &folder.0,
            &["--user-data", folder.0.to_str().unwrap()],
        );
        assert!(folder.0.join(SETTINGS_FILE).is_file());
        assert!(folder.0.join("log.txt").is_file());
        assert!(folder.0.join("cache").is_dir());
    }
    assert!(!dir.0.join("data").exists() && !dir.0.join("cache").exists());
    assert_untouched(&home.0);

    // Without it: the log reaches the folder and the cache its subfolder while running.
    let folder = Dir::new("option-plain");
    let mut child = command(
        &exe(),
        &home.0,
        &["--user-data", folder.0.to_str().unwrap()],
    )
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .spawn()
    .unwrap();
    let log = || std::fs::read_to_string(folder.0.join("log.txt")).unwrap_or_default();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !log().contains("main_menu") && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(log().contains("main_menu"), "{}", log());
    assert!(folder.0.join("cache").is_dir());
    assert_untouched(&home.0);
}
