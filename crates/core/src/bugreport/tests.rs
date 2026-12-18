use std::time::{Duration, UNIX_EPOCH};

use super::*;
use crate::Timers;

/// A fresh user data directory, inside a home directory named `diagtestuser`.
struct Dirs {
    root: PathBuf,
    home: PathBuf,
    data: PathBuf,
}

impl Dirs {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("mudwright-bugreport-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let home = root.join("diagtestuser");
        let data = home.join("data");
        fs::create_dir_all(data.join("crash-reports")).unwrap();
        Self { root, home, data }
    }

    /// The user data directory with a log, a previous log, one panic report with its minidump,
    /// and a settings file, each naming a path inside the home directory.
    fn filled(name: &str) -> Self {
        let dirs = Self::new(name);
        let path = dirs.data.join("mods").join("broken").join("items.ron");
        let path = path.display();
        fs::write(
            dirs.data.join(LOG_FILE),
            format!("current log\n{path}: unknown field\n"),
        )
        .unwrap();
        fs::write(dirs.data.join(LOG_BACKUP), "previous log\n").unwrap();
        let reports = dirs.data.join("crash-reports");
        fs::write(
            reports.join("20261218-120000-panic.txt"),
            format!("test hook: panic reading {path}\n"),
        )
        .unwrap();
        fs::write(
            reports.join("20261218-120000-panic.dmp"),
            format!("MDMP module {path}"),
        )
        .unwrap();
        fs::write(reports.join("seen"), "20261218-120000-panic.txt").unwrap();
        fs::write(
            dirs.data.join("settings.toml"),
            format!("[audio]\nmaster = 0.5\n# {path}\n"),
        )
        .unwrap();
        dirs
    }

    fn request(&self) -> BundleRequest {
        BundleRequest {
            settings: Some(self.data.join("settings.toml")),
            mods: format!("1. testmod 0.1.0 ({})", self.data.join("mods").display()),
            redactor: Redactor::new(Some(&self.home)),
            ..BundleRequest::new(&self.data, self.data.join("crash-reports"))
        }
    }

    /// The names of the files in the user data directory itself.
    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.data)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Dirs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn at(secs: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(secs)
}

/// 2026-12-18 12:00:00 UTC.
const NOON: u64 = 1_797_595_200;

fn entry<'a>(entries: &'a [(String, Vec<u8>)], name: &str) -> &'a str {
    let (_, bytes) = entries
        .iter()
        .find(|(n, _)| n == name)
        .unwrap_or_else(|| panic!("no {name} in {:?}", names(entries)));
    std::str::from_utf8(bytes).unwrap()
}

fn names(entries: &[(String, Vec<u8>)]) -> Vec<&str> {
    entries.iter().map(|(n, _)| n.as_str()).collect()
}

/// Timers that ran `frames` frames.
fn timers_after(frames: u32, dir: &Path) -> Timers {
    let mut timers = Timers::with_clock(dir, || Duration::ZERO);
    for _ in 0..frames {
        timers.begin_frame();
        timers.end_frame();
    }
    timers
}

// req: ENG-DIAG-008
#[test]
fn a_bundle_holds_logs_reports_settings_mods_timing_rows_and_the_save() {
    let dirs = Dirs::filled("contents");
    let timers = timers_after(1_000, &dirs.data);
    let request = BundleRequest {
        timing: timers.recent_capture(),
        save: BundleSave::Save {
            name: "bundle.save".to_owned(),
            bytes: vec![1, 2, 3, 0, 255],
        },
        ..dirs.request()
    };
    let path = write_bundle(&dirs.data, &request, at(NOON)).unwrap();
    assert_eq!(path, dirs.data.join("bugreport-20261218-120000.zip"));
    let entries = read_bundle(&path).unwrap();

    assert!(entry(&entries, "logs/log.txt").starts_with("current log"));
    assert_eq!(entry(&entries, "logs/log.previous.txt"), "previous log\n");
    assert!(entry(&entries, "crash-reports/20261218-120000-panic.txt").contains("panic reading"));
    assert!(entry(&entries, "settings/settings.toml").contains("master = 0.5"));
    assert!(entry(&entries, "mods.txt").starts_with("1. testmod 0.1.0"));
    let save = entries.iter().find(|(n, _)| n == "save/bundle.save");
    assert_eq!(save.unwrap().1, [1, 2, 3, 0, 255]);

    let timing = entry(&entries, "timing.csv");
    let mut lines = timing.lines();
    assert_eq!(lines.next().unwrap(), crate::timers::capture_header());
    let frames: Vec<u64> = lines
        .map(|l| l.split(',').next().unwrap().parse().unwrap())
        .collect();
    assert_eq!(frames, (700..1_000).collect::<Vec<_>>());

    let notes = entry(&entries, "bundle.txt");
    assert!(notes.contains("1 minidumps left out"), "{notes}");
    assert!(!names(&entries).iter().any(|n| n.ends_with(".dmp")));
}

