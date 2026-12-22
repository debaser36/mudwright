//! The log sink (ENG-CORE, Logging). Each test starts its own sink in its own directory, so
//! no global logger is installed.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use log::{Level, Log, Record};
use mudwright_core::logging::{
    BUFFER_LIMIT, COOK_LOG, ERROR_LIMIT, FILE_LIMIT, LOG_BACKUP, LOG_FILE,
};
use mudwright_core::{LogConfig, LogSink, WorkerPool};

/// A fresh directory for one test.
fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mudwright-log-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Standard error, captured.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Captured {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

fn config(dir: &Path, cook: bool, stderr: &Captured) -> LogConfig {
    LogConfig {
        dir: dir.to_path_buf(),
        cook,
        filter: None,
        stderr: Some(Box::new(stderr.clone())),
        home: None,
    }
}

fn info(sink: &LogSink, message: &str) {
    at(sink, Level::Info, message);
}

fn at(sink: &LogSink, level: Level, message: &str) {
    sink.log(
        &Record::builder()
            .level(level)
            .target("testgame")
            .args(format_args!("{message}"))
            .build(),
    );
}

fn read(path: PathBuf) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

// req: ENG-CORE-030
#[test]
fn the_previous_run_s_log_is_kept_as_one_backup() {
    let dir = dir("backup");
    for run in 1..=3 {
        let sink = LogSink::start(config(&dir, false, &Captured::default()));
        info(&sink, &format!("run {run} line"));
        sink.flush();
    }
    let log = read(dir.join(LOG_FILE));
    let backup = read(dir.join(LOG_BACKUP));
    assert!(
        log.contains("run 3 line") && !log.contains("run 2 line"),
        "{log}"
    );
    assert!(
        backup.contains("run 2 line") && !backup.contains("run 1 line"),
        "{backup}"
    );
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2, "no third log file");
}

// req: ENG-CORE-070
#[test]
fn cook_mode_logs_to_its_own_file_and_leaves_the_game_s_alone() {
    let dir = dir("cook");
    for run in 1..=2 {
        let sink = LogSink::start(config(&dir, false, &Captured::default()));
        info(&sink, &format!("game run {run}"));
        sink.flush();
    }
    let log = fs::read(dir.join(LOG_FILE)).unwrap();
    let backup = fs::read(dir.join(LOG_BACKUP)).unwrap();
    for cook in 1..=2 {
        let stderr = Captured::default();
        let sink = LogSink::start(config(&dir, true, &stderr));
        info(&sink, &format!("cook run {cook}"));
        sink.flush();
        assert!(stderr.text().contains(&format!("cook run {cook}")));
    }
    let cook_log = read(dir.join(COOK_LOG));
    assert!(
        cook_log.contains("cook run 2") && !cook_log.contains("cook run 1"),
        "replaced"
    );
    assert_eq!(fs::read(dir.join(LOG_FILE)).unwrap(), log);
    assert_eq!(fs::read(dir.join(LOG_BACKUP)).unwrap(), backup);
}

/// The lines numbered `line <n>` in the text, in order.
fn numbered(text: &str) -> Vec<u64> {
    text.lines()
        .filter_map(|l| {
            l.rsplit_once("line ")
                .and_then(|(_, n)| n.trim().parse().ok())
        })
        .collect()
}

// req: ENG-CORE-062
#[test]
fn a_stalled_writer_keeps_the_buffer_within_its_limit_and_reports_the_dropped() {
    let dir = dir("stalled");
    let sink = LogSink::start(LogConfig {
        stderr: None,
        ..config(&dir, false, &Captured::default())
    });
    let mut pool = WorkerPool::<()>::new();
    sink.stall_writer(true);
    info(&sink, "line 0");
    sink.submit_writer(&mut pool);
    // 1,000,000 lines of 100 bytes while the writer is blocked.
    let padding = "x".repeat(100 - "line 1000000".len() - 1);
    for i in 1..=1_000_000u64 {
        info(&sink, &format!("{padding} line {i}"));
        assert!(sink.buffered_bytes() <= BUFFER_LIMIT);
    }
    sink.stall_writer(false);
    pool.wait_for_results(1);
    pool.apply_results(&mut (), || true);

    let log = read(dir.join(LOG_FILE));
    let reports: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("log lines dropped"))
        .collect();
    assert_eq!(reports.len(), 1, "one report");
    let numbers = numbered(&log);
    assert!(
        numbers.windows(2).all(|w| w[0] + 1 == w[1]),
        "in logging order, with no gap"
    );
    let kept = numbers.len() as u64;
    let dropped: u64 = reports[0]
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(kept + dropped, 1_000_001);

    // With the writer free, a line logged in frame N is in the file two frames later.
    info(&sink, "line 2000000");
    sink.submit_writer(&mut pool); // end of frame N
    pool.wait_for_results(1); // the job finishes during frames N + 1 and N + 2
    assert!(read(dir.join(LOG_FILE)).contains("line 2000000"));
}

