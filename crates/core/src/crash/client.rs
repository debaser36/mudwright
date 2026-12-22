//! The game's side of the crash helper (ENG-DIAG, Crash reports; ADR-0032): it starts the
//! helper, catches crashes that are not panics and asks the helper for their minidump, and
//! asks it for a panic's minidump from the panic hook.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use crash_handler::{CrashContext, CrashEventResult, CrashHandler};
use minidumper::{Client, SocketName};

use super::region::Region;
use crate::logging::LogSink;

/// The environment variables that start the game executable in the helper mode, with the
/// socket's name, the shared memory's path, and the report folder.
pub(super) const SOCKET_ENV: &str = "MUDWRIGHT_CRASH_HELPER";
pub(super) const REGION_ENV: &str = "MUDWRIGHT_CRASH_REGION";
pub(super) const REPORTS_ENV: &str = "MUDWRIGHT_CRASH_REPORTS";

/// Message kinds from the game to the helper.
pub(super) const MSG_CRASH: u32 = 1;
pub(super) const MSG_PANIC: u32 = 2;
pub(super) const MSG_EXIT: u32 = 3;
pub(super) const MSG_STALL: u32 = 4;
pub(super) const MSG_SUSPEND: u32 = 5;

/// How long the game waits for the helper to connect.
const CONNECT_WAIT: Duration = Duration::from_secs(5);
/// How long a panic waits for its minidump before the process ends.
const PANIC_DUMP_WAIT: Duration = Duration::from_secs(5);
/// The exit code of a process whose panic minidump didn't arrive in time.
const PANIC_EXIT_CODE: i32 = 101;

/// The connected helper.
struct Active {
    client: Client,
    handler: Mutex<Option<CrashHandler>>,
    /// Set while the panic hook asks for a minidump; signals after it are left to the OS.
    panicking: AtomicBool,
}

static REGION: OnceLock<Region> = OnceLock::new();
static ACTIVE: OnceLock<Active> = OnceLock::new();

/// The shared memory, once the game created it.
pub(super) fn region() -> Option<&'static Region> {
    REGION.get()
}

/// Why the crash helper didn't start.
#[derive(Debug)]
pub struct HelperError(String);

impl std::fmt::Display for HelperError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for HelperError {}

/// Starts the crash helper: `command` runs the game executable, to which this adds the helper
/// mode's environment. Reports go to `report_dir`, or to the temporary directory if it can't
/// be created. If the helper can't start, this logs one warning and the game runs without it
/// (ENG-DIAG, Failures).
pub fn start_helper(
    command: Command,
    report_dir: &Path,
    sink: &LogSink,
) -> Result<(), HelperError> {
    let started = start(command, report_dir, sink);
    if let Err(e) = &started {
        log::warn!(
            "the crash helper can't start: {e}; panics still write their report, but other \
             crashes and hangs leave none"
        );
    }
    started
}

fn start(mut command: Command, report_dir: &Path, sink: &LogSink) -> Result<(), HelperError> {
    if REGION.get().is_some() {
        return Err(HelperError("it was already started once".to_owned()));
    }
    let dir = if std::fs::create_dir_all(report_dir).is_ok() {
        report_dir.to_path_buf()
    } else {
        std::env::temp_dir()
    };
    let pid = std::process::id();
    let region_path = dir.join(format!("crash-helper-{pid}.shared"));
    let region = Region::create(&region_path)
        .map_err(|e| HelperError(format!("can't create {}: {e}", region_path.display())))?;
    region.set_ids(pid, main_thread_id(pid));
    // Lines and sections from now on are mirrored as they come; copy the earlier ones.
    let region = REGION.get_or_init(|| region);
    sink.mirror_ring(region);
    super::mirror_sections(region);

    let socket = socket_name(pid);
    command
        .env(SOCKET_ENV, &socket)
        .env(REGION_ENV, &region_path)
        .env(REPORTS_ENV, &dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let fail = |child: Option<&mut Child>, why: String| {
        if let Some(child) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_file(&region_path);
        HelperError(why)
    };
    #[cfg(windows)]
    keep_standard_handles();
    let mut child = command
        .spawn()
        .map_err(|e| fail(None, format!("can't run {:?}: {e}", command.get_program())))?;
    let client = match connect(&socket, &mut child) {
        Ok(client) => client,
        Err(why) => return Err(fail(Some(&mut child), why)),
    };
    // SAFETY: the closure runs in a signal handler or exception filter. It allocates nothing:
    // it reads statics, sends two fixed-size messages, and waits for the helper's answer.
    let event = unsafe { crash_handler::make_crash_event(on_crash) };
    let handler = match CrashHandler::attach(event) {
        Ok(handler) => handler,
        Err(e) => return Err(fail(Some(&mut child), format!("can't catch crashes: {e}"))),
    };
    #[cfg(target_os = "linux")]
    handler.set_ptracer(Some(child.id()));
    let active = Active {
        client,
        handler: Mutex::new(Some(handler)),
        panicking: AtomicBool::new(false),
    };
    if ACTIVE.set(active).is_err() {
        return Err(HelperError("it was already started once".to_owned()));
    }
    Ok(())
}

/// Stops the helper from inheriting the game's standard handles. Windows gives a child every
/// inheritable handle of its parent, whatever the child's own standard streams are, and a pipe
/// given to the game as standard error is one: a launcher that reads it to its end would wait
/// for the helper too, not just for the game.
#[cfg(windows)]
fn keep_standard_handles() {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle as _;
    const HANDLE_FLAG_INHERIT: u32 = 1;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetHandleInformation(object: *mut c_void, mask: u32, flags: u32) -> i32;
    }
    for handle in [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ] {
        if handle.is_null() {
            continue;
        }
        // SAFETY: the handle is one of this process's standard handles, and clearing its
        // inherit flag changes nothing for its users here. A failure leaves it inheritable.
        unsafe {
            SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
        }
    }
}

