//! Crash and hang report files: their names, and the newest ones the folder keeps (ENG-DIAG,
//! Crash reports).

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The reports the folder keeps, with their minidumps (ENG-DIAG-007).
pub const KEEP: usize = 10;
/// A report's file extension.
pub const REPORT_EXTENSION: &str = "txt";
/// A minidump's file extension; a minidump shares its report's name.
pub const DUMP_EXTENSION: &str = "dmp";

/// The file in the report folder that names the newest report the player has been told about
/// (ENG-DIAG-005).
pub const SEEN_FILE: &str = "seen";

/// What a report is about; its name says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A Rust panic, reported by the panic hook.
    Panic,
    /// A crash that is not a panic, reported by the crash helper.
    Crash,
    /// A main thread that finished no frame for 10 s.
    Hang,
    /// A game that ended without a clean exit and without a crash report.
    Lost,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Panic => "panic",
            Kind::Crash => "crash",
            Kind::Hang => "hang",
            Kind::Lost => "lost",
        }
    }
}

/// Creates a new, empty report in `dir`, named after the time, the kind, and a counter when
/// that name exists; returns the file and its path.
pub(crate) fn create(dir: &Path, kind: Kind, time: SystemTime) -> io::Result<(File, PathBuf)> {
    fs::create_dir_all(dir)?;
    let stem = format!("{}-{}", utc_stamp(time), kind.name());
    for n in 1..1_000 {
        let name = if n == 1 {
            format!("{stem}.{REPORT_EXTENSION}")
        } else {
            format!("{stem}-{n}.{REPORT_EXTENSION}")
        };
        let path = dir.join(name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other(
        "a thousand reports already have this name",
    ))
}

/// Deletes all but the `keep` newest reports in `dir`, each with its minidump; other files
/// stay.
pub(crate) fn prune(dir: &Path, keep: usize) {
    let reports = newest_first(dir);
    for (_, report) in reports.into_iter().skip(keep) {
        let _ = fs::remove_file(report.with_extension(DUMP_EXTENSION));
        let _ = fs::remove_file(report);
    }
}

/// The reports in `dir`, newest first: by modification time, then by the time in the name,
/// then by its counter, so a coarse file time still puts `…-panic-2.txt` after `…-panic.txt`.
fn newest_first(dir: &Path) -> Vec<(SystemTime, PathBuf)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut reports: Vec<(SystemTime, PathBuf)> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| is_report(p))
        .map(|p| {
            let modified = fs::metadata(&p)
                .and_then(|m| m.modified())
                .unwrap_or(UNIX_EPOCH);
            (modified, p)
        })
        .collect();
    reports.sort_unstable_by_key(|(modified, path)| {
        std::cmp::Reverse((*modified, name_order(path), path.clone()))
    });
    reports
}

/// A report name's time stamp and counter, which is 1 without a suffix.
fn name_order(report: &Path) -> (String, u32) {
    let stem = report
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let counter = stem
        .rsplit_once('-')
        .and_then(|(_, n)| n.parse().ok())
        .unwrap_or(1);
    (stem.get(..15).unwrap_or_default().to_owned(), counter)
}

/// The newest report in `dir`, if the player hasn't been told about it: the [`SEEN_FILE`]
/// names another report, or none (ENG-DIAG-005).
pub fn unseen_report(dir: &Path) -> Option<PathBuf> {
    let (_, newest) = newest_first(dir).into_iter().next()?;
    let seen = fs::read_to_string(dir.join(SEEN_FILE)).unwrap_or_default();
    let name = newest.file_name()?.to_str()?;
    (seen.trim() != name).then_some(newest)
}

/// Records `report` as the newest report the player has been told about.
pub fn mark_seen(report: &Path) -> io::Result<()> {
    let (Some(dir), Some(name)) = (report.parent(), report.file_name()) else {
        return Err(io::Error::other("a report path names a file in a folder"));
    };
    fs::write(dir.join(SEEN_FILE), name.as_encoded_bytes())
}

/// Whether a file is a report: `YYYYMMDD-HHMMSS-<kind>[-n].txt`.
pub(crate) fn is_report(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Some(stem) = name.strip_suffix(&format!(".{REPORT_EXTENSION}")) else {
        return false;
    };
    let bytes = stem.as_bytes();
    bytes.len() > 16
        && bytes[..8].iter().all(u8::is_ascii_digit)
        && bytes[8] == b'-'
        && bytes[9..15].iter().all(u8::is_ascii_digit)
        && bytes[15] == b'-'
        && [Kind::Panic, Kind::Crash, Kind::Hang, Kind::Lost]
            .iter()
            .any(|k| stem[16..].starts_with(k.name()))
}

/// `YYYYMMDD-HHMMSS` in UTC.
pub(crate) fn utc_stamp(time: SystemTime) -> String {
    let (year, month, day, hour, minute, second) = utc_parts(time);
    format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}")
}

