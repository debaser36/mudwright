//! The engine facade: the frame sequence, tick timing, and the application states
//! (ENG-LOOP, ENG-ARCH).

pub mod app;
pub mod content;
pub mod exit;
pub mod runner;
pub mod states;
pub mod timing;

pub use app::{COOK_CONTENT, Game, Simulation, TEST_HOOKS, TestHooks, fatal, run, run_with_args};
pub use content::{DevContent, POLL_INTERVAL, content_bindings, touches_bindings};
pub use exit::{CLOSE_GRACE, CloseAction, CloseRequests, ExitLifecycle, ExitReport, ExitStep};
pub use runner::{DEVELOPMENT, DebugRequest, FrameReport, FrameSteps, Runner, TickCx};
pub use states::{
    Applied, FatalError, Hook, HookCx, LoadTarget, PayloadDecl, Request, RequestKind,
    RequestStatus, ShownError, StateDecl, StateId, States, Target, Ticket,
};
pub use timing::{Accumulator, TickSettings};