/// The OS ID of the calling thread, the main thread when the game starts the helper. On Linux
/// that is the process ID.
#[cfg(windows)]
fn main_thread_id(_pid: u32) -> u32 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    // SAFETY: the call takes nothing and only reads the calling thread's ID.
    unsafe { GetCurrentThreadId() }
}

#[cfg(not(windows))]
fn main_thread_id(pid: u32) -> u32 {
    pid
}

/// The frame signal: the main thread calls this once per finished frame, which hang
/// detection watches (ENG-DIAG, Crash reports). It never waits on the helper.
pub fn frame_done() {
    if let Some(region) = REGION.get() {
        region.frame_done();
    }
}

/// Starts the hang watch's 10 s again, as a finished frame does.
pub(super) fn restart_hang_watch() {
    frame_done();
}

/// Held while a native message box is open, so the hang watch doesn't count that time.
#[derive(Debug)]
#[must_use = "the pause ends when this is dropped"]
pub struct HangPause(bool);

/// Pauses the hang watch until the returned guard is dropped; nests.
pub fn pause_hang_watch() -> HangPause {
    let region = REGION.get();
    if let Some(region) = region {
        region.pause(true);
    }
    HangPause(region.is_some())
}

impl Drop for HangPause {
    fn drop(&mut self) {
        if let (true, Some(region)) = (self.0, REGION.get()) {
            region.pause(false);
        }
    }
}

/// A socket name unique to this process: an abstract name on Linux, a path elsewhere.
fn socket_name(pid: u32) -> PathBuf {
    let name = format!("mudwright-crash-{pid}.sock");
    if cfg!(target_os = "linux") {
        PathBuf::from(name)
    } else {
        std::env::temp_dir().join(name)
    }
}

pub(super) fn socket(name: &Path) -> SocketName<'_> {
    #[cfg(target_os = "linux")]
    if let Some(name) = name.to_str() {
        return SocketName::abstract_namespace(name);
    }
    SocketName::Path(name)
}

