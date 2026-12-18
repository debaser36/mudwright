//! Bug report bundles (ENG-DIAG, Bug reports): one zip archive in the user data directory that
//! holds the logs, the crash reports, the player settings, the mod list, the last frames' timing
//! rows, and a save of the world. The caller gathers what lives above core (the settings file's
//! path, the mod list, the save) into a [`BundleRequest`]; [`write_bundle`] reads the rest and
//! writes the archive under a temporary name, so a failed write leaves no archive behind.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::crash::reports::{self, DUMP_EXTENSION};
use crate::logging::{LOG_BACKUP, LOG_FILE};
use crate::privacy::Redactor;

mod zip;

#[cfg(test)]
mod tests;

/// The bundles the user data directory keeps.
pub const KEEP: usize = 5;
/// The bytes of each log file a bundle holds: its end.
pub const LOG_TAIL: u64 = 8 * 1024 * 1024;

const PREFIX: &str = "bugreport-";
const EXTENSION: &str = ".zip";
/// The suffix of an archive still being written.
const PARTIAL: &str = ".part";

/// The world save a bundle holds, or why it holds none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BundleSave {
    /// A save written for the bundle: its file name inside the bundle's `save` folder, and its
    /// bytes.
    Save {
        /// The file name.
        name: String,
        /// The save file's bytes.
        bytes: Vec<u8>,
    },
    /// No save, and why, for the bundle's notes.
    Without(String),
}

/// What a bundle holds beyond the files core finds itself.
#[derive(Debug, Clone)]
pub struct BundleRequest {
    /// The folder of the log file and its backup.
    pub log_dir: PathBuf,
    /// The `crash-reports` folder.
    pub reports_dir: PathBuf,
    /// Whether the player opted in to minidumps, which may hold the OS user name.
    pub minidumps: bool,
    /// The player settings file, if the game has one.
    pub settings: Option<PathBuf>,
    /// The mod list with its load order, as text.
    pub mods: String,
    /// The last frames' timing rows in the capture format ([`crate::Timers::recent_capture`]).
    pub timing: String,
    /// The world save.
    pub save: BundleSave,
    /// Replaces the home directory in every text the bundle holds.
    pub redactor: Redactor,
    /// The bytes the disk takes before it is full: a test hook for ENG-DIAG-010.
    #[doc(hidden)]
    pub disk_space: Option<u64>,
}

impl BundleRequest {
    /// A request for the logs in `log_dir` and the reports in `reports_dir`, without minidumps,
    /// settings, mods, timing rows, or a save, redacting the home directory of the environment.
    pub fn new(log_dir: impl Into<PathBuf>, reports_dir: impl Into<PathBuf>) -> Self {
        Self {
            log_dir: log_dir.into(),
            reports_dir: reports_dir.into(),
            minidumps: false,
            settings: None,
            mods: String::new(),
            timing: String::new(),
            save: BundleSave::Without("no world is present".to_owned()),
            redactor: Redactor::from_env(),
            disk_space: None,
        }
    }
}

/// Why a bundle wasn't written; its text names the problem for the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleError {
    problem: String,
}

impl BundleError {
    fn new(e: &io::Error, dir: &Path, redactor: &Redactor) -> Self {
        let dir = dir.display().to_string();
        let dir = redactor.apply(&dir);
        let problem = match e.kind() {
            io::ErrorKind::StorageFull => format!("the disk holding {dir} is full"),
            io::ErrorKind::PermissionDenied => format!("{dir} can't be written to"),
            io::ErrorKind::ReadOnlyFilesystem => format!("{dir} is on a read-only drive"),
            _ => format!(
                "writing to {dir} failed: {}",
                redactor.apply(&e.to_string())
            ),
        };
        Self { problem }
    }

    /// The problem, without the leading "can't write the bug report".
    pub fn problem(&self) -> &str {
        &self.problem
    }
}

impl fmt::Display for BundleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "can't write the bug report: {}", self.problem)
    }
}

impl std::error::Error for BundleError {}

/// Writes a bundle into `dir`, named after `time` in UTC, and deletes all but the [`KEEP`]
/// newest; returns the bundle's path. A bundle that can't be written leaves no archive.
pub fn write_bundle(
    dir: &Path,
    request: &BundleRequest,
    time: SystemTime,
) -> Result<PathBuf, BundleError> {
    let fail = |e: io::Error| BundleError::new(&e, dir, &request.redactor);
    fs::create_dir_all(dir).map_err(fail)?;
    let stem = format!("{PREFIX}{}", reports::utc_stamp(time));
    let (path, partial, file) = create(dir, &stem).map_err(fail)?;
    let written = Limited {
        file: &file,
        left: request.disk_space,
    };
    let result = fill(BufWriter::new(written), request, time)
        .and_then(|()| file.sync_all())
        .and_then(|()| {
            drop(file);
            fs::rename(&partial, &path)
        });
    if let Err(e) = result {
        let _ = fs::remove_file(&partial);
        let error = fail(e);
        log::error!("{error}");
        return Err(error);
    }
    prune(dir, KEEP);
    log::info!("bug report written to {}", path.display());
    Ok(path)
}

