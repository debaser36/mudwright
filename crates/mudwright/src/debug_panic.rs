//! Debug commands that panic on purpose on a chosen thread, for the crash report tests of
//! ENG-ARCH-004. The test hooks give them; nothing else does.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};

use mudwright_core::{JobClass, WorkerPool};
use mudwright_platform::{AudioSource, OutputFormat};

/// The thread a debug command panics on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanicThread {
    /// The main thread, during the frame.
    Main,
    /// A worker thread, inside a job.
    Worker,
    /// The audio callback, inside the mixer's fill.
    Audio,
    /// Two threads at once, released together by a barrier.
    Two,
}

impl PanicThread {
    /// The name a command line gives it: `main`, `worker`, `audio`, or `two`.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "main" => Some(Self::Main),
            "worker" => Some(Self::Worker),
            "audio" => Some(Self::Audio),
            "two" => Some(Self::Two),
            _ => None,
        }
    }
}

/// Every debug panic's message starts with this.
pub const MESSAGE: &str = "test hook: a debug command panics on purpose";

/// The audio source of a run with the audio panic hook: the mixer, which panics inside the
/// audio callback once armed.
pub struct PanickingSource {
    inner: Box<dyn AudioSource>,
    armed: Arc<AtomicBool>,
}

impl PanickingSource {
    /// Wraps `inner`; storing true in the returned flag makes the next fill panic.
    pub fn new(inner: Box<dyn AudioSource>) -> (Self, Arc<AtomicBool>) {
        let armed = Arc::new(AtomicBool::new(false));
        let source = Self {
            inner,
            armed: Arc::clone(&armed),
        };
        (source, armed)
    }
}

impl AudioSource for PanickingSource {
    fn format(&self, device: OutputFormat) -> OutputFormat {
        self.inner.format(device)
    }

    fn fill(&mut self, format: OutputFormat, out: &mut [f32]) {
        if self.armed.load(Ordering::Acquire) {
            panic!("{MESSAGE} in the audio callback");
        }
        self.inner.fill(format, out);
    }
}

/// The worker job's panic, which returns nothing so the job's output is `()`.
fn worker_panic(frame: u64) {
    panic!("{MESSAGE} on a worker thread at frame {frame}");
}

/// Carries out a debug panic at `frame`: at once on the main thread, or by handing it to the
/// thread it names. The main loop goes on until the panic hook ends the process.
pub fn panic_on<C>(
    thread: PanicThread,
    frame: u64,
    pool: &mut WorkerPool<C>,
    audio: Option<&AtomicBool>,
) {
    log::info!("test hook: a debug command panics on the {thread:?} thread at frame {frame}");
    match thread {
        PanicThread::Main => panic!("{MESSAGE} on the main thread at frame {frame}"),
        PanicThread::Worker => {
            pool.submit(JobClass::Urgent, move || worker_panic(frame), |(), _| {});
        }
        PanicThread::Audio => match audio {
            Some(armed) => armed.store(true, Ordering::Release),
            None => log::warn!("test hook: the audio output has no panicking source"),
        },
        PanicThread::Two => {
            let barrier = Arc::new(Barrier::new(2));
            for i in 1..=2 {
                let barrier = Arc::clone(&barrier);
                let spawned = std::thread::Builder::new()
                    .name(format!("panic-{i}"))
                    .spawn(move || {
                        barrier.wait();
                        panic!("{MESSAGE} on thread {i} of two at frame {frame}");
                    });
                if let Err(e) = spawned {
                    log::warn!("test hook: can't start a panicking thread: {e}");
                }
            }
        }
    }
}
