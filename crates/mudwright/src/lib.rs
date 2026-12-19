//! The engine facade: the frame sequence, tick timing, and the application states
//! (ENG-LOOP, ENG-ARCH).

pub mod app;
pub mod asset_kinds;
pub mod audio;
pub mod boot_mods;
pub mod content;
pub mod debug_panic;
pub mod dev_mods;
#[cfg(feature = "devtools")]
pub mod devtools;
pub mod edit_entry;
pub mod events;
pub mod exit;
pub mod localization;
pub mod player_settings;
pub mod renderer;
pub mod runner;
pub mod session;
pub mod startup;
pub mod states;
pub mod timing;
pub mod view;

pub use app::{
    COOK_CONTENT, CRASH_REPORTS, CloseHandler, EXPORT_TEXT, Game, RAM_BUDGET, Simulation,
    TAG_LINES, TEST_HOOKS, TestHooks, confirm_close, fatal, game_settings, run, run_with_args,
};
pub use asset_kinds::{engine_asset_kinds, register_engine_asset_kinds};
pub use audio::{AudioStateSettings, audio_mode};
pub use content::{DevContent, POLL_INTERVAL, content_bindings, entry_bindings, touches_bindings};
#[cfg(debug_assertions)]
pub use dev_mods::dev_roots;
pub use dev_mods::{MODS_OPTION, ModsOption, find_dev_mods, run_dev_mods, take_mods_option};
#[cfg(feature = "devtools")]
pub use devtools::{DevTools, TICK_COMMANDS};
pub use edit_entry::{EDITOR_BUILT, EDITOR_OPTION, take_editor_option};
pub use events::{EventCx, EventHandler, for_game, pass_events};
pub use exit::{
    CLOSE_GRACE, CloseAction, CloseRequests, EXIT_TEXTS, ExitLifecycle, ExitReport, ExitStep,
    gpu_failure,
};
pub use localization::{
    EngineTexts, LANGUAGE, LangFile, LangFiles, Localization, SAME_AS_TEXT, TableMemory,
    VOICE_LANGUAGE, add_engine_messages, register_language_settings,
};
/// The engine's global allocator, which a game's binary installs with `#[global_allocator]`
/// (ADR-0032).
pub use mudwright_core::crash::Allocator;
/// The development build's tools, for games that register console commands and debug views.
#[cfg(feature = "devtools")]
pub use mudwright_devtools;
pub use player_settings::{
    DISPLAY_CATEGORY, MASTER_VOLUME, PLAY_UNFOCUSED, PlayerSettings, SETTINGS_TEXTS,
    SettingTargets, UI_SCALE, WINDOW_MODE, register_engine_settings, volume_setting,
};
pub use renderer::Renderer;
pub use runner::{DEVELOPMENT, DebugRequest, FrameReport, FrameSteps, Runner, TickCx};
#[cfg(feature = "editor")]
pub use runner::{InputHolder, PLAY_TEST_SET, PlayTestActions};
pub use session::{
    BUNDLE_SAVE_NAME, Focus, GATE_WARNING, LOAD_SET_TICKS, PLAY_SLICE, PLAYER_ID, ReadyGate,
    Session, WorldContent, WorldSource,
};
#[cfg(feature = "editor")]
pub use session::{MoveDrag, PlayStart, RoutineGhost};
pub use startup::{
    STARTUP_TEXTS, StartupMessages, StartupTranslation, engine_export_texts, saved_language,
    startup_language,
};
pub use states::{
    Applied, FatalError, Hook, HookCx, LoadTarget, PayloadDecl, PlayTestChange, Request,
    RequestKind, RequestStatus, ShownError, StateDecl, StateId, States, Target, Ticket,
};
pub use timing::{Accumulator, TickSettings};
pub use view::{FrameView, UnloadedAreaCheck};