// req: ENG-CORE-053
#[test]
fn exits_leave_every_line_in_the_file_once() {
    // A clean exit, and an exit on a fatal environment error: the pool has stopped, and
    // the main thread writes the buffer.
    let dir = dir("exit");
    let sink = LogSink::start(config(&dir, false, &Captured::default()));
    for i in 0..10 {
        info(&sink, &format!("line {i}"));
    }
    sink.flush();
    assert_eq!(
        numbered(&read(dir.join(LOG_FILE))),
        (0..10).collect::<Vec<_>>()
    );

    // A close request during Exit with the log writer stalled past 100 ms.
    let dir = self::dir("close");
    let sink = LogSink::start(config(&dir, false, &Captured::default()));
    let mut pool = WorkerPool::<()>::new();
    sink.stall_writer(true);
    for i in 0..20 {
        info(&sink, &format!("line {i}"));
    }
    sink.submit_writer(&mut pool);
    sink.flush_after_close(Duration::from_millis(100));
    sink.stall_writer(false);
    drop(pool);
    let numbers = numbered(&read(dir.join(LOG_FILE)));
    let mut unique = numbers.clone();
    unique.dedup();
    assert_eq!(numbers, unique, "no line twice");
    assert!(
        numbers.ends_with(&[19]),
        "the line just before the close is in the file"
    );

    // A writer that stalls holding a batch past 100 ms: at most that batch is missing.
    let dir = self::dir("held-batch");
    let sink = LogSink::start(config(&dir, false, &Captured::default()));
    let mut pool = WorkerPool::<()>::new();
    sink.stall_writer_holding_batch(true);
    for i in 0..600 {
        info(&sink, &format!("line {i}"));
    }
    sink.submit_writer(&mut pool);
    sink.wait_until_batch_held();
    sink.flush_after_close(Duration::from_millis(100));
    // The process ends here; the held batch never reaches the file.
    let numbers = numbered(&read(dir.join(LOG_FILE)));
    let mut unique = numbers.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(numbers.len(), unique.len(), "no line twice");
    let missing: Vec<u64> = (0..600).filter(|i| !numbers.contains(i)).collect();
    assert!(
        !missing.is_empty() && missing.len() <= 256,
        "only the held batch is missing"
    );
    assert!(
        missing.windows(2).all(|w| w[0] + 1 == w[1]) && missing[0] == 0,
        "one batch, the first"
    );
    assert!(numbers.ends_with(&[599]));
    sink.stall_writer_holding_batch(false);
    drop(pool);
}

// req: ENG-CORE-059
#[test]
fn a_malformed_mudwright_log_warns_once_through_the_sink() {
    for (value, warnings) in [("loud", 1), ("warn,,render=trace", 1), ("", 0)] {
        let stderr = Captured::default();
        let sink = LogSink::start(LogConfig {
            filter: Some(value.to_owned()),
            ..config(&dir("filter"), false, &stderr)
        });
        let count = |lines: &str| lines.matches("MUDWRIGHT_LOG").count();
        assert_eq!(
            count(&stderr.text()),
            warnings,
            "`{value}` on standard error"
        );
        assert_eq!(
            count(&sink.ring_lines().concat()),
            warnings,
            "`{value}` in the ring"
        );
        // The defaults apply: info passes in every build.
        assert!(
            sink.enabled(
                &log::Metadata::builder()
                    .level(Level::Info)
                    .target("x")
                    .build()
            )
        );
    }
}

// req: ENG-CORE-046
#[test]
fn an_unwritable_log_file_leaves_standard_error_and_the_ring_buffer() {
    // The user data directory is a file, so the log file can't be opened.
    let dir = dir("unwritable");
    let blocked = dir.join("not-a-directory");
    fs::write(&blocked, b"").unwrap();
    let stderr = Captured::default();
    let sink = LogSink::start(config(&blocked, false, &stderr));
    info(&sink, "still logged");
    sink.flush();
    let text = stderr.text();
    assert_eq!(
        text.matches("can't write the log file").count(),
        1,
        "{text}"
    );
    assert!(text.contains("still logged"));
    assert!(sink.ring_lines().iter().any(|l| l.contains("still logged")));

    // Unwritable after start: one warning, the same sinks.
    let dir = self::dir("broken");
    let stderr = Captured::default();
    let sink = LogSink::start(config(&dir, false, &stderr));
    info(&sink, "before");
    sink.flush();
    sink.break_file();
    for i in 0..3 {
        info(&sink, &format!("after {i}"));
        sink.flush();
    }
    let text = stderr.text();
    assert_eq!(
        text.matches("can't write the log file").count(),
        1,
        "{text}"
    );
    assert!(text.contains("after 2"));
    assert!(sink.ring_lines().iter().any(|l| l.contains("after 2")));
}

