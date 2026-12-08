//! Test helpers: a frame runner and captured errors.

use std::cell::RefCell;
use std::sync::Once;

use log::{Level, Log, Metadata, Record};

use crate::{Screen, Ui, Viewport};

/// Runs one frame of step 4 at 1920×1080 with one screen.
pub(crate) fn frame(ui: &mut Ui, screen: &str, body: impl FnOnce(&mut Screen<'_>)) {
    ui.begin_frame(Viewport::new(1920, 1080));
    ui.declare(screen, body);
    ui.end_frame();
}

thread_local! {
    static LOGGED: RefCell<Vec<(Level, String)>> = const { RefCell::new(Vec::new()) };
}

struct Capture;

impl Log for Capture {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &Record<'_>) {
        if record.level() <= Level::Warn {
            LOGGED.with(|w| {
                w.borrow_mut()
                    .push((record.level(), record.args().to_string()));
            });
        }
    }

    fn flush(&self) {}
}

/// Captures warnings and errors logged on the calling thread from now on.
pub(crate) fn capture_log() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        log::set_logger(&Capture).unwrap();
        log::set_max_level(log::LevelFilter::Warn);
    });
    LOGGED.with(|w| w.borrow_mut().clear());
}

/// Warnings and errors logged on this thread since the last call, with their levels.
pub(crate) fn take_logged() -> Vec<(Level, String)> {
    LOGGED.with(|w| std::mem::take(&mut *w.borrow_mut()))
}
