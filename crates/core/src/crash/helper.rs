//! The crash helper's mode (ENG-DIAG, Crash reports; ADR-0032): the game executable, started
//! by the game with the helper's environment, writes minidumps and reports for it and does
//! nothing else.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use minidumper::{LoopAction, MinidumpBinary, Server, ServerHandler};

use super::client::{
    MSG_CRASH, MSG_EXIT, MSG_PANIC, MSG_STALL, MSG_SUSPEND, REGION_ENV, REPORTS_ENV, SOCKET_ENV,
};
use super::hang::{SAMPLE_EVERY, Sample, Watch};
use super::region::Region;
use super::reports::{self, DUMP_EXTENSION, KEEP, Kind};
use crate::privacy::Redactor;

/// How long the helper waits for the game to connect before it exits.
const CONNECT_WAIT: Duration = Duration::from_secs(10);
/// How long the stall test hook keeps the helper from answering.
const STALL: Duration = Duration::from_secs(30);

/// Runs the crash helper if the process was started as one, and returns its exit code;
/// returns none otherwise. The game's `main` calls it first, before anything else.
pub fn run_helper_if_asked() -> Option<ExitCode> {
    let socket = std::env::var_os(SOCKET_ENV)?;
    let region = std::env::var_os(REGION_ENV)?;
    let reports = std::env::var_os(REPORTS_ENV)?;
    let ok = run(
        Path::new(&socket),
        Path::new(&region),
        PathBuf::from(reports),
    );
    let _ = fs::remove_file(&region);
    Some(if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

static SHUTDOWN: AtomicBool = AtomicBool::new(false);
static CONNECTED: AtomicBool = AtomicBool::new(false);

fn run(socket: &Path, region: &Path, dir: PathBuf) -> bool {
    // The game can't delete old reports after a crash, so the helper does it at start.
    reports::prune(&dir, KEEP);
    let Ok(mut server) = Server::with_name(super::client::socket(socket)) else {
        return false;
    };
    let _ = std::thread::Builder::new()
        .name("crash helper connect watch".to_owned())
        .spawn(|| {
            std::thread::sleep(CONNECT_WAIT);
            if !CONNECTED.load(Ordering::Acquire) {
                SHUTDOWN.store(true, Ordering::Release);
            }
        });
    let redactor = Redactor::from_env();
    if let Ok(mapping) = Region::open(region) {
        let (dir, redactor) = (dir.clone(), redactor.clone());
        let _ = std::thread::Builder::new()
            .name("crash helper hang watch".to_owned())
            .spawn(move || watch_hangs(&mapping, &dir, &redactor));
    }
    let helper = Helper {
        dir,
        region_path: region.to_path_buf(),
        region: Region::open(region).ok(),
        redactor,
        state: Mutex::default(),
    };
    server.run(Box::new(helper), &SHUTDOWN, None).is_ok()
}

/// What the suspend test hook added to both clocks, in nanoseconds.
static CLOCK_JUMP: AtomicU64 = AtomicU64::new(0);

/// Samples the frame signal until the helper shuts down, and writes a hang report with a
/// minidump when one is due (ENG-DIAG, Crash reports).
fn watch_hangs(region: &Region, dir: &Path, redactor: &Redactor) {
    let start = Instant::now();
    let mut watch = Watch::default();
    while !SHUTDOWN.load(Ordering::Acquire) {
        std::thread::sleep(SAMPLE_EVERY);
        let jump = Duration::from_nanos(CLOCK_JUMP.load(Ordering::Acquire));
        let wall = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let mono = start.elapsed() + jump;
        let sample = Sample {
            mono,
            wall: wall + jump,
            frames: region.frames(),
            paused: region.paused(),
            panicking: region.panicking(),
        };
        if !watch.sample(sample) {
            continue;
        }
        let (process, main_thread) = region.ids();
        // A breakpoint isn't a hang.
        if debugger_attached(process) {
            watch.restart(mono);
            continue;
        }
        write_hang(region, dir, redactor, process, main_thread);
    }
}

/// Writes a hang report and the minidump of the running game.
fn write_hang(region: &Region, dir: &Path, redactor: &Redactor, process: u32, main_thread: u32) {
    let Ok((mut report, path)) = reports::create(dir, Kind::Hang, SystemTime::now()) else {
        return;
    };
    let dump_path = path.with_extension(DUMP_EXTENSION);
    let dump = match File::create(&dump_path)
        .map_err(|e| e.to_string())
        .and_then(|mut file| dump_running(process, main_thread, &mut file))
    {
        Ok(()) => format!("Minidump: {}", file_name(&dump_path)),
        Err(e) => {
            let _ = fs::remove_file(&dump_path);
            format!("Minidump: none, it couldn't be written: {e}")
        }
    };
    let head = format!(
        "Hang: the main thread finished no frame for {} s; the game kept running.\n\
         Thread: main\n{dump}\n\nBacktrace: none in this report; the minidump holds the \
         stack of every thread.\n",
        super::hang::limit(region.panicking()).as_secs()
    );
    let _ = report.write_all(body(Some(region), redactor, &head).as_bytes());
}

/// The minidump of the game while it runs, blaming its main thread.
#[cfg(target_os = "linux")]
fn dump_running(process: u32, main_thread: u32, file: &mut File) -> Result<(), String> {
    let (Ok(process), Ok(thread)) = (i32::try_from(process), i32::try_from(main_thread)) else {
        return Err("the game's process ID is unknown".to_owned());
    };
    minidump_writer::minidump_writer::MinidumpWriterConfig::new(process, thread)
        .write(file)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(windows)]
fn dump_running(process: u32, main_thread: u32, file: &mut File) -> Result<(), String> {
    let context = minidump_writer::crash_context::CrashContext {
        exception_pointers: std::ptr::null(),
        exception_code: 0,
        process_id: process,
        thread_id: main_thread,
    };
    minidump_writer::minidump_writer::MinidumpWriter::dump_crash_context(&context, None, file)
        .map_err(|e| e.to_string())
}

#[cfg(not(any(target_os = "linux", windows)))]
fn dump_running(_: u32, _: u32, _: &mut File) -> Result<(), String> {
    Err("not supported on this OS".to_owned())
}

/// Whether a debugger is attached to the game.
#[cfg(target_os = "linux")]
fn debugger_attached(process: u32) -> bool {
    fs::read_to_string(format!("/proc/{process}/status"))
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find_map(|l| l.strip_prefix("TracerPid:"))
                .map(|pid| pid.trim() != "0")
        })
        .unwrap_or(false)
}

