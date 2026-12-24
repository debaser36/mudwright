//! The test game's Boot with mods, as a release build runs it: the mod cook with its progress
//! on the boot screen, the skip, quitting during it, and the next start reusing what is
//! unchanged (ENG-MOD, Cooking mods; ENG-LOOP, Boot). Each test starts the game as a process
//! with SDL's dummy video driver, the test game's cooked data content as a shipped package,
//! and in a development build the hook that boots it as a release build. What a mod changes in
//! the game shows through the menu keys it binds.

mod active;
mod content;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime};

use mudwright_assets::{ZipEntry, write_zip};
use mudwright_terrain::testkit::rgba8;

/// How long a test waits for the game to log something.
const PATIENCE: Duration = Duration::from_secs(60);

/// Boot's transition to the main menu in the log.
const MAIN_MENU: &str = "application state: boot -> main_menu";
/// The log line of a data content cook, up to its number of mods.
const DATA_COOKED: &str = "mods' data content cooked: ";
/// The log line of the mod list screen's texts, up to them.
const MODS_SHOWN: &str = "test hook: mods shows: ";
/// The texts of an active mod's buttons in the mod list, after its state.
const EDITS: &str = " | On | Move up | Move down";

/// A user data folder with mods, and the game's package, removed on drop.
struct Fixture {
    dir: PathBuf,
    exe: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.cache_read_only(false);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A started game, killed on drop.
struct Run {
    child: Child,
    log: PathBuf,
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Run {
    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// Waits until the log holds `text`, and returns the log.
    fn wait_for(&mut self, text: &str) -> String {
        self.wait_until(text, |log| log.contains(text))
    }

    /// Waits until the log is as `done` asks, and returns it.
    fn wait_until(&mut self, what: &str, done: impl Fn(&str) -> bool) -> String {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let ended = self.child.try_wait().unwrap();
            let log = self.log();
            if done(&log) {
                return log;
            }
            assert!(
                ended.is_none() && Instant::now() < deadline,
                "no `{what}` in the log, the game {ended:?}:\n{log}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Waits for the game to end by itself, and returns the log.
    fn wait_for_exit(&mut self) -> String {
        let deadline = Instant::now() + PATIENCE;
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "still running:\n{}", self.log());
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(status.success(), "{status}:\n{}", self.log());
        self.log()
    }
}

impl Fixture {
    /// The test game's own content as the shipped package.
    fn new(name: &str) -> Self {
        let dir = Self::dir(name);
        Self::ship(dir, &Path::new(env!("CARGO_MANIFEST_DIR")).join("content"))
    }

    /// The test game's bindings and these files, by name, as the shipped package. Their
    /// sources are gone once it is cooked.
    fn with_content(name: &str, files: &[(&str, &str)]) -> Self {
        let dir = Self::dir(name);
        let root = dir.join("sources");
        std::fs::create_dir_all(&root).unwrap();
        let bindings = include_str!("../../../content/bindings.toml");
        for (file, text) in files.iter().chain(&[("bindings.toml", bindings)]) {
            std::fs::write(root.join(file), text).unwrap();
        }
        let f = Self::ship(dir, &root);
        std::fs::remove_dir_all(&root).unwrap();
        f
    }

    /// A fresh directory.
    fn dir(name: &str) -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "mudwright-mods-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("user")).unwrap();
        dir
    }

    /// Cooks the shipped package from `root` with the game's cook mode.
    fn ship(dir: PathBuf, root: &Path) -> Self {
        let exe = PathBuf::from(env!("CARGO_BIN_EXE_testgame"));
        let out = Command::new(&exe)
            .arg(mudwright::COOK_CONTENT)
            .arg(root)
            .arg(dir.join("game.mwpk"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Self { dir, exe }
    }

    /// A directory that already holds the shipped package.
    fn over(dir: PathBuf) -> Self {
        let exe = PathBuf::from(env!("CARGO_BIN_EXE_testgame"));
        Self { dir, exe }
    }

    fn user(&self) -> PathBuf {
        self.dir.join("user")
    }

    fn cache(&self) -> PathBuf {
        self.user().join("cache")
    }

    fn mod_dir(&self, id: &str) -> PathBuf {
        self.user().join("mods").join(id)
    }

    /// Installs a folder mod with `content` and `textures` textures.
    fn install(&self, id: &str, content: &str, textures: usize) {
        write_mod(&self.mod_dir(id), id, content, textures);
    }

    /// The stored mod list: these mods active, in this order.
    fn activate(&self, ids: &[&str]) {
        let list: String = ids
            .iter()
            .map(|id| format!("[[mod]]\nid = \"{id}\"\nactive = true\n"))
            .collect();
        std::fs::write(self.user().join("mod_list.toml"), list).unwrap();
    }

    /// Starts the game as a release build, with more options.
    fn start(&self, options: &[&str]) -> Run {
        let log = self.user().join("log.txt");
        let _ = std::fs::remove_file(&log);
        let child = Command::new(&self.exe)
            .arg("--user-data")
            .arg(self.user())
            .args(["--test-hooks", "--test-release", "--test-require-package"])
            .arg(self.dir.join("game.mwpk"))
            .args(["--test-log-texts", "boot", "--test-log-texts", "mods"])
            // A killed run leaves a lost report, whose notice would take the keys pressed on
            // the next start's main menu.
            .arg("--test-no-crash-notice")
            .args(options)
            .env("SDL_VIDEO_DRIVER", "dummy")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Run { child, log }
    }

    /// Starts the game, waits for the main menu, ends it, and returns the log.
    fn to_main_menu(&self) -> String {
        self.start(&[]).wait_for(MAIN_MENU)
    }

    #[cfg(unix)]
    fn cache_read_only(&self, read_only: bool) {
        use std::os::unix::fs::PermissionsExt;
        let mode = if read_only { 0o555 } else { 0o755 };
        for dir in [self.cache(), self.cache().join("mod_packages")] {
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode));
        }
    }

    #[cfg(not(unix))]
    fn cache_read_only(&self, _: bool) {}
}

/// A PNG that cooks in about 15 ms on the dev server's test build.
fn texture(shade: u8) -> Vec<u8> {
    rgba8(128, 128, |x, y| [x as u8 * 2, y as u8 * 2, shade, 255])
}

fn texture_file(i: usize) -> String {
    format!("textures/t{i:04}.png")
}

fn write_mod(root: &Path, id: &str, content: &str, textures: usize) {
    std::fs::create_dir_all(root.join("textures")).unwrap();
    std::fs::write(root.join("mod.toml"), manifest(id)).unwrap();
    std::fs::write(root.join("content.toml"), content).unwrap();
    let png = texture(0);
    for i in 0..textures {
        std::fs::write(root.join(texture_file(i)), &png).unwrap();
    }
}

fn manifest(id: &str) -> String {
    format!("id = \"{id}\"\nname = \"Mod {id}\"\nversion = \"1\"\n")
}

/// A patch of the menu's keys: confirm.
fn confirm_on(key: &str) -> String {
    format!(
        "[[bindings]]\nid = \"menu\"\npatch = true\n\n[bindings.actions.confirm]\n\
         keyboard_mouse = [{{ key = \"{key}\", match = \"position\" }}]\n"
    )
}

/// The options that press `keys` one after another once `screen` shows `text`.
fn press<'a>(screen: &'a str, text: &'a str, keys: &[&'a str]) -> Vec<&'a str> {
    keys.iter()
        .flat_map(|key| ["--test-key-on-text", screen, text, key])
        .collect()
}

