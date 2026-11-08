//! The engine facade: the frame sequence, tick timing, and the application states
//! (ENG-LOOP, ENG-ARCH).

pub mod exit;
pub mod runner;
pub mod states;
pub mod timing;

pub use exit::{CLOSE_GRACE, CloseAction, CloseRequests, ExitLifecycle, ExitReport, ExitStep};
pub use runner::{DEVELOPMENT, DebugRequest, FrameReport, Runner, TickCx};
pub use states::{
    Applied, FatalError, Hook, HookCx, LoadTarget, PayloadDecl, Request, RequestKind,
    RequestStatus, ShownError, StateDecl, StateId, States, Target, Ticket,
};
pub use timing::{Accumulator, TickSettings};