/// Connects to the helper once it listens; fails if it exits or doesn't listen in time.
fn connect(name: &Path, child: &mut Child) -> Result<Client, String> {
    let deadline = Instant::now() + CONNECT_WAIT;
    loop {
        match Client::with_name(socket(name)) {
            Ok(client) => return Ok(client),
            Err(e) => {
                if let Ok(Some(status)) = child.try_wait() {
                    return Err(format!("it exited at start ({status})"));
                }
                if Instant::now() > deadline {
                    return Err(format!("it didn't listen within 5 s: {e}"));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The crash handler: tells the helper what happened and waits for its minidump.
fn on_crash(context: &CrashContext) -> CrashEventResult {
    let Some(active) = ACTIVE.get() else {
        return CrashEventResult::Handled(false);
    };
    if active.panicking.load(Ordering::Acquire) {
        if PANIC_DUMP.load(Ordering::Acquire) {
            // The panic hook's own request.
            return CrashEventResult::Handled(active.client.request_dump(context).is_ok());
        }
        // A second fault while a panic is reported: the panic's report comes first.
        return CrashEventResult::Handled(false);
    }
    let (code, thread) = describe(context);
    let mut message = [0u8; 8];
    message[..4].copy_from_slice(&code.to_le_bytes());
    message[4..].copy_from_slice(&thread.to_le_bytes());
    let _ = active.client.send_message(MSG_CRASH, message);
    CrashEventResult::Handled(active.client.request_dump(context).is_ok())
}

/// Set while the panic hook's simulated signal runs the crash handler.
static PANIC_DUMP: AtomicBool = AtomicBool::new(false);

/// The signal or exception code and the thread of a crash.
#[cfg(unix)]
fn describe(context: &CrashContext) -> (u32, u32) {
    (context.siginfo.ssi_signo, context.tid as u32)
}

#[cfg(windows)]
fn describe(context: &CrashContext) -> (u32, u32) {
    (context.exception_code as u32, context.thread_id)
}

/// Asks the helper for the minidump of a panic whose report is at `report`, and waits for it
/// at most 5 s; returns at once without a helper. The process ends within those 5 s even if
/// the helper doesn't answer.
pub(super) fn dump_for_panic(report: Option<&Path>) {
    let Some(active) = ACTIVE.get() else {
        return;
    };
    if active.panicking.swap(true, Ordering::AcqRel) {
        return;
    }
    // The process ends within the wait below, so the wait is no hang.
    let _pause = pause_hang_watch();
    let stem = report
        .and_then(Path::file_stem)
        .and_then(OsStr::to_str)
        .unwrap_or_default();
    if active.client.send_message(MSG_PANIC, stem).is_err() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("panic dump watchdog".to_owned())
        .spawn(|| {
            std::thread::sleep(PANIC_DUMP_WAIT);
            end_now(PANIC_EXIT_CODE);
        });
    let mut handler = active
        .handler
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(h) = handler.as_ref() {
        PANIC_DUMP.store(true, Ordering::Release);
        simulate(h);
        PANIC_DUMP.store(false, Ordering::Release);
    }
    // The abort that ends the panic is not a second crash.
    if let Some(h) = handler.take() {
        h.detach();
    }
}

/// Ends the process at once, without the runtime's cleanup or exit handlers, which can wait
/// on the panicking thread's dump request.
#[cfg(unix)]
fn end_now(code: i32) -> ! {
    std::process::exit(code)
}

/// Ends the process at once: `ExitProcess`, which `std::process::exit` calls, runs cleanup
/// that waits while the panicking thread is blocked in its dump request.
#[cfg(windows)]
fn end_now(code: i32) -> ! {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn TerminateProcess(process: *mut c_void, code: u32) -> i32;
    }
    // SAFETY: the pseudo handle of the current process needs no closing, and terminating it
    // with an exit code has no other precondition.
    unsafe {
        TerminateProcess(GetCurrentProcess(), code.cast_unsigned());
    }
    std::process::exit(code)
}

#[cfg(not(any(unix, windows)))]
fn end_now(code: i32) -> ! {
    std::process::exit(code)
}

#[cfg(unix)]
fn simulate(handler: &CrashHandler) {
    const SIGABRT: u32 = 6;
    handler.simulate_signal(SIGABRT);
}

#[cfg(windows)]
fn simulate(handler: &CrashHandler) {
    handler.simulate_exception(None);
}

/// Set once an allocation failure asked for a minidump.
static ALLOCATION_FAILED: AtomicBool = AtomicBool::new(false);

/// On Windows, asks the helper for the minidump of a failed allocation as a crash with
/// `STATUS_NO_MEMORY`, once per run, and waits for it; the abort that follows reaches no
/// handler there. On other systems that abort's signal reaches the crash handler, so this
/// does nothing. Allocates nothing.
pub(super) fn dump_for_failed_allocation() {
    if cfg!(not(windows)) || ALLOCATION_FAILED.swap(true, Ordering::AcqRel) {
        return;
    }
    let Some(active) = ACTIVE.get() else {
        return;
    };
    if active.panicking.load(Ordering::Acquire) {
        return;
    }
    // A failing allocation on the thread that holds the handler's lock can't wait for it.
    let Ok(handler) = active.handler.try_lock() else {
        return;
    };
    if let Some(h) = handler.as_ref() {
        simulate_no_memory(h);
    }
}

#[cfg(windows)]
fn simulate_no_memory(handler: &CrashHandler) {
    const STATUS_NO_MEMORY: u32 = 0xC000_0017;
    handler.simulate_exception(Some(STATUS_NO_MEMORY as i32));
}

#[cfg(not(windows))]
fn simulate_no_memory(_: &CrashHandler) {}

/// Tells the helper the game exits cleanly, so it writes no report and exits with the game.
pub fn stop_helper() {
    let Some(active) = ACTIVE.get() else {
        return;
    };
    if let Some(h) = active
        .handler
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    {
        h.detach();
    }
    let _ = active.client.send_message(MSG_EXIT, []);
}

/// Test hook: the helper sees both clocks jump `seconds` ahead at once, as after the system
/// resumes from a suspend that long (ENG-DIAG-002).
pub fn simulate_suspend_for_test(seconds: u64) {
    if let Some(active) = ACTIVE.get() {
        let _ = active
            .client
            .send_message(MSG_SUSPEND, seconds.to_le_bytes());
    }
}

/// Test hook: the helper stops answering, as if it were suspended (ENG-DIAG-020).
pub fn stall_helper_for_test() {
    if let Some(active) = ACTIVE.get() {
        let _ = active.client.send_message(MSG_STALL, []);
    }
}