/// The keys that open the mod list from the main menu: down to its button, and confirm.
fn open_mods<'a>(down: &'a str, confirm: &'a str) -> Vec<&'a str> {
    press("main_menu", "Mods", &[down, down, down, down, confirm])
}

/// Each count of cooked files the boot screen showed for a mod, with its number of files.
fn counts(log: &str, name: &str) -> Vec<(usize, usize)> {
    let of = |line: &str| {
        let (_, rest) = line.split_once("test hook: boot shows: ")?;
        let (_, rest) = rest.split_once(&format!("{name}: "))?;
        let (done, rest) = rest.split_once(" of ")?;
        let (total, _) = rest.split_once(" files")?;
        let number = |text: &str| text.replace(',', "").parse().ok();
        Some((number(done)?, number(total)?))
    };
    log.lines().filter_map(of).collect()
}

/// How many assets the log says the mod's cook cooked, not taken from the cook cache.
fn cooked(log: &str, id: &str) -> Option<usize> {
    let (_, rest) = log.split_once(&format!("mod `{id}` cooked, "))?;
    rest.split_once(" assets")?.0.parse().ok()
}

/// Where `text` is in the log.
fn at(log: &str, text: &str) -> usize {
    log.find(text)
        .unwrap_or_else(|| panic!("no `{text}` in the log:\n{log}"))
}