/// Creates the partial archive of the first free name made of `stem` and a counter; returns
/// the final path, the partial one, and the partial file.
fn create(dir: &Path, stem: &str) -> io::Result<(PathBuf, PathBuf, File)> {
    for n in 1..1_000 {
        let name = match n {
            1 => format!("{stem}{EXTENSION}"),
            n => format!("{stem}-{n}{EXTENSION}"),
        };
        let path = dir.join(&name);
        if path.exists() {
            continue;
        }
        let partial = dir.join(format!("{name}{PARTIAL}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&partial)
        {
            Ok(file) => return Ok((path, partial, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other(
        "a thousand bug reports already have this name",
    ))
}

/// A file that fails with a full disk after `left` bytes, if set.
struct Limited<'a> {
    file: &'a File,
    left: Option<u64>,
}

impl Write for Limited<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let take = match &mut self.left {
            Some(0) => return Err(io::ErrorKind::StorageFull.into()),
            Some(left) => {
                let take = buf.len().min(usize::try_from(*left).unwrap_or(usize::MAX));
                *left -= take as u64;
                take
            }
            None => buf.len(),
        };
        self.file.write(&buf[..take])
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// Writes every entry of the bundle into `out`. Sources that can't be read become notes in
/// `bundle.txt`; only a failing output fails.
fn fill(out: impl Write, request: &BundleRequest, time: SystemTime) -> io::Result<()> {
    let redact = |text: &str| request.redactor.apply(text).into_owned();
    let mut zip = zip::ZipWriter::new(out, reports::utc_parts(time));
    let mut notes = vec![format!(
        "Bug report bundle, written {} UTC.",
        reports::utc_stamp(time)
    )];

    for name in [LOG_FILE, LOG_BACKUP] {
        match log_tail(&request.log_dir.join(name)) {
            Ok(text) => zip.add(&format!("logs/{name}"), redact(&text).as_bytes())?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => notes.push(format!("No {name}.")),
            Err(e) => notes.push(redact(&format!("Can't read {name}: {e}"))),
        }
    }

    let mut left_out = 0;
    for report in report_files(&request.reports_dir) {
        let Some(name) = report.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        match fs::read(&report) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                zip.add(&format!("crash-reports/{name}"), redact(&text).as_bytes())?;
            }
            Err(e) => notes.push(redact(&format!("Can't read {name}: {e}"))),
        }
        let dump = report.with_extension(DUMP_EXTENSION);
        let Some(dump_name) = dump.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        match (request.minidumps, fs::read(&dump)) {
            (true, Ok(bytes)) => zip.add(&format!("crash-reports/{dump_name}"), &bytes)?,
            (false, Ok(_)) => left_out += 1,
            (_, Err(e)) if e.kind() == io::ErrorKind::NotFound => {}
            (_, Err(e)) => notes.push(redact(&format!("Can't read {dump_name}: {e}"))),
        }
    }
    if left_out > 0 {
        notes.push(format!(
            "{left_out} minidumps left out: the player didn't opt in to them."
        ));
    }

    match &request.settings {
        Some(path) => {
            let name = path
                .file_name()
                .map_or("settings".into(), |n| n.to_string_lossy());
            match fs::read(path) {
                Ok(bytes) => {
                    let text = String::from_utf8_lossy(&bytes);
                    zip.add(&format!("settings/{name}"), redact(&text).as_bytes())?;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    notes.push(format!("No {name}: the player changed no setting."));
                }
                Err(e) => notes.push(redact(&format!("Can't read {name}: {e}"))),
            }
        }
        None => notes.push("No player settings file.".to_owned()),
    }

    zip.add("mods.txt", redact(&request.mods).as_bytes())?;
    zip.add("timing.csv", request.timing.as_bytes())?;
    match &request.save {
        BundleSave::Save { name, bytes } => zip.add(&format!("save/{name}"), bytes)?,
        BundleSave::Without(why) => notes.push(redact(&format!("No save: {why}."))),
    }

    let mut text = notes.join("\n");
    text.push('\n');
    zip.add("bundle.txt", text.as_bytes())?;
    zip.finish()?;
    Ok(())
}

/// The last [`LOG_TAIL`] bytes of a log file, from the first whole line on.
fn log_tail(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut bytes = Vec::new();
    if len > LOG_TAIL {
        file.seek(SeekFrom::Start(len - LOG_TAIL))?;
        file.take(LOG_TAIL).read_to_end(&mut bytes)?;
        let start = bytes.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
        bytes.drain(..start);
    } else {
        file.read_to_end(&mut bytes)?;
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The crash reports in `dir`, by name.
fn report_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| reports::is_report(p))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

/// The order of a bundle's name, `bugreport-YYYYMMDD-HHMMSS[-n].zip`: its time and counter.
fn bundle_order(name: &str) -> Option<(&str, u32)> {
    let stem = name.strip_prefix(PREFIX)?.strip_suffix(EXTENSION)?;
    let stamp = stem.get(..15)?;
    let ok = stamp.bytes().enumerate().all(|(i, b)| {
        if i == 8 {
            b == b'-'
        } else {
            b.is_ascii_digit()
        }
    });
    let n = match stem.get(15..)? {
        "" => 1,
        rest => rest.strip_prefix('-')?.parse().ok()?,
    };
    ok.then_some((stamp, n))
}

/// Deletes all but the `keep` newest bundles in `dir`; other files stay.
fn prune(dir: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut bundles: Vec<((String, u32), PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let (stamp, n) = bundle_order(&name)?;
            Some(((stamp.to_owned(), n), e.path()))
        })
        .collect();
    bundles.sort_unstable_by(|a, b| b.cmp(a));
    for (_, path) in bundles.into_iter().skip(keep) {
        let _ = fs::remove_file(path);
    }
}

/// The entries of a zip archive that [`write_bundle`] wrote, by name, uncompressed: a test hook
/// for reading bundles back.
#[doc(hidden)]
pub fn read_bundle(path: &Path) -> io::Result<Vec<(String, Vec<u8>)>> {
    zip::read(&fs::read(path)?)
}
