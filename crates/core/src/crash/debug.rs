//! Crashes that are not panics, caused on purpose by debug commands (ENG-DIAG-001), and the
//! global allocator that asks the crash helper for a minidump when an allocation fails
//! (ADR-0032, Consequences).

use std::alloc::{GlobalAlloc, Layout, System};

/// A crash that is not a panic, which a debug command causes on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugCrash {
    /// A C library call dereferences a null pointer.
    NullInCLibrary,
    /// The calling thread's stack overflows.
    StackOverflow,
    /// An allocation fails, which aborts the process.
    FailedAllocation,
}

impl DebugCrash {
    /// The name a command line gives it: `c-null`, `stack-overflow`, or `allocation`.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "c-null" => Some(Self::NullInCLibrary),
            "stack-overflow" => Some(Self::StackOverflow),
            "allocation" => Some(Self::FailedAllocation),
            _ => None,
        }
    }

    /// The function that crashes, and the address of the function whose frames the crash
    /// leaves on the stack, which a minidump's backtrace reaches: for an overflow the
    /// recursion itself, whose frames fill the stack.
    fn command(self) -> (fn(), usize) {
        match self {
            Self::NullInCLibrary => (null_in_c_library, null_in_c_library as fn() as usize),
            Self::StackOverflow => (stack_overflow, overflow as fn(u64) -> u64 as usize),
            Self::FailedAllocation => (failed_allocation, failed_allocation as fn() as usize),
        }
    }
}

/// Logs the command and its address, then crashes the calling thread. The log line reaches
/// the crash report through the ring buffer.
pub fn debug_crash(crash: DebugCrash) {
    let (command, address) = crash.command();
    log::info!("debug command: {crash:?} crashes at {address:#x}");
    command();
}

unsafe extern "C" {
    fn strlen(s: *const std::ffi::c_char) -> usize;
}

#[inline(never)]
fn c_library_call(s: *const std::ffi::c_char) -> usize {
    // SAFETY: not safe at all: the debug command passes a null pointer on purpose, so the C
    // library faults.
    let n = unsafe { strlen(std::hint::black_box(s)) };
    std::hint::black_box(n)
}

#[inline(never)]
fn null_in_c_library() {
    // Not a tail call, so the command's frame stays on the stack.
    std::hint::black_box(c_library_call(std::ptr::null()));
}

#[inline(never)]
fn overflow(depth: u64) -> u64 {
    let frame = std::hint::black_box([depth; 512]);
    if frame[1] == u64::MAX {
        return 0;
    }
    frame[0] + overflow(depth + 1)
}

#[inline(never)]
fn stack_overflow() {
    std::hint::black_box(overflow(0));
}

#[inline(never)]
fn failed_allocation() {
    // 4 EiB: a valid layout that no system can provide.
    let bytes: Vec<u8> = Vec::with_capacity(std::hint::black_box(1 << 62));
    std::hint::black_box(&bytes);
}

/// The engine's global allocator: the system allocator, which on Windows asks the crash helper
/// for a minidump when an allocation fails, because the abort that follows reaches no
/// in-process handler there (ADR-0032). On Linux that abort's `SIGABRT` reaches the crash
/// handler as any signal does. An allocation the caller recovers from, as with `try_reserve`,
/// leaves a report too, at most once per run.
#[derive(Debug, Clone, Copy, Default)]
pub struct Allocator;

impl Allocator {
    #[cold]
    fn failed(ptr: *mut u8) -> *mut u8 {
        if ptr.is_null() {
            super::client::dump_for_failed_allocation();
        }
        ptr
    }
}

// SAFETY: every call goes to the system allocator with the caller's arguments unchanged; a
// failure only adds a request to the crash helper, which allocates nothing.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract, which System shares.
        let ptr = unsafe { System.alloc(layout) };
        if ptr.is_null() {
            Self::failed(ptr)
        } else {
            ptr
        }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as for `alloc`.
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if ptr.is_null() {
            Self::failed(ptr)
        } else {
            ptr
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` came from this allocator, so from System, with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: as for `dealloc`, and the caller upholds `realloc`'s size contract.
        let new = unsafe { System.realloc(ptr, layout, new_size) };
        if new.is_null() {
            Self::failed(new)
        } else {
            new
        }
    }
}
