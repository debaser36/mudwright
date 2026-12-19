//! The log sink: every `log` line goes to an in-memory buffer that a worker job writes to the
//! log file, to standard error, and to the ring buffer the crash report reads (ENG-CORE,
//! Logging), with ENG-DIAG's line format, repeat folding, size limits, and home directory
//! redaction (ENG-DIAG, Logging; Crash reports).

pub mod filter;
mod ring;

use std::borrow::Cow;
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use log::{Level, Log, Metadata, Record};

pub use filter::{ENGINE_CRATES, Filter};

use crate::jobs::{JobClass, WorkerPool};
use crate::privacy::{self, Redactor};
use ring::Ring;

/// The most bytes the buffer holds; lines beyond it are dropped and counted (ENG-CORE-062).
pub const BUFFER_LIMIT: usize = 4 * 1024 * 1024;
/// The log lines the ring buffer keeps for the crash report (ENG-ARCH, Error handling and
/// panics).
pub const RING_LINES: usize = 200;
/// The most messages the audio callback's queue holds.
pub const AUDIO_QUEUE: usize = 1_024;
/// The lines the writer takes out of the buffer at a time.
const BATCH_LINES: usize = 256;
/// The size at which a log file stops taking lines other than errors (ENG-DIAG-019).
pub const FILE_LIMIT: u64 = 64_000_000;
/// The size past which a log file takes no more lines, errors included (ENG-DIAG-019).
pub const ERROR_LIMIT: u64 = 80_000_000;

/// The game's log file, in the user data directory.
pub const LOG_FILE: &str = "log.txt";
/// The previous run's log file.
pub const LOG_BACKUP: &str = "log.previous.txt";
/// Cook mode's log file.
pub const COOK_LOG: &str = "cook.log";

/// How the sink starts.
pub struct LogConfig {
    /// The user data directory, which holds the log files.
    pub dir: PathBuf,
    /// Cook mode: log to `cook.log` and leave the game's log file and backup alone.
    pub cook: bool,
    /// The value of `MUDWRIGHT_LOG`.
    pub filter: Option<String>,
    /// Standard error, where one is attached; tests pass their own writer.
    pub stderr: Option<Box<dyn Write + Send>>,
    /// The player's home directory, replaced in every line (ENG-DIAG-004).
    pub home: Option<PathBuf>,
}

impl LogConfig {
    /// The configuration of a game start: the environment's `MUDWRIGHT_LOG` and the
    /// process's standard error.
    pub fn new(dir: impl Into<PathBuf>, cook: bool) -> Self {
        Self {
            dir: dir.into(),
            cook,
            filter: std::env::var("MUDWRIGHT_LOG").ok(),
            stderr: Some(Box::new(io::stderr())),
            home: privacy::home_from_env(),
        }
    }
}

/// The errors and warnings logged since the sink started, repeats included: what a
/// development build's badge shows (ENG-DIAG, Errors while playing).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LogCounts {
    /// Lines logged at the error level.
    pub errors: u64,
    /// Lines logged at the warning level.
    pub warnings: u64,
}

/// A formatted line and its level, which the file's size limit reads.
struct Line {
    level: Level,
    text: String,
}

impl Line {
    fn len(&self) -> usize {
        self.text.len()
    }
}

#[derive(Default)]
struct Buffer {
    lines: VecDeque<Line>,
    bytes: usize,
    dropped: u64,
}

impl Buffer {
    fn push(&mut self, line: Line) {
        // The count of earlier dropped lines goes first, and only together with the line.
        let report = (self.dropped > 0).then(|| dropped_report(self.dropped));
        let needed = line.len() + report.as_ref().map_or(0, Line::len);
        if self.bytes + needed > BUFFER_LIMIT {
            self.dropped += 1;
            return;
        }
        if let Some(report) = report {
            self.dropped = 0;
            self.bytes += report.len();
            self.lines.push_back(report);
        }
        self.bytes += line.len();
        self.lines.push_back(line);
    }

