//! The test binary's one logger: it keeps each thread's warnings and errors, so tests that
//! count logged lines don't see other tests' lines.

use std::cell::RefCell;
use std::sync::Once;

use log::{Level, Log, Metadata, Record};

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
            let line = (record.level(), record.args().to_string());
            LOGGED.with(|l| l.borrow_mut().push(line));
        }
    }
    fn flush(&self) {}
}

/// Installs the logger once and forgets this thread's lines so far.
pub(crate) fn capture() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        log::set_logger(&Capture).unwrap();
        log::set_max_level(log::LevelFilter::Warn);
    });
    LOGGED.with(|l| l.borrow_mut().clear());
}

/// Takes this thread's lines logged at `level` since the last call.
pub(crate) fn logged(level: Level) -> Vec<String> {
    LOGGED.with(|l| {
        let (taken, kept) = std::mem::take(&mut *l.borrow_mut())
            .into_iter()
            .partition(|(lv, _)| *lv == level);
        *l.borrow_mut() = kept;
        taken.into_iter().map(|(_, line)| line).collect()
    })
}
