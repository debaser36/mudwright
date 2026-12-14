//! The log sink: every `log` line goes to an in-memory buffer that a worker job writes to the
//! log file, to standard error, and to the ring buffer the crash report reads (ENG-CORE,
//! Logging).

pub mod filter;
mod ring;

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
        }
    }
}

#[derive(Default)]
struct Buffer {
    lines: VecDeque<String>,
    bytes: usize,
    dropped: u64,
}

impl Buffer {
    fn push(&mut self, line: String) {
        // The count of earlier dropped lines goes first, and only together with the line.
        let report = (self.dropped > 0).then(|| dropped_report(self.dropped));
        let needed = line.len() + report.as_ref().map_or(0, String::len);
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
    fn take(&mut self, n: usize) -> Vec<String> {
        let n = n.min(self.lines.len());
        let mut batch: Vec<String> = self.lines.drain(..n).collect();
        self.bytes -= batch.iter().map(String::len).sum::<usize>();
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

/// The log sink. It implements [`Log`]; [`install`] makes it the process's logger.
pub struct LogSink {
    filter: Filter,
    start: Instant,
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

    /// Formats a line and sends it to every sink.
    fn line(&self, level: Level, target: &str, message: &str) {
        let at = self.start.elapsed().as_secs_f64();
        let line = format!("{at:10.3} {level:<5} {target}: {message}\n");
        self.ring.push(&line);
        if let Some(stderr) = lock(&self.stderr).as_mut() {
            // Standard error may be closed; the other sinks still have the line.
            let _ = stderr.write_all(line.as_bytes());
        }
        let mut buffer = lock(&self.buffer);
        buffer.push(line);
        self.wait_if_held();
    }

    /// The ring buffer's lines, oldest first, read without waiting for any lock.
    pub fn ring_lines(&self) -> Vec<String> {
        self.ring.snapshot()
    }

    /// Writes the buffer to the file unless another thread holds the buffer or the file;
    /// returns whether it got through. The panic hook uses it, since it must never wait.
    pub fn try_flush(&self) -> bool {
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
                for line in &batch {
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
            let result = batch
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

    /// Writes what the buffer holds on the calling thread: at a clean exit and an exit on a
    /// fatal environment error, after the worker pool has stopped.
    pub fn flush(&self) {
        self.write_pending();
    }

    /// At a close request that ends Exit: waits up to `wait` for a running writer job, then
    /// writes what is left on the calling thread through a handle of its own. Only a batch
    /// that a writer still running holds can be lost.
    pub fn flush_after_close(&self, wait: Duration) {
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
        for line in rest {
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

fn dropped_report(dropped: u64) -> String {
    format!("{dropped} log lines dropped: the log buffer was full\n")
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
        for _ in 0..4 {
            buffer.push(big.clone());
        }
        buffer.push("a long line that doesn't fit\n".to_owned());
        // A short line would fit alone, but not with the report ahead of it: dropped too.
        let room = BUFFER_LIMIT - buffer.bytes;
        assert_eq!(room, 0);
        buffer.push("s\n".to_owned());
        assert_eq!(buffer.dropped, 2);
        buffer.take(1);
        buffer.push("after\n".to_owned());
        let tail: Vec<&String> = buffer.lines.iter().rev().take(2).collect();
        assert_eq!(tail[0], "after\n");
        assert_eq!(
            tail[1],
            &dropped_report(2),
            "the count, before the line it precedes"
        );
        assert_eq!(buffer.dropped, 0);
    }
}
