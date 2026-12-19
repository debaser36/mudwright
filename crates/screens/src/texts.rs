//! Text that screens show (ENG-LOC, Text keys; ENG-LOC-001): the `engine` root's messages of
//! the default screens and engine settings that screens register, and the handle screens
//! format text keys through, in the current language.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use mudwright_content::{ENGINE_ROOT, Localizer, Values};

/// The capture column of the detail timer that formatting counts toward (ENG-LOC, Budget):
/// a breakdown of the UI update's row.
pub const TEXT_FORMAT_COLUMN: &str = "text_format";

/// Formats messages by text key in the current language: the facade's localizer.
pub trait Texts {
    /// Appends a message to `out`: from the `engine` root with `engine`, else from the root
    /// the active content shows the key from. A key the root lacks shows itself.
    fn format(&self, engine: bool, key: &str, passed: &dyn Values, out: &mut String);
    /// Whether the `engine` root has the key.
    fn engine_has(&self, key: &str) -> bool;
}

/// A localizer as screens format through it, with the message globals' current values. It
/// times its formatting, for the detail timer [`TEXT_FORMAT_COLUMN`].
pub struct LocalizerTexts<'a> {
    localizer: RefCell<&'a mut Localizer>,
    globals: &'a dyn Values,
    spent: Cell<Duration>,
    formatted: Cell<u32>,
}

impl<'a> LocalizerTexts<'a> {
    /// Formats through `localizer`, reading the message globals from `globals`.
    pub fn new(localizer: &'a mut Localizer, globals: &'a dyn Values) -> Self {
        Self {
            localizer: RefCell::new(localizer),
            globals,
            spent: Cell::new(Duration::ZERO),
            formatted: Cell::new(0),
        }
    }

    /// The time spent formatting messages and looking up keys so far.
    pub fn spent(&self) -> Duration {
        self.spent.get()
    }

    /// How many messages were formatted so far.
    pub fn formatted(&self) -> u32 {
        self.formatted.get()
    }

    fn timed<R>(&self, f: impl FnOnce() -> R) -> R {
        let start = Instant::now();
        let r = f();
        self.spent.set(self.spent.get() + start.elapsed());
        r
    }
}

impl Texts for LocalizerTexts<'_> {
    fn format(&self, engine: bool, key: &str, passed: &dyn Values, out: &mut String) {
        self.formatted.set(self.formatted.get() + 1);
        self.timed(|| {
            let mut localizer = self.localizer.borrow_mut();
            if engine {
                localizer.format_into(ENGINE_ROOT, key, passed, self.globals, out);
            } else {
                localizer.format_text_into(key, passed, self.globals, out);
            }
        });
    }

    fn engine_has(&self, key: &str) -> bool {
        self.timed(|| {
            self.localizer
                .borrow()
                .defaults()
                .get(ENGINE_ROOT, key)
                .is_some()
        })
    }
}

/// How screens show text keys: through the facade's [`Texts`], or, without one, as the keys
/// themselves, which is what a key missing everywhere shows.
#[derive(Clone, Copy)]
pub struct ShownTexts<'a> {
    texts: Option<&'a dyn Texts>,
}

impl<'a> ShownTexts<'a> {
    /// Shows keys through `texts`.
    pub fn new(texts: &'a dyn Texts) -> Self {
        Self { texts: Some(texts) }
    }

    /// Shows the keys themselves.
    pub fn keys() -> Self {
        Self { texts: None }
    }

    fn shown(&self, engine: bool, key: &str, passed: &dyn Values) -> String {
        let mut out = String::new();
        match self.texts {
            Some(t) => t.format(engine, key, passed, &mut out),
            None => out.push_str(key),
        }
        out
    }

    /// A message of the `engine` root, such as a default screen's label.
    pub fn engine(&self, key: &str) -> String {
        self.engine_with(key, &mudwright_content::NoValues)
    }

    /// A message of the `engine` root, with passed values.
    pub fn engine_with(&self, key: &str, passed: &dyn Values) -> String {
        self.shown(true, key, passed)
    }

    /// A message of the active content, such as an item's name.
    pub fn content(&self, key: &str) -> String {
        self.content_with(key, &mudwright_content::NoValues)
    }