    /// Takes up to `n` lines. Once the buffer is empty, the count of lines dropped since the
    /// last report follows them, so it lands where they would have been.
    fn take(&mut self, n: usize) -> Vec<Line> {
        let n = n.min(self.lines.len());
        let mut batch: Vec<Line> = self.lines.drain(..n).collect();
        self.bytes -= batch.iter().map(Line::len).sum::<usize>();
        if self.lines.is_empty() && self.dropped > 0 {
            batch.push(dropped_report(std::mem::take(&mut self.dropped)));
        }
        batch
    }
}

/// The file the writer appends to, or none once it failed.
struct FileState {
    path: PathBuf,
    file: Option<File>,
}

/// The last line logged and how often it repeated since, not yet written.
#[derive(Default)]
struct Repeat {
    last: Option<(Level, String, String)>,
    count: u64,
}

impl Repeat {
    /// Counts the line if it repeats the last one's level, target, and text.
    fn counts(&mut self, level: Level, target: &str, message: &str) -> bool {
        let same = self
            .last
            .as_ref()
            .is_some_and(|(l, t, m)| *l == level && t == target && m == message);
        if same {
            self.count += 1;
        }
        same
    }

    /// The line that reports the repeats counted so far, if any, which resets the count.
    fn report(&mut self, sink: &LogSink) -> Option<Line> {
        let (level, target, _) = self.last.as_ref()?;
        let count = std::mem::take(&mut self.count);
        (count > 0).then(|| Line {
            level: *level,
            text: sink.format(
                *level,
                target,
                &format!("the line above repeated {count} more times"),
            ),
        })
    }
}

/// The log sink. It implements [`Log`]; [`install`] makes it the process's logger.
pub struct LogSink {
    filter: Filter,
    start: Instant,
    redactor: Redactor,
    repeat: Mutex<Repeat>,
    buffer: Mutex<Buffer>,
    ring: Ring,
    /// A test hook: the next log call waits inside, holding the buffer.
    hold: (Mutex<HoldState>, Condvar),
    stderr: Mutex<Option<Box<dyn Write + Send>>>,
    file: Mutex<FileState>,
    /// Whether a writer job is queued or running.
    writing: Mutex<bool>,
    written: Condvar,
    stalled: (Mutex<Stall>, Condvar),
    audio_tx: SyncSender<String>,
    audio_rx: Mutex<Receiver<String>>,
    audio_dropped: Arc<AtomicU64>,
    file_failed: AtomicBool,
    /// The bytes written to the log file, which its size limits read.
    file_bytes: AtomicU64,
    /// Whether the file reached [`FILE_LIMIT`] and takes only errors.
    errors_only: AtomicBool,
    errors: AtomicU64,
    warnings: AtomicU64,
}

