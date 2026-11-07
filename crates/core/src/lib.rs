//! Core services shared by every engine crate: math, handles, errors, logging, timers,
//! and the worker pool (ENG-CORE).

pub mod error;
pub mod handle;
pub mod math;
pub mod timing;
pub mod transition;

pub use error::{Classify, ContentLocation, Position, Severity};
pub use handle::{Handle, HandleAllocator};
pub use timing::BudgetRow;
pub use transition::TransitionQueue;