#[test]
fn the_audio_callback_s_queue_drops_and_counts_beyond_its_limit() {
    let dir = dir("audio");
    let sink = LogSink::start(config(&dir, false, &Captured::default()));
    let audio = sink.audio_logger();
    let queued = (0..1_100)
        .filter(|i| audio.log(format!("audio {i}")))
        .count();
    assert_eq!(queued, 1_024);
    sink.drain_audio(); // step 1
    let mut pool = WorkerPool::<()>::new();
    sink.submit_writer(&mut pool);
    pool.wait_for_results(1);
    let log = read(dir.join(LOG_FILE));
    assert!(log.contains("audio 1023") && !log.contains("audio 1024"));
    assert!(log.contains("76 log lines dropped"), "{log}");
}

// The Accept's debug command logs through the same sink for 5 minutes; the limits count bytes,
// not time or callers, so writing past both limits here checks what that run would.
// req: ENG-DIAG-019
#[test]
fn a_log_file_keeps_only_errors_past_64_mb_and_grows_to_at_most_80_mb() {
    let dir = dir("limit");
    let sink = LogSink::start(LogConfig {
        stderr: None,
        ..config(&dir, false, &Captured::default())
    });
    // 1 KB lines, each with a counter so none repeats: 100 MB of info lines, then 20 MB of
    // errors, more than either limit takes. Flushing as the frames' writer jobs would keeps
    // the buffer from dropping lines.
    let line = |kind: &str, i: u64| {
        let head = format!("{kind} {i:08} ");
        format!("{head}{}", "x".repeat(1_000 - head.len()))
    };
    for i in 0..100_000 {
        info(&sink, &line("info", i));
        if i % 1_000 == 999 {
            sink.flush();
        }
    }
    for i in 0..20_000 {
        at(&sink, Level::Error, &line("error", i));
        if i % 1_000 == 999 {
            sink.flush();
        }
    }
    sink.flush();
    let path = dir.join(LOG_FILE);
    let size = fs::metadata(&path).unwrap().len();
    assert!(size <= ERROR_LIMIT, "{size} bytes");
    assert!(
        size > ERROR_LIMIT - 2_000,
        "errors fill the last 16 MB: {size} bytes"
    );
    let log = read(path);
    let notice = log.find("the log file reached 64 MB").unwrap();
    // What precedes the notice's line fills the first limit; the line itself may pass it.
    let filled = log[..notice].rfind('\n').unwrap() as u64 + 1;
    assert!(
        (FILE_LIMIT - 2_000..=FILE_LIMIT).contains(&filled),
        "{filled} bytes"
    );
    assert_eq!(log.matches("the log file reached 64 MB").count(), 1);
    let after = &log[notice..];
    assert!(
        !after.contains(" info "),
        "no info line after the 64 MB line"
    );
    assert!(after.contains(" error 00000000 "));
    assert!(log.lines().last().unwrap().contains(" ERROR "));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_repeated_line_is_written_once_with_its_count() {
    let dir = dir("repeat");
    let stderr = Captured::default();
    let sink = LogSink::start(config(&dir, false, &stderr));
    for _ in 0..5 {
        info(&sink, "the same line");
    }
    at(&sink, Level::Warn, "the same line");
    info(&sink, "the last line");
    info(&sink, "the last line");
    sink.flush();
    let log = read(dir.join(LOG_FILE));
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 5, "{log}");
    assert!(lines[0].ends_with("testgame: the same line"));
    assert!(lines[1].ends_with("the line above repeated 4 more times"));
    assert!(lines[2].contains("WARN") && lines[2].ends_with("the same line"));
    assert!(lines[3].ends_with("the last line"));
    assert!(lines[4].ends_with("the line above repeated 1 more times"));
    let thread = std::thread::current();
    let name = thread.name().unwrap();
    assert!(
        lines[0].contains(&format!(" INFO  {name} testgame: ")),
        "{}",
        lines[0]
    );
    assert_eq!(
        stderr.text().lines().count(),
        5,
        "standard error folds them too"
    );
}
