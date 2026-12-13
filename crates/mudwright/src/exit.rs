//! Close requests and the Exit lifecycle (ENG-PLAT, OS events; ENG-LOOP, Exit): who handles
//! a close request, when Exit may end, what it reports, and the exit code.

use std::time::{Duration, Instant};

use mudwright_content::Arg;
use mudwright_screens::ShownTexts;
use mudwright_world::Slot;

use crate::states::{FatalError, StateId};

/// The `engine` root's messages of Exit's reports, in English: text key and message.
pub const EXIT_TEXTS: &[(&str, &str)] = &[
    (
        "text.exit_save_failed",
        "The save {save} couldn't be written.",
    ),
    ("text.exit_save_dropped", "The save {save} wasn't written."),
    (
        "text.exit_gpu_failed",
        "The graphics device failed, so the game has to close: {cause}",
    ),
];

/// The fatal error of a GPU failure render reported (ENG-REN, Failures): `cause` is render's
/// description of it.
pub fn gpu_failure(cause: &str) -> FatalError {
    FatalError::new("text.exit_gpu_failed").with("cause", cause)
}

/// How long Exit ignores close requests, so a double-click never abandons a save.
pub const CLOSE_GRACE: Duration = Duration::from_secs(2);

/// What to do with a close request or an OS quit request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAction {
    /// Call the game's close handler, which answers by requesting Exit or dismissing.
    CallHandler,
    /// Request Exit.
    RequestExit,
    /// In Exit's first 2 s: ignored, logged at debug level.
    Ignore,
    /// In Exit after 2 s: end the process at once, abandoning any write in progress,
    /// without the on-exit hook or subsystem shutdown; [`ExitLifecycle::abandoned_code`]
    /// gives the exit code.
    EndNow,
}

/// Tracks whether the game's close handler is still handling a close request.
#[derive(Debug, Default)]
pub struct CloseRequests {
    handling: bool,
}

impl CloseRequests {
    /// No close request being handled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Decides a close request (`os_quit` false) or an OS quit request (`os_quit` true)
    /// in the current state (ENG-PLAT-033, ENG-PLAT-047, ENG-PLAT-055, ENG-PLAT-062).
    pub fn on_request(
        &mut self,
        state: StateId,
        has_handler: bool,
        os_quit: bool,
        exit: Option<&ExitLifecycle>,
        now: Instant,
    ) -> CloseAction {
        if state == StateId::EXIT {
            return match exit {
                Some(e) => e.close_request(now),
                None => CloseAction::Ignore,
            };
        }
        if state == StateId::BOOT || os_quit || !has_handler || self.handling {
            self.handling = false;
            return CloseAction::RequestExit;
        }
        self.handling = true;
        CloseAction::CallHandler
    }

    /// The handler answered: it requested Exit or dismissed the request.
    pub fn answered(&mut self) {
        self.handling = false;
    }

    /// Whether the handler is still handling a request.
    pub fn handling(&self) -> bool {
        self.handling
    }
}

/// What Exit reports to the player before the process ends, in this order: each save that
/// failed or was dropped, then the fatal errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExitReport {
    /// A save whose write failed.
    SaveFailed(Slot),
    /// A save held back because the surroundings weren't loaded, dropped on entering Exit.
    SaveDropped(Slot),
    /// A fatal error.
    Fatal(FatalError),
}

impl ExitReport {
    /// The report as the player reads it, in the current language (ENG-LOC-001). A save is
    /// named by its kind's message, or a manual save by its file name.
    pub fn shown(&self, texts: ShownTexts<'_>) -> String {
        let save = |key: &str, slot: &Slot| {
            let name = match slot {
                Slot::Quick => texts.engine("text.saves_quick"),
                Slot::Auto => texts.engine("text.saves_auto"),
                Slot::NewManual => texts.engine("text.saves_manual"),
                Slot::Manual(file) => file.clone(),
            };
            texts.engine_with(key, &[("save", Arg::Text(&name))])
        };
        match self {
            Self::SaveFailed(slot) => save("text.exit_save_failed", slot),
            Self::SaveDropped(slot) => save("text.exit_save_dropped", slot),
            Self::Fatal(e) => {
                let values: Vec<(&str, Arg<'_>)> = e
                    .values
                    .iter()
                    .map(|(n, v)| (n.as_str(), Arg::Text(v)))
                    .collect();
                texts.either_with(&e.key, &values)
            }
        }
    }
}

/// What Exit does this frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExitStep {
    /// Saves are pending or jobs are running: keep running frames.
    Wait,
    /// Show these reports and wait for the player to confirm.
    Show(Vec<ExitReport>),
    /// Run the on-exit hook, shut down, and exit with this code.
    Done(i32),
}