/// The UTC year, month, day, hour, minute, and second of `time`.
pub(crate) fn utc_parts(time: SystemTime) -> (u32, u32, u32, u32, u32, u32) {
    let secs = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rest) = (secs / 86_400, secs % 86_400);
    let (year, month, day) = civil_from_days(days as i64);
    let clock = |v: u64| v as u32;
    (
        u32::try_from(year).unwrap_or(0),
        month,
        day,
        clock(rest / 3_600),
        clock(rest % 3_600 / 60),
        clock(rest % 60),
    )
}

/// The proleptic Gregorian date of a day count since 1970-01-01 (Howard Hinnant's
/// algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn utc_stamps_follow_the_calendar() {
        let at = |secs| utc_stamp(UNIX_EPOCH + Duration::from_secs(secs));
        assert_eq!(at(0), "19700101-000000");
        assert_eq!(at(951_782_400), "20000229-000000");
        assert_eq!(at(1_794_095_999), "20261107-235959");
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("mudwright-reports-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    // req: ENG-DIAG-007
    #[test]
    fn two_reports_in_one_second_get_distinct_names() {
        let dir = scratch("names");
        let now = UNIX_EPOCH + Duration::from_secs(1_794_095_999);
        let (_, first) = create(&dir, Kind::Panic, now).unwrap();
        let (_, second) = create(&dir, Kind::Panic, now).unwrap();
        let (_, hang) = create(&dir, Kind::Hang, now).unwrap();
        let name = |p: &Path| p.file_name().unwrap().to_str().unwrap().to_owned();
        assert_eq!(name(&first), "20261107-235959-panic.txt");
        assert_eq!(name(&second), "20261107-235959-panic-2.txt");
        assert_eq!(name(&hang), "20261107-235959-hang.txt");
        fs::remove_dir_all(&dir).unwrap();
    }

    // req: ENG-DIAG-005
    #[test]
    fn each_newest_report_is_unseen_until_marked_seen() {
        let dir = scratch("seen");
        assert_eq!(unseen_report(&dir), None, "no folder");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("notes.txt"), b"").unwrap();
        assert_eq!(unseen_report(&dir), None, "no report");
        let start = UNIX_EPOCH + Duration::from_secs(1_794_000_000);
        let (file, panic) = create(&dir, Kind::Panic, start).unwrap();
        file.set_modified(start).unwrap();
        assert_eq!(unseen_report(&dir).as_deref(), Some(&*panic));
        mark_seen(&panic).unwrap();
        assert_eq!(unseen_report(&dir), None, "told once");
        // A newer report, of any kind, is told again; an older one alone isn't.
        let later = start + Duration::from_secs(60);
        let (file, hang) = create(&dir, Kind::Hang, later).unwrap();
        file.set_modified(later).unwrap();
        assert_eq!(unseen_report(&dir).as_deref(), Some(&*hang));
        mark_seen(&hang).unwrap();
        let earlier = start - Duration::from_secs(60);
        let (file, _) = create(&dir, Kind::Lost, earlier).unwrap();
        file.set_modified(earlier).unwrap();
        assert_eq!(unseen_report(&dir), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    // req: ENG-DIAG-005, ENG-DIAG-007
    #[test]
    fn reports_with_equal_file_times_are_ordered_by_the_counter_in_their_names() {
        let dir = scratch("equal-times");
        let now = UNIX_EPOCH + Duration::from_secs(1_794_000_000);
        let mut paths = Vec::new();
        for _ in 0..11 {
            let (file, path) = create(&dir, Kind::Panic, now).unwrap();
            file.set_modified(now).unwrap();
            paths.push(path);
        }
        assert_eq!(
            unseen_report(&dir).as_deref(),
            Some(&*paths[10]),
            "-11 is newest"
        );
        prune(&dir, 2);
        let left: Vec<PathBuf> = paths.iter().filter(|p| p.exists()).cloned().collect();
        assert_eq!(left, paths[9..], "-10 and -11 are kept");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pruning_keeps_the_newest_reports_with_their_dumps_and_other_files() {
        let dir = scratch("prune");
        let start = UNIX_EPOCH + Duration::from_secs(1_794_000_000);
        let mut paths = Vec::new();
        for i in 0..4 {
            let (file, path) = create(&dir, Kind::Crash, start + Duration::from_secs(i)).unwrap();
            file.set_modified(start + Duration::from_secs(i)).unwrap();
            fs::write(path.with_extension(DUMP_EXTENSION), b"MDMP").unwrap();
            paths.push(path);
        }
        fs::write(dir.join("seen"), b"").unwrap();
        prune(&dir, 2);
        let mut left: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "20261106-212002-crash.dmp",
                "20261106-212002-crash.txt",
                "20261106-212003-crash.dmp",
                "20261106-212003-crash.txt",
                "seen"
            ]
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