/// Locks a mutex whose holder can only have panicked by aborting the process.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl LogSink {
    /// Starts the sink: parses the filter and opens the log file, keeping the previous one as
    /// the backup, or in cook mode replaces `cook.log`. If the file can't be opened, logging
    /// continues to standard error and the ring buffer, with one warning.
    pub fn start(config: LogConfig) -> Arc<Self> {
        let (filter, filter_warning) = Filter::parse(config.filter.as_deref());
        let (audio_tx, audio_rx) = mpsc::sync_channel(AUDIO_QUEUE);
        let path = config
            .dir
            .join(if config.cook { COOK_LOG } else { LOG_FILE });
        let (file, open_error) = match open_log(&config.dir, &path, config.cook) {
            Ok(file) => (Some(file), None),
            Err(e) => (None, Some(e)),
        };
        let sink = Arc::new(Self {
            filter,
            start: Instant::now(),
            redactor: Redactor::new(config.home.as_deref()),
            repeat: Mutex::default(),
            buffer: Mutex::default(),
            ring: Ring::new(RING_LINES),
            hold: (Mutex::default(), Condvar::new()),
            stderr: Mutex::new(config.stderr),
            file: Mutex::new(FileState {
                path: path.clone(),
                file,
            }),
            writing: Mutex::new(false),
            written: Condvar::new(),
            stalled: (Mutex::default(), Condvar::new()),
            audio_tx,
            audio_rx: Mutex::new(audio_rx),
            audio_dropped: Arc::default(),
            file_failed: AtomicBool::new(open_error.is_some()),
            file_bytes: AtomicU64::new(0),
            errors_only: AtomicBool::new(false),
            errors: AtomicU64::new(0),
            warnings: AtomicU64::new(0),
        });
        if let Some(e) = open_error {
            sink.warn_file(&path, &e);
        }
        if let Some(warning) = filter_warning {
            sink.line(Level::Warn, "mudwright_core::logging", &warning);
        }
        sink
    }

    fn warn_file(&self, path: &Path, e: &io::Error) {
        let message = format!(
            "can't write the log file {}: {e}; logging continues to standard error only",
            path.display()
        );
        self.line(Level::Warn, "mudwright_core::logging", &message);
    }

    /// The replacer of the player's home directory that every line goes through.
    pub fn redactor(&self) -> &Redactor {
        &self.redactor
    }

    /// A line: the time since start, the level, the thread, the target, and the message.
    fn format(&self, level: Level, target: &str, message: &str) -> String {
        let at = self.start.elapsed().as_secs_f64();
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("unnamed");
        format!("{at:10.3} {level:<5} {name} {target}: {message}\n")
    }

    /// Formats a line and sends it to every sink, unless it repeats the last line, which
    /// counts it instead; a different line first sends the count. A held log call
    /// ([`LogSink::hold_next_log_call`]) waits holding the buffer.
    fn line(&self, level: Level, target: &str, message: &str) {
        match level {
            Level::Error => self.errors.fetch_add(1, Ordering::Relaxed),
            Level::Warn => self.warnings.fetch_add(1, Ordering::Relaxed),
            _ => 0,
        };
        let message = self.redactor.apply(message);
        let mut repeat = lock(&self.repeat);
        if repeat.counts(level, target, &message) {
            return;
        }
        if let Some(report) = repeat.report(self) {
            drop(self.send(report));
        }
        let line = Line {
            level,
            text: self.format(level, target, &message),
        };
        repeat.last = Some((level, target.to_owned(), message.into_owned()));
        let _buffer = self.send(line);
        self.wait_if_held();
    }

    /// Sends a line to every sink; returns the buffer, still held.
    fn send(&self, line: Line) -> MutexGuard<'_, Buffer> {
        self.ring.push(&line.text);
        if let Some(stderr) = lock(&self.stderr).as_mut() {
            // Standard error may be closed; the other sinks still have the line.
            let _ = stderr.write_all(line.text.as_bytes());
        }
        let mut buffer = lock(&self.buffer);
        buffer.push(line);
        buffer
    }

    /// Sends the count of repeats not yet written: at a flush.
    fn send_repeats(&self) {
        let mut repeat = lock(&self.repeat);
        if let Some(report) = repeat.report(self) {
            drop(self.send(report));
        }
    }

    /// The lines of a batch that the log file takes under its size limits: every line up
    /// to [`FILE_LIMIT`], then one line saying so, then errors up to [`ERROR_LIMIT`].
    fn admit<'a>(&self, batch: &'a [Line]) -> Vec<Cow<'a, str>> {
        let mut bytes = self.file_bytes.load(Ordering::Relaxed);
        let mut errors_only = self.errors_only.load(Ordering::Relaxed);
        let mut out = Vec::with_capacity(batch.len());
        for line in batch {
            let len = line.len() as u64;
            if !errors_only {
                if bytes + len <= FILE_LIMIT {
                    bytes += len;
                    out.push(Cow::Borrowed(line.text.as_str()));
                    continue;
                }
                errors_only = true;
                let notice = self.format(
                    Level::Warn,
                    "mudwright_core::logging",
                    "the log file reached 64 MB; from here on it keeps only errors, up to 16 MB more",
                );
                bytes += notice.len() as u64;
                out.push(Cow::Owned(notice));
            }
            if line.level == Level::Error && bytes + len <= ERROR_LIMIT {
                bytes += len;
                out.push(Cow::Borrowed(line.text.as_str()));
            }
        }
        self.file_bytes.store(bytes, Ordering::Relaxed);
        self.errors_only.store(errors_only, Ordering::Relaxed);
        out
    }

    /// Copies the ring buffer into the crash helper's shared memory.
    pub(crate) fn mirror_ring(&self, region: &crate::crash::Region) {
        self.ring.mirror_all(region);
    }

    /// The errors and warnings logged since start, repeats included, read without waiting.
    pub fn counts(&self) -> LogCounts {
        LogCounts {
            errors: self.errors.load(Ordering::Relaxed),
            warnings: self.warnings.load(Ordering::Relaxed),
        }
    }

    /// The ring buffer's lines, oldest first, read without waiting for any lock.
    pub fn ring_lines(&self) -> Vec<String> {
        self.ring.snapshot()
    }

    /// Writes the buffer to the file unless another thread holds the buffer or the file;
    /// returns whether it got through. The panic hook uses it, since it must never wait.
    pub fn try_flush(&self) -> bool {
        if let Ok(mut repeat) = self.repeat.try_lock()
            && let Some(report) = repeat.report(self)
        {
            self.ring.push(&report.text);
            if let Ok(mut buffer) = self.buffer.try_lock() {
                buffer.push(report);
            }
        }
        loop {
            let Ok(mut buffer) = self.buffer.try_lock() else {
                return false;
            };
            let batch = buffer.take(BATCH_LINES);
            drop(buffer);
            if batch.is_empty() {
                return true;
            }
            let Ok(mut file) = self.file.try_lock() else {
                return false;
            };
            if let Some(handle) = file.file.as_mut() {
                for line in self.admit(&batch) {
                    // The process is ending; a failed write has nobody left to tell.
                    let _ = handle.write_all(line.as_bytes());
                }
            }
        }
    }

    /// Makes the next log call wait inside, holding the buffer, until
    /// [`LogSink::release_log_call`]: a test hook for ENG-CORE-060.
    #[doc(hidden)]
    pub fn hold_next_log_call(&self) {
        let (state, _) = &self.hold;
        lock(state).armed = true;
    }

    /// Blocks until a log call is held by [`LogSink::hold_next_log_call`].
    #[doc(hidden)]
    pub fn wait_until_held(&self) {
        let (state, cv) = &self.hold;
        let mut s = lock(state);
        while !s.holding {
            s = cv.wait(s).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Lets the held log call finish.
    #[doc(hidden)]
    pub fn release_log_call(&self) {
        let (state, cv) = &self.hold;
        lock(state).armed = false;
        cv.notify_all();
    }

    fn wait_if_held(&self) {
        let (state, cv) = &self.hold;
        let mut s = lock(state);
        if !s.armed {
            return;
        }
        s.holding = true;
        cv.notify_all();
        while s.armed {
            s = cv.wait(s).unwrap_or_else(PoisonError::into_inner);
        }
        s.holding = false;
    }

    /// The bytes waiting in the buffer for the writer.
    pub fn buffered_bytes(&self) -> usize {
        lock(&self.buffer).bytes
    }

    /// A sender for the audio callback, which must never wait: a message sent while the
    /// queue holds [`AUDIO_QUEUE`] messages is dropped and counted.
    pub fn audio_logger(&self) -> AudioLog {
        AudioLog {
            tx: self.audio_tx.clone(),
            dropped: Arc::clone(&self.audio_dropped),
        }
    }

    /// Logs the audio callback's queued messages; the main thread calls it in step 1.
    pub fn drain_audio(&self) {
        let messages: Vec<String> = lock(&self.audio_rx).try_iter().collect();
        for message in messages {
            self.line(Level::Info, "mudwright_audio::callback", &message);
        }
    }

    /// Submits the log-writer job if the buffer isn't empty and none is queued or running;
    /// the main thread calls it at the end of step 7 of every frame.
    pub fn submit_writer<C>(self: &Arc<Self>, pool: &mut WorkerPool<C>) {
        let dropped = self.audio_dropped.swap(0, Ordering::Relaxed);
        if dropped > 0 {
            lock(&self.buffer).dropped += dropped;
        }
        if lock(&self.buffer).lines.is_empty() {
            return;
        }
        {
            let mut writing = lock(&self.writing);
            if *writing {
                return;
            }
            *writing = true;
        }
        let sink = Arc::clone(self);
        pool.submit(
            JobClass::LogWriter,
            move || {
                sink.wait_while_stalled();
                sink.write_pending();
                *lock(&sink.writing) = false;
                sink.written.notify_all();
            },
            |(), _| {},
        );
    }

    /// Writes the buffer to the file in batches until it is empty. If the file can't be
    /// written, logs one warning and keeps logging to standard error and the ring buffer.
    pub fn write_pending(&self) {
        loop {
            let batch = lock(&self.buffer).take(BATCH_LINES);
            if batch.is_empty() {
                return;
            }
            self.hold_batch_if_stalled();
            let mut file = lock(&self.file);
            let Some(handle) = file.file.as_mut() else {
                continue;
            };
            let result = self
                .admit(&batch)
                .iter()
                .try_for_each(|line| handle.write_all(line.as_bytes()));
            if let Err(e) = result {
                file.file = None;
                let path = file.path.clone();
                drop(file);
                if !self.file_failed.swap(true, Ordering::Relaxed) {
                    self.warn_file(&path, &e);
                }
            }
        }
    }

    /// Writes what the buffer holds on the calling thread, after the count of repeats not
    /// yet written: at a clean exit and an exit on a fatal environment error, after the worker
    /// pool has stopped.
    pub fn flush(&self) {
        self.send_repeats();
        self.write_pending();
    }

    /// At a close request that ends Exit: waits up to `wait` for a running writer job, then
    /// writes what is left on the calling thread through a handle of its own. Only a batch
    /// that a writer still running holds can be lost.
    pub fn flush_after_close(&self, wait: Duration) {
        self.send_repeats();
        let writing = lock(&self.writing);
        let (writing, _) = self
            .written
            .wait_timeout_while(writing, wait, |w| *w)
            .unwrap_or_else(PoisonError::into_inner);
        if !*writing {
            drop(writing);
            self.write_pending();
            return;
        }
        drop(writing);
        let path = lock(&self.file).path.clone();
        let Ok(mut handle) = OpenOptions::new().append(true).open(path) else {
            return;
        };
        let rest = {
            let mut buffer = lock(&self.buffer);
            let n = buffer.lines.len();
            buffer.take(n)
        };
        for line in self.admit(&rest) {
            // The process is ending; nothing is left to report a failure to.
            let _ = handle.write_all(line.as_bytes());
        }
    }

    /// Stalls or releases the writer job before it takes a batch: a test hook for
    /// ENG-CORE-053 and ENG-CORE-062.
    #[doc(hidden)]
    pub fn stall_writer(&self, stalled: bool) {
        let (flag, cv) = &self.stalled;
        lock(flag).before = stalled;
        cv.notify_all();
    }

    /// Stalls or releases the writer job while it holds a batch it took out of the buffer,
    /// as a stalled disk does: a test hook for ENG-CORE-053.
    #[doc(hidden)]
    pub fn stall_writer_holding_batch(&self, stalled: bool) {
        let (flag, cv) = &self.stalled;
        lock(flag).holding = stalled;
        cv.notify_all();
    }

    /// Blocks until the writer job holds a batch under [`LogSink::stall_writer_holding_batch`].
    #[doc(hidden)]
    pub fn wait_until_batch_held(&self) {
        let (flag, cv) = &self.stalled;
        let mut s = lock(flag);
        while !s.held {
            s = cv.wait(s).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Makes the log file unwritable from now on: a test hook for ENG-CORE-046.
    #[doc(hidden)]
    pub fn break_file(&self) {
        let mut file = lock(&self.file);
        if file.file.is_some() {
            // A read-only handle fails every write, as a full or vanished disk does.
            file.file = File::open(&file.path).ok();
        }
    }

    fn wait_while_stalled(&self) {
        let (flag, cv) = &self.stalled;
        let mut s = lock(flag);
        while s.before {
            s = cv.wait(s).unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn hold_batch_if_stalled(&self) {
        let (flag, cv) = &self.stalled;
        let mut s = lock(flag);
        if !s.holding {
            return;
        }
        s.held = true;
        cv.notify_all();
        while s.holding {
            s = cv.wait(s).unwrap_or_else(PoisonError::into_inner);
        }
        s.held = false;
    }
}

impl Log for LogSink {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        self.filter.enabled(metadata.target(), metadata.level())
    }

    fn log(&self, record: &Record<'_>) {
        if self.enabled(record.metadata()) {
            self.line(record.level(), record.target(), &record.args().to_string());
        }
    }

    // The same as the inherent `flush`: with the `log` crate's `std` feature, which another
    // crate may turn on, `flush()` on an `Arc<LogSink>` resolves to this method.
    fn flush(&self) {
        LogSink::flush(self);
    }
}

/// The audio callback's way to log: never waits.
#[derive(Clone)]
pub struct AudioLog {
    dropped: Arc<AtomicU64>,
    tx: SyncSender<String>,
}

impl AudioLog {
    /// Queues a message; drops it when the queue is full. Returns whether it was queued.
    pub fn log(&self, message: impl Into<String>) -> bool {
        match self.tx.try_send(message.into()) {
            Ok(()) => true,
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                false
            }
        }
    }
}

/// Opens the log file for appending after replacing it: the game's file keeps the previous
/// one as its backup; cook mode's file is replaced without one.
fn open_log(dir: &Path, path: &Path, cook: bool) -> io::Result<File> {
    fs::create_dir_all(dir)?;
    if !cook && path.exists() {
        fs::rename(path, dir.join(LOG_BACKUP))?;
    }
    File::create(path)?;
    OpenOptions::new().append(true).open(path)
}

/// Makes the sink the process's logger.
///
/// # Panics
///
/// If a logger is already installed.
pub fn install(sink: Arc<LogSink>) {
    let max = sink.filter.max_level();
    // The logger lives as long as the process.
    if let Err(e) = log::set_logger(Box::leak(Box::new(Installed(sink)))) {
        panic!("a logger is already installed: {e}");
    }
    log::set_max_level(max);
}

struct Installed(Arc<LogSink>);

impl Log for Installed {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        self.0.enabled(metadata)
    }

    fn log(&self, record: &Record<'_>) {
        self.0.log(record);
    }

    fn flush(&self) {}
}

fn dropped_report(dropped: u64) -> Line {
    Line {
        level: Level::Warn,
        text: format!("{dropped} log lines dropped: the log buffer was full\n"),
    }
}

#[derive(Default)]
struct HoldState {
    armed: bool,
    holding: bool,
}

/// The writer's test-hook stalls.
#[derive(Default)]
struct Stall {
    before: bool,
    holding: bool,
    held: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    // req: ENG-CORE-062
    #[test]
    fn the_dropped_count_survives_lines_of_mixed_size_at_the_limit() {
        let mut buffer = Buffer::default();
        let big = "x".repeat(BUFFER_LIMIT / 4);
        let line = |text: &str| Line {
            level: Level::Info,
            text: text.to_owned(),
        };
        for _ in 0..4 {
            buffer.push(line(&big));
        }
        buffer.push(line("a long line that doesn't fit\n"));
        // A short line would fit alone, but not with the report ahead of it: dropped too.
        let room = BUFFER_LIMIT - buffer.bytes;
        assert_eq!(room, 0);
        buffer.push(line("s\n"));
        assert_eq!(buffer.dropped, 2);
        buffer.take(1);
        buffer.push(line("after\n"));
        let tail: Vec<&str> = buffer
            .lines
            .iter()
            .rev()
            .take(2)
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(tail[0], "after\n");
        assert_eq!(
            tail[1],
            dropped_report(2).text,
            "the count, before the line it precedes"
        );
        assert_eq!(buffer.dropped, 0);
    }

    // req: ENG-DIAG-018
    #[test]
    fn the_counts_hold_every_error_and_warning_since_start_repeats_included() {
        let dir = std::env::temp_dir().join(format!("mudwright-log-counts-{}", std::process::id()));
        let sink = LogSink::start(LogConfig {
            dir: dir.clone(),
            cook: false,
            filter: None,
            stderr: None,
            home: None,
        });
        assert_eq!(sink.counts(), LogCounts::default());
        for i in 0..20 {
            sink.line(
                Level::Error,
                "mudwright_content",
                &format!("entry {i} is invalid"),
            );
        }
        // Repeats are written once with a count, but each still counts.
        for _ in 0..3 {
            sink.line(Level::Warn, "mudwright_content", "a repeated warning");
        }
        sink.line(Level::Info, "mudwright_content", "not counted");
        assert_eq!(
            sink.counts(),
            LogCounts {
                errors: 20,
                warnings: 3
            }
        );
        sink.flush();
        let _ = fs::remove_dir_all(dir);
    }
}
