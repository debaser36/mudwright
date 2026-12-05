//! The process's RAM as its own code allocates it: a global allocator that forwards to the
//! system allocator and counts the bytes alive. A binary that measures RAM, such as a test of
//! a memory budget (ENG-TER-022), installs it with `#[global_allocator]`. Memory that native
//! libraries allocate themselves, such as a GPU driver's, isn't counted. It also counts each
//! thread's calls, for code that must not allocate on its thread, such as the audio mixer
//! (ENG-AUD-003).

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The bytes alive through [`CountingAllocator`].
static ALLOCATED: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// This thread's allocations, frees, and resizes through [`CountingAllocator`].
    static THREAD_CALLS: Cell<usize> = const { Cell::new(0) };
}

/// Counts one call on this thread. A const-initialized thread local without a destructor
/// allocates nothing and stays readable during thread teardown.
fn count_call() {
    let _ = THREAD_CALLS.try_with(|calls| calls.set(calls.get() + 1));
}

/// The system allocator, counting the bytes alive; see [`allocated`].
#[derive(Debug, Default, Clone, Copy)]
pub struct CountingAllocator;

// SAFETY: every call forwards to the system allocator with the arguments it was given, so it
// keeps that allocator's contract; the count is a side effect that allocates nothing.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller meets `alloc`'s contract, which is the system allocator's.
        let p = unsafe { System.alloc(layout) };
        count_call();
        if !p.is_null() {
            ALLOCATED.fetch_add(layout.size(), Ordering::Relaxed);
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as `alloc`.
        let p = unsafe { System.alloc_zeroed(layout) };
        count_call();
        if !p.is_null() {
            ALLOCATED.fetch_add(layout.size(), Ordering::Relaxed);
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` came from this allocator, which is the system allocator, with `layout`.
        unsafe { System.dealloc(ptr, layout) };
        count_call();
        ALLOCATED.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: as `dealloc`, with the new size the caller vouches for.
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        count_call();
        if !p.is_null() {
            ALLOCATED.fetch_add(new_size, Ordering::Relaxed);
            ALLOCATED.fetch_sub(layout.size(), Ordering::Relaxed);
        }
        p
    }
}

/// The bytes alive through [`CountingAllocator`]: 0 in a binary that doesn't install it.
pub fn allocated() -> usize {
    ALLOCATED.load(Ordering::Relaxed)
}

/// The allocations, frees, and resizes the calling thread made through
/// [`CountingAllocator`]: 0 in a binary that doesn't install it.
pub fn thread_calls() -> usize {
    THREAD_CALLS.try_with(Cell::get).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_count_follows_allocations_resizes_and_frees() {
        let layout = Layout::from_size_align(1000, 8).unwrap();
        let a = CountingAllocator;
        let before = allocated();
        // SAFETY: a valid non-zero layout; the block is freed below with the layout it has.
        unsafe {
            let p = a.alloc(layout);
            assert!(!p.is_null());
            assert_eq!(allocated() - before, 1000);
            let p = a.realloc(p, layout, 3000);
            assert!(!p.is_null());
            assert_eq!(allocated() - before, 3000);
            a.dealloc(p, Layout::from_size_align(3000, 8).unwrap());
        }
        assert_eq!(allocated(), before);
        let calls = thread_calls();
        let other = std::thread::spawn(thread_calls).join().unwrap();
        assert_eq!(other, 0, "calls are counted per thread");
        assert!(
            calls >= 3,
            "this thread's alloc, realloc, and dealloc: {calls}"
        );
    }
}