/// The seconds since the start at which the log has its line with `text`.
fn time_of(log: &str, text: &str) -> f64 {
    let line = log.lines().find(|l| l.contains(text));
    let line = line.unwrap_or_else(|| panic!("no `{text}` in the log:\n{log}"));
    line.split_whitespace().next().unwrap().parse().unwrap()
}

/// What the mod list screen last showed.
fn mods_shown(log: &str) -> &str {
    let (_, shown) = log.rsplit_once(MODS_SHOWN).unwrap_or_default();
    shown.lines().next().unwrap_or_default()
}

// req: ENG-LOOP-033, ENG-MOD-020
#[test]
fn a_changed_mod_list_cooks_with_a_rising_count_before_the_main_menu() {
    let f = Fixture::new("cook");
    f.install("a", &confirm_on("F5"), 200);
    f.activate(&["a"]);
    let log = f.to_main_menu();
    assert_eq!(cooked(&log, "a"), Some(200), "{log}");
    assert!(at(&log, "mod `a` cooked") < at(&log, MAIN_MENU), "{log}");
    let shown = counts(&log[..at(&log, MAIN_MENU)], "Mod a");
    assert!(shown.len() > 20, "{log}");
    assert!(shown.iter().all(|&(_, total)| total == 200), "{log}");
    assert!(shown.is_sorted_by(|a, b| a.0 < b.0), "{log}");
    assert!(shown[0].0 < 20 && shown.last().unwrap().0 > 180, "{log}");
}

// req: ENG-MOD-021, ENG-LOOP-033
#[test]
fn skipping_mid_cook_reaches_the_main_menu_without_the_mod_and_the_next_start_resumes_it() {
    let f = Fixture::new("skip");
    f.install("small", "", 1);
    f.install("big", &confirm_on("F5"), 200);
    f.activate(&["small", "big"]);
    // Return skips on the boot screen, and, without big's patch, confirms in the main menu.
    let mut options = press("boot", "Mod big: 1", &["Return"]);
    options.extend(open_mods("Down", "Return"));
    let log = f.start(&options).wait_for(MODS_SHOWN);
    let menu = at(&log, MAIN_MENU);
    assert!(at(&log, "mod `small` cooked") < menu, "{log}");
    assert!(at(&log, "mod `big` skipped") < menu, "{log}");
    assert_eq!(cooked(&log, "big"), None, "{log}");
    let shown = mods_shown(&log);
    assert!(
        shown.contains(&format!(
            "Mod small | 1 | Running{EDITS} | Mod big | 1 | Skipped this run{EDITS}"
        )),
        "{shown}"
    );
    let stored = std::fs::read_to_string(f.user().join("mod_list.toml")).unwrap();
    assert_eq!(stored.matches("active = true").count(), 2, "{stored}");
    let finished = counts(&log, "Mod big").last().unwrap().0;
    assert!((1..200).contains(&finished), "{log}");

    // The next start cooks it, without the finished textures, and its patch is active.
    let log = f.start(&open_mods("Down", "F5")).wait_for(MODS_SHOWN);
    let rest = cooked(&log, "big").unwrap();
    assert!(rest > 0 && rest <= 200 - finished, "{rest}, {finished}");
    assert!(!mods_shown(&log).contains("Skipped"), "{log}");
}

