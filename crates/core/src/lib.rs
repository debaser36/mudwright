//! Core services shared by every engine crate: math, handles, errors, logging, timers,
//! and the worker pool (ENG-CORE).

pub mod bugreport;
pub mod crash;
pub mod error;
pub mod handle;
pub mod jobs;
pub mod logging;
pub mod math;
pub mod privacy;
pub mod serial;
pub mod timers;
pub mod timing;
pub mod transition;

pub use error::{Classify, ContentLocation, Position, Severity};
pub use handle::{Handle, HandleAllocator};
pub use jobs::{JobClass, JobHandle, JobStart, WorkerPool, worker_count};
pub use logging::{AudioLog, LogConfig, LogSink};
pub use timers::{DetailTimer, FrameTimes, Timers};
pub use timing::BudgetRow;
pub use transition::TransitionQueue;