    /// A message of the active content, with passed values, such as a notification's.
    pub fn content_with(&self, key: &str, passed: &dyn Values) -> String {
        self.shown(false, key, passed)
    }

    /// A dialogue element's text (ENG-LOC, Text keys): the active content's message by its
    /// tag, with `globals` passed, which a line passes as the message globals' values from
    /// when it started. An untagged element, which only content not yet tagged has, or one
    /// shown without the facade's texts, shows its source text.
    pub fn dialogue(&self, text: &str, tag: Option<&str>, globals: &dyn Values) -> String {
        match (self.texts, tag) {
            (Some(_), Some(tag)) => self.content_with(tag, globals),
            _ => text.to_owned(),
        }
    }

    /// A message the engine or the game may supply, such as a setting's label or an action
    /// set's heading: from the `engine` root if it has the key, else from the active content.
    pub fn either(&self, key: &str) -> String {
        self.either_with(key, &mudwright_content::NoValues)
    }

    /// A message the engine or the game may supply, with passed values, such as a fatal
    /// error's: from the `engine` root if it has the key, else from the active content.
    pub fn either_with(&self, key: &str, passed: &dyn Values) -> String {
        let engine = self.texts.is_some_and(|t| t.engine_has(key));
        self.shown(engine, key, passed)
    }
}