/// Closes the game at a frame of Boot with a mod whose cook takes 60 s, and checks that it
/// exits within 1 s without asking. Returns how many files the cook had finished, or nothing
/// if it hadn't finished one.
fn close_into_the_cook(frame: u32) -> Option<(Fixture, usize)> {
    let f = Fixture::new(&format!("quit-{frame}"));
    // On the dev server's test build, 5,000 textures take over 60 s.
    f.install("slow", "", 5_000);
    f.activate(&["slow"]);
    let frame = frame.to_string();
    let options = ["--frame-cap", "30", "--test-close-at-frame", &frame];
    let log = f.start(&options).wait_for_exit();
    const REQUEST: &str = "close request: requesting Exit";
    let took = time_of(&log, "exiting with code 0") - time_of(&log, REQUEST);
    assert!(took < 1.0, "{took} s:\n{log}");
    assert!(!log.contains("the game's close handler"), "{log}");
    assert!(!log.contains("main_menu"), "{log}");
    let (finished, _) = *counts(&log, "Mod slow").last()?;
    if finished == 0 {
        return None;
    }
    assert!(finished < 5_000, "{log}");
    Some((f, finished))
}

// req: ENG-LOOP-052, ENG-PLAT-062
#[test]
fn closing_2_s_into_a_60_s_cook_exits_within_1_s_without_the_confirmation() {
    // A close while the cook still lists the mod's files and cooks its data content.
    close_into_the_cook(5);
    // The close comes 2 s after the start. A slow machine can spend them reading the mod's
    // files, before the cook finishes its first; there a fresh game closes later.
    let (f, finished) = [60, 120, 240]
        .into_iter()
        .find_map(close_into_the_cook)
        .expect("a close request after the cook's first file");

    // The next start cooks only what wasn't cooked: with the mod cut to the finished textures
    // and some more, so this doesn't take the rest of the 60 s, at most those. Some of them
    // finished too, between the last count shown and the exit: over 10 on a fast runner.
    const MORE: usize = 200;
    for i in finished + MORE..5_000 {
        std::fs::remove_file(f.mod_dir("slow").join(texture_file(i))).unwrap();
    }
    let log = f.to_main_menu();
    let rest = cooked(&log, "slow").unwrap();
    assert!((1..=MORE).contains(&rest), "{rest}:\n{log}");
}