#[cfg(windows)]
fn debugger_attached(process: u32) -> bool {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, process: u32) -> *mut c_void;
        fn CheckRemoteDebuggerPresent(process: *mut c_void, present: *mut i32) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    const PROCESS_QUERY_INFORMATION: u32 = 0x0400;
    // SAFETY: the handle is checked before use and closed once; `present` is a live local.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_INFORMATION, 0, process);
        if handle.is_null() {
            return false;
        }
        let mut present = 0;
        let ok = CheckRemoteDebuggerPresent(handle, &raw mut present);
        CloseHandle(handle);
        ok != 0 && present != 0
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn debugger_attached(_: u32) -> bool {
    false
}

/// A report's text after its first lines: the sections and the last log lines, with the home
/// directory hidden.
fn body(region: Option<&Region>, redactor: &Redactor, head: &str) -> String {
    let mut out = head.to_owned();
    let (sections, lines) = region
        .map(|r| (r.sections(), r.lines()))
        .unwrap_or_default();
    for (name, text) in sections {
        let _ = writeln!(out, "\n{name}:\n{text}");
    }
    let _ = writeln!(out, "\nLast {} log lines:", lines.len());
    for line in lines {
        out.push_str(&line);
    }
    redactor.apply(&out).into_owned()
}

struct Helper {
    dir: PathBuf,
    region_path: PathBuf,
    region: Option<Region>,
    redactor: Redactor,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The signal or exception code and thread of a crash whose minidump is requested.
    crash: Option<(u32, u32)>,
    /// The name of the panic report whose minidump is requested.
    panic: Option<String>,
    /// The report waiting for the minidump being written, and its kind.
    pending: Option<(File, PathBuf)>,
    /// Whether the game said it exits cleanly.
    clean: bool,
    /// Whether this run already has a report, so its end isn't `lost`.
    reported: bool,
}

impl Helper {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn body(&self, head: &str) -> String {
        body(self.region.as_ref(), &self.redactor, head)
    }

    fn write_lost(&self) {
        let head = "Lost: the game ended without a clean exit and without a crash report, as \
                    when the system or a task manager ends it. There is no minidump.\n";
        if let Ok((mut file, _)) = reports::create(&self.dir, Kind::Lost, SystemTime::now()) {
            let _ = file.write_all(self.body(head).as_bytes());
        }
    }
}