/// The Exit state's progress.
#[derive(Debug)]
pub struct ExitLifecycle {
    entered: Instant,
    saves: Vec<ExitReport>,
    fatal: Vec<ExitReport>,
    confirmed: bool,
}

impl ExitLifecycle {
    /// Exit entered at `now`, with the fatal errors it carries.
    pub fn enter(now: Instant, fatal: impl IntoIterator<Item = FatalError>) -> Self {
        Self {
            entered: now,
            saves: Vec::new(),
            fatal: fatal.into_iter().map(ExitReport::Fatal).collect(),
            confirmed: false,
        }
    }

    /// Adds a fatal error received in Exit.
    pub fn add_fatal(&mut self, error: FatalError) {
        self.fatal.push(ExitReport::Fatal(error));
    }

    /// A save pending or being written when Exit was entered failed, or was dropped.
    pub fn save_not_written(&mut self, report: ExitReport) {
        self.saves.push(report);
    }

    /// The player confirmed what Exit showed, or the test hook did in their place.
    pub fn confirm(&mut self) {
        self.confirmed = true;
    }

    /// The reports, saves first, then fatal errors.
    pub fn reports(&self) -> Vec<ExitReport> {
        self.saves.iter().chain(&self.fatal).cloned().collect()
    }

    /// The exit code: 0 unless a save Exit reports wasn't written or Exit carries a fatal
    /// error (ENG-LOOP-059).
    pub fn exit_code(&self) -> i32 {
        i32::from(!self.saves.is_empty() || !self.fatal.is_empty())
    }

    /// Exit's step for a frame: `saves_pending` is whether a save is pending or being
    /// written; `jobs_running` whether a job other than the log writer is running or
    /// urgently queued.
    pub fn step(&self, saves_pending: bool, jobs_running: bool) -> ExitStep {
        if saves_pending || jobs_running {
            return ExitStep::Wait;
        }
        let reports = self.reports();
        if !reports.is_empty() && !self.confirmed {
            return ExitStep::Show(reports);
        }
        ExitStep::Done(self.exit_code())
    }

    /// A close request in Exit: ignored in the first 2 s, ending the process after; a
    /// write it abandons counts as not written.
    pub fn close_request(&self, now: Instant) -> CloseAction {
        if now.duration_since(self.entered) < CLOSE_GRACE {
            log::debug!("close request ignored in Exit's first 2 s");
            CloseAction::Ignore
        } else {
            CloseAction::EndNow
        }
    }

