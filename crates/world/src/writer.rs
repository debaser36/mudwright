//! The save write (ENG-SAVE, Capture and write): captures wait in memory and are written on
//! a worker, one at a time in capture order, while play continues.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use mudwright_core::{JobClass, WorkerPool};

use mudwright_render::{THUMBNAIL_FORMAT, ThumbnailTicket};

use crate::savefile::{Listing, SaveFile, SavedMod, SchemaEntry, Thumbnail};
use crate::slots::{SaveStore, Slot};
use crate::state::{Captured, encode_body};

/// Manual captures that may wait at once; another is rejected (ENG-SAVE-066).
pub const MAX_WAITING_MANUAL: usize = 4;
/// The default world-state size past which a save warns once per process run.
pub const DEFAULT_WARNING_SIZE: u64 = 64 << 20;

/// A capture waiting for its write.
pub struct Capture {
    /// Where it goes.
    pub slot: Slot,
    /// The captured state: live entities serialized, stored records shared, so later
    /// changes don't reach it (ENG-SAVE-029).
    pub state: Captured,
    /// The build's schema table.
    pub schema: Vec<SchemaEntry>,
    /// The listing; the sequence number is set when the write starts.
    pub listing: Listing,
    /// The active mods.
    pub mods: Vec<SavedMod>,
    /// How long capture took on the main thread.
    pub capture_time: Duration,
    /// The thumbnail requested from render, which the write attaches once its readback
    /// completes; the save is written without one if it doesn't in time (ENG-REN,
    /// Presentation).
    pub thumbnail: Option<ThumbnailTicket>,
}

/// What one write did.
#[derive(Debug, Clone, PartialEq)]
pub struct WriteReport {
    /// The slot.
    pub slot: Slot,
    /// The file written, or the error naming the save and the cause.
    pub result: Result<PathBuf, String>,
    /// Capture time on the main thread.
    pub capture_time: Duration,
    /// Write time on the worker.
    pub write_time: Duration,
    /// The file's size.
    pub file_size: u64,
    /// The uncompressed world state's size.
    pub world_size: u64,
}

/// Test hooks on the write.
#[derive(Default)]
pub struct WriteHooks {
    stalled: Mutex<bool>,
    resume: Condvar,
    /// Fails the next writes after this many bytes.
    pub fail_after: Mutex<Option<usize>>,
}

impl WriteHooks {
    /// Stalls writes until released.
    pub fn stall(&self) {
        *self
            .stalled
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
    }

    /// Releases stalled writes.
    pub fn release(&self) {
        *self
            .stalled
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = false;
        self.resume.notify_all();
    }

    fn wait(&self) {
        let mut stalled = self
            .stalled
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while *stalled {
            stalled = self
                .resume
                .wait(stalled)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }
}

/// The save writer.
pub struct SaveWriter {
    store: SaveStore,
    game_id: String,
    save_version: u32,
    waiting: VecDeque<Capture>,
    writing: bool,
    done: Rc<RefCell<Vec<WriteReport>>>,
    warning_size: u64,
    warned: bool,
    /// Test hooks.
    pub hooks: Arc<WriteHooks>,
}

impl SaveWriter {
    /// A writer into a store, writing the build's game ID and save version.
    pub fn new(store: SaveStore, game_id: &str, save_version: u32) -> Self {
        Self {
            store,
            game_id: game_id.to_owned(),
            save_version,
            waiting: VecDeque::new(),
            writing: false,
            done: Rc::default(),
            warning_size: DEFAULT_WARNING_SIZE,
            warned: false,
            hooks: Arc::default(),
        }
    }

    /// Sets the world-state size past which a save warns, once per process run.
    pub fn set_warning_size(&mut self, bytes: u64) {
        self.warning_size = bytes;
    }

    /// The store.
    pub fn store(&self) -> &SaveStore {
        &self.store
    }

    /// The store, mutably, to set the autosave count.
    pub fn store_mut(&mut self) -> &mut SaveStore {
        &mut self.store
    }

    /// Captures waiting or being written.
    pub fn pending(&self) -> usize {
        self.waiting.len() + usize::from(self.writing)
    }

