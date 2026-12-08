//! The screen framework (ENG-UI, Screens and focus): screens registered by name, the one
//! ordered screen stack with the application state's screens at the bottom, input focus held
//! by the topmost modal screen, the action sets the stack enables, and the pausing and mouse
//! capture that opening and closing screens cause. It also holds the `theme` content kind and
//! the choice of the theme screens use (ENG-UI, Themes), the player settings with their file
//! (ENG-UI, Settings mechanism), and the engine's default screens (ENG-UI, Default screens).
//! It is a layer 4 front end (ENG-ARCH, Crate layering); the facade owns the stack and the
//! settings and carries out what they report.

mod settings;
mod settings_screen;
mod stack;
#[cfg(test)]
mod testlog;
mod theme;

pub use settings::{
    BINDINGS_TABLE, CONFIRM_TIME, Change, Confirmation, SETTINGS_FILE, SettingDef, SettingRequest,
    SettingType, SettingValue, Settings, SettingsError, SettingsView, SettingsWarning,
};
pub use settings_screen::{
    CONFIRM_SCREEN, SETTINGS_SCREEN, category_key, choice_key, countdown_text,
    register_settings_screens, settings_control, settings_tab,
};
pub use stack::{
    Changes, Pause, ScreenCode, ScreenCx, ScreenDecl, ScreenInput, ScreenKind, ScreenSets, Screens,
    StateClass,
};
pub use theme::{THEME_KIND, ThemeAssets, ThemeSource, Themes, resolve_theme, theme_kind};