// req: ENG-MOD-017, ENG-MOD-028, ENG-DATA-049
#[test]
fn unchanged_mods_are_reused_and_without_the_record_cook_only_their_data_content() {
    let f = Fixture::new("reuse");
    // Each binds one menu action to other keys, so the mod list opens and closes by the keys
    // of all three.
    f.install("a", &confirm_on("F5"), 2);
    let keys = "{ keys = { up = \"I\", down = \"K\", left = \"J\", right = \"L\" }, match = \"position\" }";
    let menu = |action: &str, keys: &str| {
        format!(
            "[[bindings]]\nid = \"menu\"\npatch = true\n\n[bindings.actions.{action}]\n\
             keyboard_mouse = [{keys}]\n"
        )
    };
    f.install("b", &menu("navigate", keys), 2);
    let back = "{ key = \"Escape\", match = \"position\" }, { key = \"F7\", match = \"position\" }";
    f.install("c", &menu("back", back), 2);
    f.activate(&["a", "b", "c"]);
    let mut options = open_mods("K", "F5");
    options.extend(press("mods", "Conflicts", &["F7"]));
    let shows_all = || {
        f.start(&options)
            .wait_until("the mod list opened and closed", |log| {
                log.matches(MODS_SHOWN).count() == 2 && mods_shown(log).is_empty()
            })
    };
    let log = shows_all();
    for id in ["a", "b", "c"] {
        assert_eq!(cooked(&log, id), Some(2), "{log}");
    }

    let log = shows_all();
    for id in ["a", "b", "c"] {
        assert!(log.contains(&format!("mod `{id}` reused")), "{log}");
        assert_eq!(cooked(&log, id), None, "{log}");
    }
    assert!(!log.contains(DATA_COOKED), "{log}");
    assert!(counts(&log, "Mod a").is_empty(), "no cook job ran\n{log}");

    std::fs::remove_file(f.cache().join("mods.record")).unwrap();
    let log = shows_all();
    assert!(log.contains(&format!("{DATA_COOKED}3 mods")), "{log}");
    for id in ["a", "b", "c"] {
        assert_eq!(cooked(&log, id), Some(0), "{log}");
    }
}

// req: ENG-MOD-018
#[test]
fn swapping_two_mods_cooks_no_asset_and_changing_a_texture_cooks_only_it() {
    let f = Fixture::new("change");
    f.install("a", "", 3);
    f.install("b", "", 3);
    f.activate(&["a", "b"]);
    let start = |expected: [usize; 2]| {
        let log = f.to_main_menu();
        assert!(log.contains(&format!("{DATA_COOKED}2 mods")), "{log}");
        let cooked = ["a", "b"].map(|id| cooked(&log, id).unwrap());
        assert_eq!(cooked, expected, "{log}");
    };
    start([3, 3]);
    f.activate(&["b", "a"]);
    start([0, 0]);
    std::fs::write(f.mod_dir("a").join(texture_file(1)), texture(9)).unwrap();
    start([1, 0]);
}

// req: ENG-MOD-019
#[test]
fn a_mod_whose_cook_was_killed_halfway_runs_only_after_the_next_start_cooks_the_rest() {
    let f = Fixture::new("kill");
    f.install("big", &confirm_on("F5"), 200);
    f.activate(&["big"]);
    let half = |log: &str| counts(log, "Mod big").last().is_some_and(|c| c.0 >= 100);
    let mut run = f.start(&[]);
    let log = run.wait_until("100 textures", half);
    drop(run);
    assert!(!log.contains(MAIN_MENU), "{log}");
    assert!(!f.cache().join("mods.record").exists());
    let log = f.start(&open_mods("Down", "F5")).wait_for(MODS_SHOWN);
    let rest = cooked(&log, "big").unwrap();
    assert!((1..=100).contains(&rest), "{rest}:\n{log}");
    assert!(at(&log, "mod `big` cooked") < at(&log, MAIN_MENU), "{log}");
}

// req: ENG-MOD-019
#[test]
fn a_cook_killed_after_the_first_package_runs_again_with_that_mod_changed_back() {
    let f = Fixture::new("revert");
    f.install("first", "", 1);
    f.install("second", "", 60);
    f.activate(&["first", "second"]);
    f.to_main_menu();
    let changed = f.mod_dir("first").join(texture_file(0));
    let before: SystemTime = std::fs::metadata(&changed).unwrap().modified().unwrap();
    std::fs::write(&changed, texture(9)).unwrap();
    for i in 0..60 {
        std::fs::write(f.mod_dir("second").join(texture_file(i)), texture(9)).unwrap();
    }
    // The second mod cooks once the first one's package is written.
    let mut run = f.start(&[]);
    let log = run.wait_for("Mod second: 1");
    drop(run);
    assert!(!log.contains(MAIN_MENU), "{log}");
    std::fs::write(&changed, texture(0)).unwrap();
    let file = std::fs::File::options().write(true).open(&changed).unwrap();
    file.set_modified(before).unwrap();
    drop(file);
    let log = f.to_main_menu();
    assert!(log.contains(&format!("{DATA_COOKED}2 mods")), "{log}");
    assert!(!log.contains("reused"), "{log}");
    assert_eq!(cooked(&log, "first"), Some(0), "{log}");
}

