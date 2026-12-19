//! Development builds' tools (ENG-DIAG): the debug console, the registry of debug views, and
//! the diagnostics view's list of them. The facade depends on this crate only in development
//! builds, so release builds contain none of it (ENG-DIAG, Builds).

mod action;
mod console;
mod panel;
mod views;

pub use action::{CONSOLE_ACTION, CONSOLE_KEY, bind_console_default, register_console_action};
pub use console::{
    Arg, BUILT_INS, CONSOLE_ENTRY, CommandFn, Console, ConsoleCx, ConsoleLogic, HISTORY_FILE,
    HISTORY_LIMIT, Param,
};
pub use panel::{ViewList, devtools_context};
pub use views::{DebugViews, VIEWS_FILE};

#[cfg(test)]
mod tests;
