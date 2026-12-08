//! The screen framework (ENG-UI, Screens and focus): screens registered by name, the one
//! ordered screen stack with the application state's screens at the bottom, input focus held
//! by the topmost modal screen, the action sets the stack enables, and the pausing and mouse
//! capture that opening and closing screens cause. It also holds the `theme` content kind and
//! the choice of the theme screens use (ENG-UI, Themes). It is a layer 4 front end (ENG-ARCH,
//! Crate layering); the facade owns the stack and carries out what it reports.

mod stack;
mod theme;

pub use stack::{
    Changes, Pause, ScreenCode, ScreenCx, ScreenDecl, ScreenInput, ScreenKind, ScreenSets, Screens,
    StateClass,
};
pub use theme::{THEME_KIND, ThemeAssets, ThemeSource, Themes, resolve_theme, theme_kind};