// req: ENG-MOD-001
#[test]
fn a_mod_as_a_folder_and_as_an_archive_cooks_to_the_same_packages_and_content() {
    let folder = Fixture::new("folder");
    folder.install("a", &confirm_on("F5"), 2);
    let archive = Fixture::new("archive");
    let mut entries = vec![
        ZipEntry::stored("mod.toml", manifest("a").as_bytes()),
        ZipEntry::stored("content.toml", confirm_on("F5").as_bytes()),
    ];
    entries.extend((0..2).map(|i| ZipEntry::stored(&texture_file(i), &texture(0))));
    std::fs::create_dir_all(archive.user().join("mods")).unwrap();
    std::fs::write(archive.user().join("mods/a.zip"), write_zip(&entries)).unwrap();
    let packages = [folder, archive].map(|f| {
        f.activate(&["a"]);
        let log = f.start(&open_mods("Down", "F5")).wait_for(MODS_SHOWN);
        assert!(mods_shown(&log).contains("Mod a | 1 | Running"), "{log}");
        ["mods.mwpk", "mod_packages/a.mwpk"].map(|p| std::fs::read(f.cache().join(p)).unwrap())
    });
    assert!(packages[0] == packages[1]);
}

// req: ENG-MOD-014
#[test]
fn two_mods_replacing_one_texture_are_named_in_the_log_and_the_mod_list() {
    let f = Fixture::new("conflict");
    f.install("a", "", 1);
    f.install("b", "", 1);
    f.activate(&["a", "b"]);
    let log = f.start(&open_mods("Down", "Return")).wait_for(MODS_SHOWN);
    let names_all = |l: &&str| {
        ["textures/t0000", "`a`", "`b`"]
            .iter()
            .all(|t| l.contains(t))
    };
    let lines: Vec<&str> = log.lines().filter(names_all).collect();
    assert_eq!(lines.len(), 1, "{log}");
    assert!(
        mods_shown(&log).contains("Mod a and Mod b | 1 conflict"),
        "{log}"
    );
}

// req: ENG-MOD-015
#[test]
fn mods_in_the_user_data_folder_and_in_the_registered_directory_are_both_listed() {
    let mut f = Fixture::new("registered");
    f.install("a", "", 0);
    // The test game registers the `mods` directory next to its executable.
    let install = f.dir.join("install");
    write_mod(
        &install.join(testgame::INSTALLED_MODS).join("b"),
        "b",
        "",
        0,
    );
    let from = f.exe.parent().unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        if entry.path().extension().is_some_and(|e| e == "dll") {
            std::fs::copy(entry.path(), install.join(entry.file_name())).unwrap();
        }
    }
    let exe = install.join(f.exe.file_name().unwrap());
    if std::fs::hard_link(&f.exe, &exe).is_err() {
        std::fs::copy(&f.exe, &exe).unwrap();
    }
    f.exe = exe;
    let log = f.start(&open_mods("Down", "Return")).wait_for(MODS_SHOWN);
    let shown = mods_shown(&log);
    assert!(
        shown.contains("Mod a") && shown.contains("Mod b"),
        "{shown}"
    );
}