    /// Queues a capture. A quicksave or autosave replaces a waiting one of its kind; manual
    /// captures all wait, up to four, and a fifth is rejected (ENG-SAVE-066).
    pub fn queue(&mut self, capture: Capture) -> Result<(), String> {
        let same_kind = |c: &Capture| {
            matches!(
                (&c.slot, &capture.slot),
                (Slot::Quick, Slot::Quick) | (Slot::Auto, Slot::Auto)
            )
        };
        if let Some(i) = self.waiting.iter().position(same_kind) {
            self.waiting[i] = capture;
            return Ok(());
        }
        if matches!(capture.slot, Slot::NewManual | Slot::Manual(_))
            && self
                .waiting
                .iter()
                .filter(|c| matches!(c.slot, Slot::NewManual | Slot::Manual(_)))
                .count()
                >= MAX_WAITING_MANUAL
        {
            return Err(format!(
                "the save was rejected: {MAX_WAITING_MANUAL} manual saves are already waiting to be written"
            ));
        }
        self.waiting.push_back(capture);
        Ok(())
    }

    /// Starts the next write if none runs: a save write job, which finishes at Exit.
    pub fn pump<C: 'static>(&mut self, pool: &mut WorkerPool<C>) {
        if self.writing {
            return;
        }
        let Some(capture) = self.waiting.pop_front() else {
            return;
        };
        self.writing = true;
        let store = self.store.clone();
        let (game_id, version) = (self.game_id.clone(), self.save_version);
        let hooks = self.hooks.clone();
        let done = self.done.clone();
        pool.submit(
            JobClass::SaveWrite,
            move || {
                let start = Instant::now();
                hooks.wait();
                let fail_after = *hooks
                    .fail_after
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let slot = capture.slot.clone();
                let mut report = WriteReport {
                    slot: slot.clone(),
                    result: Err(String::new()),
                    capture_time: capture.capture_time,
                    write_time: Duration::ZERO,
                    file_size: 0,
                    world_size: 0,
                };
                report.result = (|| {
                    let mut listing = capture.listing;
                    if let Some(ticket) = capture.thumbnail {
                        listing.thumbnail = ticket.wait_png().map(|bytes| Thumbnail {
                            format: THUMBNAIL_FORMAT.to_owned(),
                            bytes,
                        });
                    }
                    let state = capture.state.into_state();
                    let body = encode_body(&state, &capture.schema).map_err(|e| e.detail)?;
                    report.world_size = body.len() as u64;
                    let mut file = SaveFile {
                        game_id,
                        save_version: version,
                        listing,
                        mods: capture.mods,
                        schema: capture.schema,
                        body,
                    };
                    let (path, warning) = store.write(&slot, &mut file, &mut |_| {}, fail_after)?;
                    if let Some(w) = warning {
                        log::warn!("{w}");
                    }
                    report.file_size = std::fs::metadata(&path).map_or(0, |m| m.len());
                    Ok(path)
                })();
                report.write_time = start.elapsed();
                report
            },
            move |report, _: &mut C| done.borrow_mut().push(report),
        );
    }

    /// The writes finished since the last call, each logged; the next write may start.
    pub fn take_reports(&mut self) -> Vec<WriteReport> {
        let reports: Vec<WriteReport> = std::mem::take(&mut *self.done.borrow_mut());
        if !reports.is_empty() {
            self.writing = false;
        }
        for r in &reports {
            match &r.result {
                Ok(path) => {
                    log::info!(
                        "saved {}: capture {:.2} ms, write {:.2} ms, {} bytes on disk, {} bytes of world state",
                        path.display(),
                        r.capture_time.as_secs_f64() * 1000.0,
                        r.write_time.as_secs_f64() * 1000.0,
                        r.file_size,
                        r.world_size
                    );
                    self.size_check(r.world_size);
                }
                Err(e) => log::error!("{e}"),
            }
        }
        reports
    }

    /// Warns once per process run, at the first save or load past the warning size
    /// (ENG-SAVE-024). Returns the warning if it fired.
    pub fn size_check(&mut self, world_size: u64) -> Option<String> {
        if self.warned || world_size <= self.warning_size {
            return None;
        }
        self.warned = true;
        let w = format!(
            "the world state is {world_size} bytes, past the {} the game set; a careless game can bloat its saves",
            self.warning_size
        );
        log::warn!("{w}");
        Some(w)
    }
}

#[cfg(test)]
mod tests;
