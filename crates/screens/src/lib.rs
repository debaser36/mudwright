//! The screen framework (ENG-UI, Screens and focus): screens registered by name, the one
//! ordered screen stack with the application state's screens at the bottom, input focus held
//! by the topmost modal screen, the action sets the stack enables, and the pausing and mouse
//! capture that opening and closing screens cause. It also holds the `theme` content kind and
//! the choice of the theme screens use (ENG-UI, Themes), the player settings with their file
//! (ENG-UI, Settings mechanism), the menu action set and back (ENG-UI, Navigation), the
//! player's rebinding (ENG-UI, Rebinding), the dialogue action set, the subtitle settings,
//! the save list and save check the save and load screens read, the engine's default
//! screens (ENG-UI, Default screens), with the Hold state's fade drawn beneath them, and the
//! performance overlay (ENG-DIAG).
//! It is a layer 4 front end (ENG-ARCH, Crate layering); the facade owns the stack and the
//! settings and carries out what they report.

mod boot_screen;
#[cfg(test)]
mod budget_scene;
mod dialogue_screen;
mod hold_screen;
mod inventory_screen;
mod menu;
mod menu_screens;
mod mod_list_screen;
mod notification_screen;
mod performance_overlay;
mod prompt;
mod rebinding;
mod rebinding_screen;
mod save_screen;
mod settings;
mod settings_screen;
mod stack;
mod subtitle_screen;
#[cfg(test)]
mod testlog;
mod texts;
mod theme;

pub use boot_screen::{
    BOOT_MODS_SHOWN, BOOT_SCREEN, BootView, BootWidget, ModProgress, register_boot_screen,
};
pub use dialogue_screen::{
    CHOICE_KEYS, CONTINUE_TEXT, DIALOGUE_SCREEN, DIALOGUE_SET, DialogueActions, DialogueWidget,
    LOG_TEXT, PLAYER_TEXT, conversation_frame, dialogue_log_name, dialogue_log_text,
    dialogue_option, follow_conversation, option_text, register_dialogue_screen, speaker_key,
    speaker_name,
};
pub use hold_screen::{HOLD_INDICATOR_DELAY, HOLD_INDICATOR_SIZE, HoldFade};
pub use inventory_screen::{
    ALL_TAB, EQUIPPED_TEXT, INVENTORY_SCREEN, InventoryColumn, InventorySetup, InventoryTab,
    InventoryWidget, ItemText, Transfer, follow_transfer, inventory_cell, inventory_count,
    inventory_line, inventory_mark, inventory_row, inventory_tab, item_description_key,
    item_name_key, open_transfer, register_inventory_screen, transfer_row,
};
pub use menu::{MENU_SET, MenuActions, NAV_REPEAT_DELAY, NAV_REPEAT_INTERVAL, NavRepeat};
pub use menu_screens::{
    CLOSE_CONFIRM_SCREEN, CLOSE_TEXT, CRASH_NOTICE_SCREEN, CRASH_NOTICE_TEXT, MAIN_MENU_SCREEN,
    MOD_LIST_SCREEN, MenuRequest, MenuSetup, MenuWidget, PAUSE_MENU_SCREEN, QUIT_CONFIRM_SCREEN,
    SaveAllowed, UNSAVED_TEXT, close_button, crash_notice_button, quit_button,
    register_menu_screens,
};
pub use mod_list_screen::{
    MOD_CONFLICTS_SCREEN, ModListEdit, ModListView, ModListWidget, ModPart, mod_part,
    register_mod_list_screens, state_key,
};
pub use notification_screen::{
    NOTIFICATION_FADE, NOTIFICATION_SCREEN, NOTIFICATION_TIME, NOTIFICATIONS_SHOWN,
    notification_opacity, notification_text, notification_widget, register_notification_screen,
};
pub use performance_overlay::{
    CPU_TEXT, FPS_TEXT, FRAME_TEXT, FrameReadout, GPU_NONE_TEXT, GPU_TEXT, GRAPH_FRAMES,
    GRAPH_HEIGHT, GRAPH_SCALE, OVERLAY_REFRESH, PERFORMANCE_CATEGORY, PERFORMANCE_OVERLAY,
    PERFORMANCE_SCREEN, PerformanceLine, performance_widget, register_performance_overlay,
    register_performance_setting,
};
pub use prompt::{input_prompt, prompt_glyph};
pub use rebinding::{BindingRequest, Conflict, Pressed, Rebinding, is_reserved};
pub use rebinding_screen::{
    CONFLICT_SCREEN, REBINDING_SCREEN, action_key, binding_slot, binding_text,
    register_rebinding_screens, set_key,
};
pub use save_screen::{
    CHECKING_TEXT, DELETE_TEXT, FAILED_TEXT, FILE_TEXT, INVALID_TEXT, LOAD_SCREEN, ListingText,
    MOD_ADDED_TEXT, MOD_MOVED_TEXT, MOD_REMOVED_TEXT, MOD_UPDATED_TEXT, MODS_TEXT, REPLACE_TEXT,
    SAVE_SCREEN, SAVES_CONFIRM_SCREEN, SaveCheck, SavePart, SaveRequest, SaveScreenSetup, SaveView,
    SaveWidget, confirm_button, confirm_line, date_text, kind_key, mod_lines, played_text,
    problem_text, register_save_screens, save_part,
};
pub use settings::{
    BINDINGS_TABLE, CONFIRM_TIME, Change, Confirmation, SETTINGS_FILE, SettingDef, SettingRequest,
    SettingType, SettingValue, Settings, SettingsError, SettingsView, SettingsWarning,
};
pub use settings_screen::{
    BINDINGS_PAGE, CONFIRM_SCREEN, SETTINGS_SCREEN, bindings_tab, category_key, choice_key,
    choice_text, countdown_text, register_settings_screens, settings_control, settings_tab,
};
pub use stack::{
    Changes, Pause, ScreenCode, ScreenCx, ScreenDecl, ScreenInput, ScreenKind, ScreenSets, Screens,
    StateClass, ViewCamera, Views,
};
pub use subtitle_screen::{
    BARK_SUBTITLE_DISTANCE, BARK_SUBTITLES, CONVERSATION_SUBTITLES, SPEAKER_NAMES,
    SUBTITLE_BACKGROUND, SUBTITLE_SCREEN, SUBTITLE_SIZE, SUBTITLE_SIZES, SUBTITLE_STYLE,
    SUBTITLES_CATEGORY, SUBTITLES_SHOWN, SubtitleSetup, backing_opacity, in_subtitle_view,
    register_subtitle_screen, register_subtitle_settings, subtitle_backing, subtitle_line,
    subtitle_name, subtitle_size, subtitle_widget,
};
pub use texts::{LocalizerTexts, SCREEN_TEXTS, ShownTexts, TEXT_FORMAT_COLUMN, Texts};
pub use theme::{THEME_KIND, ThemeAssets, ThemeSource, Themes, resolve_theme, theme_kind};