// req: ENG-MOD-030
#[cfg(unix)]
#[test]
fn with_a_read_only_cache_a_changed_mod_is_skipped_and_the_others_run() {
    let f = Fixture::new("read-only");
    let menu = |navigate: &str, confirm: &str| {
        format!(
            "[[bindings]]\nid = \"menu\"\nreplace = true\n\n[bindings.actions.navigate]\nkeyboard_mouse = \
             [{{ keys = {{ up = \"U\", down = \"{navigate}\", left = \"J\", right = \"L\" }}, \
             match = \"position\" }}]\n\n[bindings.actions.confirm]\n\
             keyboard_mouse = [{{ key = \"{confirm}\", match = \"position\" }}]\n"
        )
    };
    f.install("a", "[[item]]\nid = \"a_item\"\n", 1);
    f.install("b", &menu("N", "F6"), 1);
    f.install("c", &confirm_on("F5"), 1);
    f.activate(&["a", "b", "c"]);
    // B replaces the menu's entry, and C patches B's.
    f.start(&open_mods("N", "F5")).wait_for(MODS_SHOWN);

    f.cache_read_only(true);
    if std::fs::write(f.cache().join("probe"), "").is_ok() {
        // Root writes through a read-only folder: the content crate's tests cover the logic.
        eprintln!("skipped: running as root, the cache can't be made read-only");
        return;
    }
    std::fs::write(f.mod_dir("b").join("content.toml"), menu("M", "F6")).unwrap();
    // Down is the game's own key, F5 is C's on the game's entry. In the mod list, focus moves
    // to B, whose details show its error.
    let mut options = open_mods("Down", "F5");
    options.extend(press("mods", "Conflicts", &["Down"]));
    let log = f
        .start(&options)
        .wait_until("B's error in the mod list", |log| {
            mods_shown(log).contains("cache")
        });
    let shown = mods_shown(&log);
    assert!(
        shown.contains(&format!(
            "Mod a | 1 | Running{EDITS} | Mod b | 1 | Skipped this run{EDITS} | Mod c | 1 | Running"
        )),
        "{shown}"
    );
    assert!(at(&log, "mod `b` skipped") < at(&log, MAIN_MENU), "{log}");
}

// req: ENG-UI-040
#[test]
fn a_mod_turned_off_and_another_moved_up_change_the_game_only_after_a_restart() {
    let f = Fixture::new("list-edit");
    // A's confirm key replaces the game's.
    f.install("a", &confirm_on("F5"), 0);
    f.install("b", "", 0);
    f.activate(&["a", "b"]);
    // Focus starts on A's name: Right reaches A's switch, which F5 turns off; Down reaches B's
    // switch, and Right B's up button, which F5 presses again, since A still runs.
    let mut options = open_mods("Down", "F5");
    options.extend(press(
        "mods",
        "Conflicts",
        &["Right", "F5", "Down", "Right", "F5"],
    ));
    let stored = "the mod list for the next start: b, a (off)";
    // The list is stored as the key is handled, and shown on the next frame: wait for both.
    let log = f.start(&options).wait_until("both changes shown", |log| {
        log.contains(stored)
            && mods_shown(log).starts_with("Mods | Mod b")
            && mods_shown(log).contains("next start")
    });
    assert!(
        log.contains("the mod list for the next start: a (off), b"),
        "{log}"
    );
    // Nothing changed in the running game: both mods still run, and nothing cooked again.
    let shown = mods_shown(&log);
    assert!(
        shown
            .contains("Mod b | 1 | Running | On | Move up | Move down | Mod a | 1 | Running | Off"),
        "{shown}"
    );
    assert_eq!(log.matches(DATA_COOKED).count(), 1, "{log}");

    // After a restart, A is gone, so the game's own confirm key opens the mod list, and B
    // comes first.
    let log = f.start(&open_mods("Down", "Return")).wait_for(MODS_SHOWN);
    assert!(log.contains(&format!("{DATA_COOKED}1 mods")), "{log}");
    let shown = mods_shown(&log);
    assert!(
        shown.starts_with(&format!(
            "Mods | Mod b | 1 | Running{EDITS} | Mod a | 1 | Inactive | Off"
        )),
        "{shown}"
    );
}