    /// The exit code when a close request ends Exit; `writing` says whether a save write
    /// was still in progress, which the request abandons.
    pub fn abandoned_code(&self, writing: bool) -> i32 {
        if writing { 1 } else { self.exit_code() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // req: ENG-PLAT-033, ENG-PLAT-055
    #[test]
    fn a_close_request_goes_to_the_handler_once() {
        let now = Instant::now();
        let mut c = CloseRequests::new();
        // Without a handler, the engine requests Exit.
        assert_eq!(
            c.on_request(StateId::PLAY, false, false, None, now),
            CloseAction::RequestExit
        );
        // With one, the handler handles it; a second request while it does exits.
        assert_eq!(
            c.on_request(StateId::PLAY, true, false, None, now),
            CloseAction::CallHandler
        );
        assert_eq!(
            c.on_request(StateId::PLAY, true, false, None, now),
            CloseAction::RequestExit
        );
        // Once the handler dismissed it, the next request goes to the handler again.
        c.on_request(StateId::PLAY, true, false, None, now);
        c.answered();
        assert_eq!(
            c.on_request(StateId::PAUSED, true, false, None, now),
            CloseAction::CallHandler
        );
    }

    // req: ENG-PLAT-062, ENG-PLAT-047
    #[test]
    fn boot_and_os_quit_requests_skip_the_handler() {
        let now = Instant::now();
        let mut c = CloseRequests::new();
        assert_eq!(
            c.on_request(StateId::BOOT, true, false, None, now),
            CloseAction::RequestExit
        );
        for state in [StateId::PLAY, StateId::MAIN_MENU, StateId::PAUSED] {
            assert_eq!(
                c.on_request(state, true, true, None, now),
                CloseAction::RequestExit
            );
        }
        // An OS quit in Exit counts as a close request.
        let exit = ExitLifecycle::enter(now, None);
        assert_eq!(
            c.on_request(
                StateId::EXIT,
                true,
                true,
                Some(&exit),
                now + Duration::from_millis(500)
            ),
            CloseAction::Ignore
        );
    }

    // req: ENG-LOOP-020
    #[test]
    fn a_close_request_in_exit_ends_it_only_after_2_s() {
        let now = Instant::now();
        let exit = ExitLifecycle::enter(now, None);
        let mut c = CloseRequests::new();
        assert_eq!(
            c.on_request(
                StateId::EXIT,
                true,
                false,
                Some(&exit),
                now + Duration::from_millis(500)
            ),
            CloseAction::Ignore
        );
        // Ending it abandons the stalled write: a non-zero code.
        assert_eq!(
            c.on_request(
                StateId::EXIT,
                true,
                false,
                Some(&exit),
                now + Duration::from_secs(3)
            ),
            CloseAction::EndNow
        );
        assert_eq!(exit.abandoned_code(true), 1);
        assert_eq!(exit.abandoned_code(false), 0);
    }

    // req: ENG-LOOP-011, ENG-LOOP-044
    #[test]
    fn exit_waits_for_saves_and_jobs_then_shows_reports_until_confirmed() {
        let now = Instant::now();
        let exit = ExitLifecycle::enter(now, None);
        assert_eq!(exit.step(true, false), ExitStep::Wait);
        assert_eq!(exit.step(false, true), ExitStep::Wait);
        assert_eq!(exit.step(false, false), ExitStep::Done(0));
        // A fatal error is shown after the pending save is written, and exits non-zero
        // only once confirmed.
        let mut exit = ExitLifecycle::enter(now, [gpu_failure("the GPU device was lost")]);
        assert_eq!(exit.step(true, false), ExitStep::Wait);
        assert_eq!(
            exit.step(false, false),
            ExitStep::Show(vec![ExitReport::Fatal(gpu_failure(
                "the GPU device was lost"
            ))])
        );
        exit.confirm();
        assert_eq!(exit.step(false, false), ExitStep::Done(1));
    }

    // req: ENG-LOOP-059
    #[test]
    fn the_exit_code_follows_exits_rule() {
        let now = Instant::now();
        assert_eq!(ExitLifecycle::enter(now, None).exit_code(), 0);
        for report in [
            ExitReport::SaveFailed(Slot::Quick),
            ExitReport::SaveDropped(Slot::Quick),
        ] {
            let mut exit = ExitLifecycle::enter(now, None);
            exit.save_not_written(report);
            assert_eq!(exit.exit_code(), 1);
        }
        // A close request abandoning a write.
        assert_eq!(ExitLifecycle::enter(now, None).abandoned_code(true), 1);
        // A fatal error.
        assert_eq!(
            ExitLifecycle::enter(now, [FatalError::new("x")]).exit_code(),
            1
        );
        // Saves are reported before fatal errors.
        let mut exit = ExitLifecycle::enter(now, [FatalError::new("fatal")]);
        exit.save_not_written(ExitReport::SaveFailed(Slot::Auto));
        assert_eq!(
            exit.reports(),
            [
                ExitReport::SaveFailed(Slot::Auto),
                ExitReport::Fatal(FatalError::new("fatal"))
            ]
        );
    }
}
