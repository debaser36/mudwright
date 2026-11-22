//! The present thread and the main thread's handoff to it (ENG-REN, Presentation;
//! ENG-ARCH, Threading).
//!
//! Render draws each frame into one of two output textures. The main thread hands the
//! finished texture to the present thread, which acquires a surface image, copies the texture
//! into it, and presents it. Before drawing, the main thread waits until the present thread has
//! taken the previous frame, at most until [`PRESENT_DEADLINE`] after the frame started; past
//! it, the frame is skipped.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// How long after a frame's start the main thread waits for the present thread at most.
pub const PRESENT_DEADLINE: Duration = Duration::from_millis(50);

/// How long before [`PRESENT_DEADLINE`] the main thread stops its timed wait and spins: a
/// timed wait wakes up to a timer tick late, a ms on Windows with the resolution SDL sets, and
/// that would end the frame past ENG-REN-025's bound.
const SPIN_BEFORE_DEADLINE: Duration = Duration::from_millis(5);

/// The number of output textures.
pub const OUTPUT_TEXTURES: usize = 2;

/// The surface's present modes that render picks from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PresentMode {
    /// One image per display refresh, never tearing; always offered.
    Fifo,
    /// At once, possibly tearing.
    Immediate,
    /// At once, replacing the queued image without tearing.
    Mailbox,
}

/// The present mode for a vsync choice: FIFO with vsync on; with it off, immediate where the
/// driver offers it, else mailbox, else FIFO.
pub fn present_mode(vsync: bool, offered: &[PresentMode]) -> PresentMode {
    if vsync {
        return PresentMode::Fifo;
    }
    [PresentMode::Immediate, PresentMode::Mailbox]
        .into_iter()
        .find(|m| offered.contains(m))
        .unwrap_or(PresentMode::Fifo)
}

/// A finished frame handed to the present thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputFrame {
    /// The output texture the frame was drawn into, below [`OUTPUT_TEXTURES`].
    pub texture: usize,
    /// The frame's number, counting drawn frames from 0.
    pub number: u64,
    /// Whether vsync is on for this frame (ENG-REN-024).
    pub vsync: bool,
    /// The output texture itself; `None` when [`crate::Passes`] has none at that index.
    pub image: Option<wgpu::Texture>,
}

/// What presenting one frame came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presented {
    /// The frame was presented.
    Shown,
    /// The surface is outdated and needs reconfiguring; the frame was dropped.
    Outdated,
    /// No surface image arrived in time, or the frame had no image; the frame was dropped.
    TimedOut,
}

/// The surface side of the present thread: acquires an image, copies the output texture into
/// it, and presents it. Blocking here never blocks the main thread.
pub trait PresentTarget: Send + 'static {
    /// Presents one finished frame.
    fn present(&mut self, frame: OutputFrame) -> Presented;
}

#[derive(Default)]
struct State {
    queued: Option<OutputFrame>,
    outdated: bool,
    presented: u64,
    stop: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The result of waiting for the present thread before drawing a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputWait {
    /// The output texture to draw into, or `None` when the deadline passed and the frame is
    /// skipped.
    pub texture: Option<usize>,
    /// The time spent waiting, which counts as waiting for presentation.
    pub waited: Duration,
}

/// The main thread's end of the present thread.
pub struct Presenter {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    last: Option<usize>,
    drawn: u64,
}

impl Presenter {
    /// Starts the present thread on a target.
    pub fn start(target: impl PresentTarget) -> std::io::Result<Self> {
        let shared = Arc::new(Shared::default());
        let thread = thread::Builder::new().name("present".to_owned()).spawn({
            let shared = Arc::clone(&shared);
            move || run(&shared, target)
        })?;
        Ok(Self {
            shared,
            thread: Some(thread),
            last: None,
            drawn: 0,
        })
    }

    /// Waits until the present thread has taken the previous frame, at most until
    /// [`PRESENT_DEADLINE`] after `frame_start`, and returns the output texture to draw into.
    pub fn wait_for_output(&mut self, frame_start: Instant) -> OutputWait {
        let begin = Instant::now();
        let deadline = frame_start + PRESENT_DEADLINE;
        let mut state = self.shared.lock();
        while state.queued.is_some() {
            let now = Instant::now();
            if now >= deadline {
                return OutputWait {
                    texture: None,
                    waited: now - begin,
                };
            }
            let left = deadline - now;
            if left > SPIN_BEFORE_DEADLINE {
                state = self
                    .shared
                    .changed
                    .wait_timeout(state, left - SPIN_BEFORE_DEADLINE)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            } else {
                // Spins the last ms, so the frame ends at the deadline whatever the OS
                // timer's resolution, as the platform's precise sleep does.
                drop(state);
                thread::yield_now();
                state = self.shared.lock();
            }
        }
        drop(state);
        // The present thread holds the previous frame's texture, so the other one is free.
        let texture = self.last.map_or(0, |t| (t + 1) % OUTPUT_TEXTURES);
        OutputWait {
            texture: Some(texture),
            waited: begin.elapsed(),
        }
    }

    /// Hands a finished frame, drawn by `passes` into the texture [`Self::wait_for_output`]
    /// returned, to the present thread, with the vsync this run uses
    /// ([`crate::Options::vsync`]).
    pub fn submit(&mut self, passes: &crate::Passes, texture: usize, vsync: bool) {
        self.queue(texture, vsync, passes.output(texture).cloned());
    }

    /// Hands a finished frame to the present thread.
    pub(crate) fn queue(&mut self, texture: usize, vsync: bool, image: Option<wgpu::Texture>) {
        let frame = OutputFrame {
            texture,
            number: self.drawn,
            vsync,
            image,
        };
        self.drawn += 1;
        self.last = Some(texture);
        self.shared.lock().queued = Some(frame);
        self.shared.changed.notify_all();
    }

    /// Whether the present thread found the surface outdated since the last call; the main
    /// thread then reconfigures it at the start of the next frame's submission.
    pub fn take_outdated(&mut self) -> bool {
        std::mem::take(&mut self.shared.lock().outdated)
    }

    /// The frames presented so far.
    pub fn presented(&self) -> u64 {
        self.shared.lock().presented
    }
}

impl Drop for Presenter {
    /// Stops the present thread after the frame it is presenting, if any.
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.changed.notify_all();
        if let Some(thread) = self.thread.take() {
            // A panic on the present thread has been reported by the panic hook already.
            let _ = thread.join();
        }
    }
}

fn run(shared: &Shared, mut target: impl PresentTarget) {
    loop {
        let mut state = shared.lock();
        while state.queued.is_none() && !state.stop {
            state = shared
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if state.stop {
            return;
        }
        let Some(frame) = state.queued.take() else {
            continue;
        };
        drop(state);
        shared.changed.notify_all();
        let result = target.present(frame);
        let mut state = shared.lock();
        match result {
            Presented::Shown => state.presented += 1,
            Presented::Outdated => state.outdated = true,
            Presented::TimedOut => {}
        }
    }
}

mod surface;

pub use surface::{SurfaceError, SurfaceHandles, SurfaceTarget};

#[cfg(test)]
mod tests;
