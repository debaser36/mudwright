//! The screen framework (ENG-UI, Screens and focus): screens registered by name, the one
//! ordered screen stack with the application state's screens at the bottom, input focus held
//! by the topmost modal screen, the action sets the stack enables, and the pausing and mouse
//! capture that opening and closing screens cause. It is a layer 4 front end (ENG-ARCH, Crate
//! layering); the facade owns the stack and carries out what it reports.

mod stack;

pub use stack::{
    Changes, Pause, ScreenCode, ScreenCx, ScreenDecl, ScreenInput, ScreenKind, ScreenSets, Screens,
    StateClass,
};