impl ServerHandler for Helper {
    fn create_minidump_file(&self) -> Result<(File, PathBuf), std::io::Error> {
        let mut state = self.state();
        state.reported = true;
        if let Some(stem) = state.panic.take().filter(|s| !s.is_empty()) {
            // The panic hook wrote the report; the minidump takes its name.
            let path = self.dir.join(stem).with_extension(DUMP_EXTENSION);
            return Ok((File::create(&path)?, path));
        }
        let (report, path) = reports::create(&self.dir, Kind::Crash, SystemTime::now())?;
        let dump = path.with_extension(DUMP_EXTENSION);
        let file = File::create(&dump)?;
        state.pending = Some((report, path));
        Ok((file, dump))
    }

    fn on_minidump_created(&self, result: Result<MinidumpBinary, minidumper::Error>) -> LoopAction {
        let mut state = self.state();
        let dump = match result {
            Ok(mut dump) => {
                let _ = dump.file.flush();
                format!("Minidump: {}", file_name(&dump.path))
            }
            Err(e) => format!("Minidump: none, it couldn't be written: {e}"),
        };
        if let Some((mut report, _)) = state.pending.take() {
            let (code, thread) = state.crash.take().unwrap_or_default();
            let head = format!(
                "Crash: {}\nThread: {thread}\n{dump}\n\nBacktrace: none in this report; the \
                 minidump holds the stack of every thread.\n",
                describe(code)
            );
            let _ = report.write_all(self.body(&head).as_bytes());
        }
        LoopAction::Continue
    }

    fn on_message(&self, kind: u32, buffer: Vec<u8>) {
        let mut state = self.state();
        match kind {
            MSG_CRASH if buffer.len() == 8 => {
                let word = |i: usize| {
                    u32::from_le_bytes([buffer[i], buffer[i + 1], buffer[i + 2], buffer[i + 3]])
                };
                state.crash = Some((word(0), word(4)));
            }
            MSG_PANIC => {
                state.panic = Some(String::from_utf8_lossy(&buffer).into_owned());
                state.reported = true;
            }
            MSG_EXIT => state.clean = true,
            MSG_SUSPEND if buffer.len() == 8 => {
                let mut seconds = [0u8; 8];
                seconds.copy_from_slice(&buffer);
                let jump = Duration::from_secs(u64::from_le_bytes(seconds));
                let nanos = u64::try_from(jump.as_nanos()).unwrap_or(u64::MAX);
                CLOCK_JUMP.fetch_add(nanos, Ordering::AcqRel);
            }
            MSG_STALL => {
                // Long enough for any test; then the helper ends rather than outlive it.
                drop(state);
                std::thread::sleep(STALL);
                let _ = fs::remove_file(&self.region_path);
                std::process::exit(0);
            }
            _ => {}
        }
    }

    fn on_client_connected(&self, _num_clients: usize) -> LoopAction {
        CONNECTED.store(true, Ordering::Release);
        LoopAction::Continue
    }

    fn on_client_disconnected(&self, num_clients: usize) -> LoopAction {
        if num_clients > 0 {
            return LoopAction::Continue;
        }
        let state = self.state();
        if !state.clean && !state.reported {
            drop(state);
            self.write_lost();
        }
        LoopAction::Exit
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A signal or exception code with its name.
#[cfg(unix)]
fn describe(code: u32) -> String {
    let name = match code {
        4 => "SIGILL",
        5 => "SIGTRAP",
        6 => "SIGABRT",
        7 => "SIGBUS",
        8 => "SIGFPE",
        11 => "SIGSEGV",
        _ => "unknown",
    };
    format!("signal {code} ({name})")
}

#[cfg(windows)]
fn describe(code: u32) -> String {
    let name = match code {
        0xC000_0005 => "EXCEPTION_ACCESS_VIOLATION",
        0xC000_00FD => "EXCEPTION_STACK_OVERFLOW",
        0xC000_0094 => "EXCEPTION_INT_DIVIDE_BY_ZERO",
        0xC000_001D => "EXCEPTION_ILLEGAL_INSTRUCTION",
        0xC000_0374 => "STATUS_HEAP_CORRUPTION",
        0xC000_0409 => "STATUS_STACK_BUFFER_OVERRUN",
        0xC000_0017 => "STATUS_NO_MEMORY",
        0x8000_0003 => "EXCEPTION_BREAKPOINT",
        _ => "unknown",
    };
    format!("exception 0x{code:08X} ({name})")
}
