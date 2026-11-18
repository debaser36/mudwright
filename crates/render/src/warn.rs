//! Overflow warnings of development builds: one warning when an overflow starts, not one per
//! frame while it lasts.

/// Whether this build logs overflow warnings (ENG-REN, Render API).
pub(crate) const DEVELOPMENT: bool = cfg!(debug_assertions);

/// A latch that lets one warning through per overflow episode. An episode ends with the first
/// frame that has no overflow of its kind.
#[derive(Default)]
pub(crate) struct Latch {
    active: bool,
    hit: bool,
}

impl Latch {
    /// Records an overflow this frame, and pushes and logs the warning if it starts an episode.
    pub(crate) fn hit(&mut self, out: &mut Vec<String>, message: impl FnOnce() -> String) {
        self.hit = true;
        if !std::mem::replace(&mut self.active, true) {
            warn(out, message());
        }
    }

    /// Ends the frame: an episode without a hit this frame is over.
    pub(crate) fn end_frame(&mut self) {
        self.active &= std::mem::take(&mut self.hit);
    }
}

/// Logs a warning and keeps it for the frame's report, in development builds.
pub(crate) fn warn(out: &mut Vec<String>, message: String) {
    if DEVELOPMENT {
        log::warn!("{message}");
        out.push(message);
    }
}

/// Logs a warning and keeps it for the frame's report, in every build.
pub(crate) fn log_always(out: &mut Vec<String>, message: String) {
    log::warn!("{message}");
    out.push(message);
}

/// Logs an error and keeps it for the frame's report, in every build.
pub(crate) fn error(out: &mut Vec<String>, message: String) {
    log::error!("{message}");
    out.push(message);
}