// req: ENG-DIAG-008
#[test]
fn a_bundle_without_a_world_says_why_it_has_no_save() {
    let dirs = Dirs::new("no-save");
    let request = BundleRequest {
        save: BundleSave::Without("the game is in Edit".to_owned()),
        ..dirs.request()
    };
    let path = write_bundle(&dirs.data, &request, at(NOON)).unwrap();
    let entries = read_bundle(&path).unwrap();
    assert!(!names(&entries).iter().any(|n| n.starts_with("save/")));
    let notes = entry(&entries, "bundle.txt");
    assert!(notes.contains("No save: the game is in Edit."), "{notes}");
    assert!(notes.contains("No log.txt."), "{notes}");
}

// req: ENG-DIAG-004
#[test]
fn a_bundle_names_the_os_user_only_in_minidumps_the_player_opted_in_to() {
    let dirs = Dirs::filled("private");
    let path = write_bundle(&dirs.data, &dirs.request(), at(NOON)).unwrap();
    for (name, bytes) in read_bundle(&path).unwrap() {
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("diagtestuser"), "{name}: {text}");
    }
    let log = entry(&read_bundle(&path).unwrap(), "logs/log.txt").to_owned();
    let sep = std::path::MAIN_SEPARATOR;
    let shown = crate::privacy::HOME_SHOWN;
    assert!(log.contains(&format!("{shown}{sep}data{sep}mods")), "{log}");

    let request = BundleRequest {
        minidumps: true,
        ..dirs.request()
    };
    let path = write_bundle(&dirs.data, &request, at(NOON + 1)).unwrap();
    let entries = read_bundle(&path).unwrap();
    let dump = entry(&entries, "crash-reports/20261218-120000-panic.dmp");
    assert!(
        dump.starts_with("MDMP"),
        "the minidump as it is, unrewritten"
    );
    assert!(!entry(&entries, "bundle.txt").contains("left out"));
}

// req: ENG-DIAG-010
#[test]
fn a_bundle_on_a_full_disk_leaves_no_archive_and_names_the_problem() {
    let dirs = Dirs::filled("full");
    let size = {
        let other = Dirs::filled("full-size");
        let path = write_bundle(&other.data, &other.request(), at(NOON)).unwrap();
        fs::metadata(path).unwrap().len()
    };
    let before = dirs.names();
    // Full at once, in the first entry, and one byte before the end record is complete.
    for space in [0, 100, size - 1] {
        let request = BundleRequest {
            disk_space: Some(space),
            ..dirs.request()
        };
        let error = write_bundle(&dirs.data, &request, at(NOON)).unwrap_err();
        assert!(error.problem().contains("is full"), "{error}");
        assert!(error.to_string().starts_with("can't write the bug report"));
        assert!(!error.to_string().contains("diagtestuser"), "{error}");
        assert_eq!(dirs.names(), before, "no archive, partial or whole");
    }
    // A disk with room for it takes the same bundle.
    write_bundle(&dirs.data, &dirs.request(), at(NOON)).unwrap();
}

#[test]
fn the_five_newest_bundles_stay_and_one_name_takes_a_counter() {
    let dirs = Dirs::new("keep");
    fs::write(dirs.data.join("bugreport-notes.txt"), "not a bundle").unwrap();
    let mut paths = Vec::new();
    for secs in [
        NOON,
        NOON,
        NOON + 60,
        NOON + 120,
        NOON + 180,
        NOON + 240,
        NOON + 300,
    ] {
        paths.push(write_bundle(&dirs.data, &dirs.request(), at(secs)).unwrap());
    }
    assert_eq!(paths[1], dirs.data.join("bugreport-20261218-120000-2.zip"));
    assert_eq!(
        dirs.names()
            .into_iter()
            .filter(|n| n.starts_with("bugreport-"))
            .collect::<Vec<_>>(),
        [
            "bugreport-20261218-120100.zip",
            "bugreport-20261218-120200.zip",
            "bugreport-20261218-120300.zip",
            "bugreport-20261218-120400.zip",
            "bugreport-20261218-120500.zip",
            "bugreport-notes.txt",
        ]
    );
}

#[test]
fn a_log_enters_a_bundle_as_its_last_8_mb_of_whole_lines() {
    let dirs = Dirs::new("tail");
    let line = "x".repeat(99) + "\n";
    let mut log = line.repeat(90_000); // 9 MB
    log.push_str("the last line\n");
    fs::write(dirs.data.join(LOG_FILE), &log).unwrap();
    let path = write_bundle(&dirs.data, &dirs.request(), at(NOON)).unwrap();
    let tail = entry(&read_bundle(&path).unwrap(), "logs/log.txt").to_owned();
    assert!(tail.len() as u64 <= LOG_TAIL);
    assert!(tail.len() as u64 > LOG_TAIL - 100);
    assert!(tail.ends_with("the last line\n"));
    assert!(tail.starts_with(&line));
}