/// The `engine` root's messages that the screens crate shows, in English: text key and
/// message. The facade adds those of the settings it registers and its startup messages.
pub const SCREEN_TEXTS: &[(&str, &str)] = &[
    // Main menu, pause menu, and their confirmations.
    ("text.menu_continue", "Continue"),
    ("text.menu_new_game", "New game"),
    ("text.menu_load", "Load"),
    ("text.menu_settings", "Settings"),
    ("text.menu_mods", "Mods"),
    ("text.menu_editor", "Editor"),
    ("text.menu_quit", "Quit"),
    ("text.menu_resume", "Resume"),
    ("text.menu_save", "Save"),
    ("text.menu_main_menu", "Main menu"),
    (
        "text.menu_unsaved",
        "Quit? Progress since the last save will be lost.",
    ),
    ("text.menu_close", "Close the game?"),
    ("text.menu_yes", "Yes"),
    ("text.menu_no", "No"),
    // The crash notice.
    (
        "text.crash_notice",
        "A problem in an earlier run was written to a report, which you can attach to a bug \
         report.",
    ),
    ("text.crash_open_folder", "Open folder"),
    ("text.crash_close", "Close"),
    // Settings.
    ("text.settings_title", "Settings"),
    ("text.settings_back", "Back"),
    ("text.settings_confirm", "Keep this setting?"),
    ("text.settings_keep", "Keep"),
    ("text.settings_revert", "Revert"),
    (
        "text.settings_countdown",
        "{seconds, plural, one {Reverting in # second} other {Reverting in # seconds}}",
    ),
    ("text.settings_number", "{value}"),
    ("text.settings_bindings", "Controls"),
    ("text.settings_subtitles", "Subtitles"),
    ("ui.subtitles.conversation", "Conversation subtitles"),
    ("ui.subtitles.barks", "Subtitles for remarks"),
    ("ui.subtitles.size", "Subtitle size"),
    ("ui.subtitles.size.small", "Small"),
    ("ui.subtitles.size.medium", "Medium"),
    ("ui.subtitles.size.large", "Large"),
    ("ui.subtitles.background", "Subtitle background"),
    ("ui.subtitles.speaker_names", "Speaker names"),
    // The performance overlay.
    ("ui.performance_overlay", "Performance overlay"),
    ("text.performance_fps", "{fps} FPS"),
    ("text.performance_frame", "Frame {ms} ms"),
    ("text.performance_cpu", "CPU {ms} ms"),
    ("text.performance_gpu", "GPU {ms} ms"),
    ("text.performance_gpu_none", "GPU n/a"),
    // Rebinding.
    ("text.bindings_title", "Controls"),
    ("text.bindings_back", "Back"),
    ("text.bindings_reset", "Reset"),
    ("text.bindings_reset_all", "Reset all"),
    ("text.bindings_unbound", "Unbound"),
    ("text.bindings_listening", "Press an input…"),
    ("text.bindings_conflict", "This input is already in use"),
    ("text.bindings_swap", "Swap"),
    ("text.bindings_cancel", "Cancel"),
    ("text.bindings_menu", "Menus"),
    ("text.bindings_menu.navigate", "Navigate"),
    ("text.bindings_menu.confirm", "Confirm"),
    ("text.bindings_menu.back", "Back"),
    ("text.bindings_menu.previous_page", "Previous page"),
    ("text.bindings_menu.next_page", "Next page"),
    ("text.bindings_dialogue", "Dialogue"),
    ("text.bindings_dialogue.choice_1", "Choice 1"),
    ("text.bindings_dialogue.choice_2", "Choice 2"),
    ("text.bindings_dialogue.choice_3", "Choice 3"),
    ("text.bindings_dialogue.choice_4", "Choice 4"),
    ("text.bindings_dialogue.choice_5", "Choice 5"),
    ("text.bindings_dialogue.choice_6", "Choice 6"),
    ("text.bindings_dialogue.choice_7", "Choice 7"),
    ("text.bindings_dialogue.choice_8", "Choice 8"),
    ("text.bindings_dialogue.choice_9", "Choice 9"),
    ("text.bindings_dialogue.skip", "Skip line"),
    ("text.bindings_dialogue.log", "Conversation log"),
    // Input names other than the OS's key names.
    ("text.input_key", "Key {code}"),
    ("text.input_key_pair", "{negative} / {positive}"),
    ("text.input_keys", "{up} {left} {down} {right}"),
    ("text.input_mouse_left", "Left mouse button"),
    ("text.input_mouse_middle", "Middle mouse button"),
    ("text.input_mouse_right", "Right mouse button"),
    ("text.input_mouse_x1", "Mouse button 4"),
    ("text.input_mouse_x2", "Mouse button 5"),
    ("text.input_wheel_up", "Wheel up"),
    ("text.input_wheel_down", "Wheel down"),
    ("text.input_mouse_motion", "Mouse"),
    ("text.input_wheel", "Wheel"),
    ("text.input_button_south", "South button"),
    ("text.input_button_east", "East button"),
    ("text.input_button_west", "West button"),
    ("text.input_button_north", "North button"),
    ("text.input_button_back", "Back button"),
    ("text.input_button_guide", "Guide button"),
    ("text.input_button_start", "Start button"),
    ("text.input_button_leftstick", "Left stick button"),
    ("text.input_button_rightstick", "Right stick button"),
    ("text.input_button_leftshoulder", "Left shoulder"),
    ("text.input_button_rightshoulder", "Right shoulder"),
    ("text.input_button_dpadup", "D-pad up"),
    ("text.input_button_dpaddown", "D-pad down"),
    ("text.input_button_dpadleft", "D-pad left"),
    ("text.input_button_dpadright", "D-pad right"),
    ("text.input_button_misc1", "Misc button"),
    ("text.input_button_rightpaddle1", "Right paddle 1"),
    ("text.input_button_leftpaddle1", "Left paddle 1"),
    ("text.input_button_rightpaddle2", "Right paddle 2"),
    ("text.input_button_leftpaddle2", "Left paddle 2"),
    ("text.input_axis_leftx", "Left stick X"),
    ("text.input_axis_lefty", "Left stick Y"),
    ("text.input_axis_rightx", "Right stick X"),
    ("text.input_axis_righty", "Right stick Y"),
    ("text.input_axis_lefttrigger", "Left trigger"),
    ("text.input_axis_righttrigger", "Right trigger"),
    ("text.input_stick_left", "Left stick"),
    ("text.input_stick_right", "Right stick"),
    ("text.input_direction_up", "up"),
    ("text.input_direction_down", "down"),
    ("text.input_direction_left", "left"),
    ("text.input_direction_right", "right"),
    ("text.input_stick_direction", "{stick} {direction}"),
    ("text.input_dpad", "D-pad"),
    ("text.input_joystick_button", "Joystick button {index}"),
    ("text.input_joystick_axis", "Joystick axis {index}"),
    (
        "text.input_joystick_hat",
        "Joystick hat {index} {direction}",
    ),
    // Save and load.
    ("text.saves_save_title", "Save"),
    ("text.saves_load_title", "Load"),
    ("text.saves_new", "New save"),
    ("text.saves_others", "Other playthroughs"),
    ("text.saves_back", "Back"),
    ("text.saves_yes", "Yes"),
    ("text.saves_no", "No"),
    ("text.saves_manual", "Save"),
    ("text.saves_quick", "Quicksave"),
    ("text.saves_auto", "Autosave"),
    ("text.saves_played", "{hours}:{minutes}"),
    ("text.saves_date", "{year}-{month}-{day} {hour}:{minute}"),
    ("text.saves_invalid", "Invalid save"),
    ("text.saves_delete", "Delete this file?"),
    ("text.saves_replace", "Replace this save?"),
    (
        "text.saves_mods",
        "This save was made with other mods. Load it?",
    ),
    ("text.saves_file", "File"),
    ("text.saves_mod_added", "Added"),
    ("text.saves_mod_removed", "Removed"),
    ("text.saves_mod_moved", "Moved"),
    ("text.saves_mod_updated", "Updated"),
    ("text.saves_mod_versions", "{id} {saved} -> {active}"),
    ("text.saves_checking", "Checking the save…"),
    ("text.saves_check_failed", "The save can't be loaded"),
    ("text.saves_unreadable", "The file can't be read."),
    ("text.saves_not_a_save", "This file isn't a save."),
    ("text.saves_damaged", "The save is damaged."),
    (
        "text.saves_other_game",
        "This save belongs to another game.",
    ),
    (
        "text.saves_newer",
        "This save comes from a newer version of the game.",
    ),
    (
        "text.saves_too_old",
        "This save comes from a version too old to load.",
    ),
    (
        "text.saves_region_gone",
        "The place this save was made in no longer exists.",
    ),
    (
        "text.saves_migration_failed",
        "This save can't be brought up to this version of the game.",
    ),
    (
        "text.saves_internal",
        "An error in the game keeps this save from loading.",
    ),
    // Inventory.
    ("text.inventory_title", "Inventory"),
    ("text.inventory_all", "All"),
    ("text.inventory_use", "Use"),
    ("text.inventory_equip", "Equip"),
    ("text.inventory_unequip", "Unequip"),
    ("text.inventory_drop", "Drop"),
    ("text.inventory_up", "Up"),
    ("text.inventory_close", "Close"),
    ("text.inventory_move", "Move"),
    ("text.inventory_move_count", "Move some"),
    ("text.inventory_move_all", "Move all"),
    ("text.inventory_cancel", "Cancel"),
    ("text.inventory_equipped", "Equipped"),
    ("text.inventory_count", "{count}"),
    // Dialogue.
    ("text.dialogue_continue", "Continue"),
    ("text.dialogue_log", "Log"),
    ("text.dialogue_player", "You"),
    ("text.dialogue_option", "{number}. {text}"),
    // Boot's mod cook.
    ("text.boot_mods", "Preparing mods"),
    ("text.boot_progress", "{name}: {done} of {total} files"),
    ("text.boot_skip", "Start without these mods"),
    (
        "text.boot_skipping",
        "Starting without the mods still being prepared",
    ),
    // Mod list.
    ("text.mods_title", "Mods"),
    ("text.mods_conflicts", "Conflicts"),
    ("text.mods_back", "Back"),
    ("text.mods_running", "Running"),
    ("text.mods_inactive", "Inactive"),
    ("text.mods_missing", "Not installed"),
    ("text.mods_broken", "Broken"),
    ("text.mods_disabled", "Disabled"),
    ("text.mods_skipped", "Skipped this run"),
    ("text.mods_on", "On"),
    ("text.mods_off", "Off"),
    ("text.mods_up", "Move up"),
    ("text.mods_down", "Move down"),
    (
        "text.mods_next_start",
        "Changes take effect at the next start",
    ),
    (
        "text.mods_versions",
        "Made for game version {made_for}; this is {running}",
    ),
    ("text.mods_pair", "{earlier} and {later}"),
    (
        "text.mods_count",
        "{count, plural, one {# conflict} other {# conflicts}}",
    ),
    ("text.mods_conflict_entry", "{kind} {entry}: {path}"),
    (
        "text.mods_conflict_whole",
        "{kind} {entry}: the whole entry",
    ),
    ("text.mods_conflict_asset", "Asset {path}"),
];

#[cfg(test)]
pub(crate) mod tests;
