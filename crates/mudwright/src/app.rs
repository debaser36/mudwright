//! The game process: startup order, the main loop over the platform, and the end of Exit
//! (ENG-PLAT, File system paths; ENG-LOOP, Frame sequence and Exit; ENG-ARCH, Test hooks).

use std::ffi::OsString;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mudwright_assets::{ShippedPackage, open_shipped};
use mudwright_audio::{Audio, MixConfig};
use mudwright_content::{
    KindRegistry, LogicRegistry, ModList, ModSetup, ModState, NoValues, StoredList, bindings_kind,
    cook_content_mode, installed_voices_in, store_mod_list,
};
use mudwright_core::logging::{self, LogConfig, LogSink};
use mudwright_core::{Timers, WorkerPool, crash};
use mudwright_platform::{
    ActionRegistry, ActionSetId, AudioOut, AudioSource, Bindings, Dirs, Environment, FramePacer,
    GameDir, InputMapper, InstanceLock, Options, OutputConfig, Platform, PlatformError,
    PlatformEvent, WindowConfig, scancode_from_name, sleep_until,
};

use mudwright_screens::{
    BOOT_SCREEN, CLOSE_CONFIRM_SCREEN, CRASH_NOTICE_SCREEN, DialogueActions, FrameReadout,
    InventorySetup, LocalizerTexts, MAIN_MENU_SCREEN, MenuActions, MenuRequest, MenuSetup,
    ModListView, NavRepeat, Rebinding, SETTINGS_FILE, SaveScreenSetup, ScreenDecl, ScreenInput,
    Screens, Settings, ShownTexts, SubtitleSetup, Views, register_boot_screen,
    register_dialogue_screen, register_inventory_screen, register_menu_screens,
    register_mod_list_screens, register_notification_screen, register_performance_overlay,
    register_rebinding_screens, register_save_screens, register_settings_screens,
    register_subtitle_screen,
};
use mudwright_ui::Viewport;
use mudwright_world::dialogue::{DialogueSettings, LineAdvance};

use crate::audio::{AudioStateSettings, audio_mode};
use crate::boot_mods::{BootMods, start_at_boot, take_in};
use crate::content::{DevContent, content_bindings, entry_bindings, touches_bindings};
use crate::debug_panic::{self, PanicThread, PanickingSource};
use crate::dev_mods::{MODS_OPTION, find_dev_mods, run_dev_mods, take_mods_option};
use crate::edit_entry::{EDITOR_BUILT, boot_request, editor_request, take_editor_option};
use crate::events::{EventCx, EventHandler, pass_events};
use crate::exit::{CloseAction, CloseRequests, ExitLifecycle, ExitReport, ExitStep};
use crate::localization::{Localization, register_language_settings};
use crate::player_settings::{PlayerSettings, SettingTargets, register_engine_settings};
use crate::runner::{DEVELOPMENT, FrameSteps, Runner, TickCx};
use crate::startup::{StartupMessages, StartupTranslation, engine_export_texts};
use crate::states::{FatalError, Request, StateId, States};
use crate::timing::TickSettings;

/// The game's simulation: called once per tick.
pub type Simulation = Box<dyn FnMut(&mut TickCx<'_>)>;

/// A game's close handler (ENG-PLAT, OS events): called with the screens for a close
/// request, it opens a screen that answers with [`MenuRequest::Quit`] or
/// [`MenuRequest::DismissClose`].
pub type CloseHandler = Box<dyn FnMut(&mut Screens)>;

/// The close handler that asks the player to confirm with the engine's close confirmation.
pub fn confirm_close() -> CloseHandler {
    Box::new(|screens| screens.open(CLOSE_CONFIRM_SCREEN))
}

/// What a game registers with the engine.
pub struct Game {
    /// The one directory name of the game (ENG-PLAT, File system paths).
    pub dir: GameDir,
    /// The game's name, the window title.
    pub title: String,
    /// The game's version, which crash reports name (ENG-ARCH, Error handling and panics).
    pub version: String,
    /// The default language's BCP 47 tag: the language of inline text in the game's
    /// content and code (ENG-LOC, Languages). English unless the game sets another.
    pub default_language: String,
    /// The `engine` root's translations the startup messages use, compiled in with
    /// [`startup_translations!`](crate::startup_translations) (ENG-PLAT-053).
    pub startup_translations: Vec<StartupTranslation>,
    /// The timing settings.
    pub tick: TickSettings,
    /// The actions and action sets, the engine's menu set included.
    pub registry: ActionRegistry,
    /// The menu action set, which the engine registers (ENG-UI, Navigation).
    pub menu: MenuActions,
    /// The dialogue action set, which the engine registers (ENG-UI, Default screens,
    /// Dialogue).
    pub dialogue_actions: DialogueActions,
    /// The default bindings when the data content holds no `bindings` entry.
    pub bindings: Bindings,
    /// The play-test action set, which the engine registers (ENG-EDIT, Play tests).
    #[cfg(feature = "editor")]
    pub play_test_actions: crate::PlayTestActions,
    /// The debug console and debug views, where engine and game crates register their
    /// commands and views (ENG-DIAG, Debug views and the debug console).
    #[cfg(feature = "devtools")]
    pub devtools: crate::DevTools,
    /// The action sets the rebinding screen lists, in order (ENG-UI, Rebinding).
    pub rebindable: Vec<ActionSetId>,
    /// The application states.
    pub states: States,
    /// The screens, which the states and one another open by name (ENG-UI, Screens and
    /// focus).
    pub screens: Screens,
    /// The simulation.
    pub simulation: Simulation,
    /// The close handler; without one, a close request requests Exit (ENG-PLAT-033).
    pub close_handler: Option<CloseHandler>,
    /// The handler of the window and device events, such as focus loss, if any.
    pub on_event: Option<EventHandler>,
    /// The packages the game ships, opened at Boot from the install directory.
    pub packages: Vec<ShippedPackage>,
    /// The data content kinds, the engine's included.
    pub content_kinds: KindRegistry,
    /// The query functions and effect types content may name.
    pub logic: LogicRegistry,
    /// The data content sources a development build loads and hot reloads, if any.
    pub content_sources: Option<std::path::PathBuf>,
    /// The mod directories the game registers, its reserved mod IDs, and whether new mods
    /// start active (ENG-MOD, Installing and finding mods). The engine fills in the user data
    /// directory at Boot.
    pub mods: ModSetup,
    /// The dialogue settings; the leave text has no default (ENG-DLG-057).
    pub dialogue: DialogueSettings,
    /// What plays across application states (ENG-AUD, Application states).
    pub audio: AudioStateSettings,
    /// The player settings, the engine's registered; a game registers its own here, and the
    /// settings screen shows them (ENG-UI, Settings mechanism).
    pub settings: Settings<SettingTargets>,
}

impl Game {
    /// A game with the default timing, only the menu and dialogue actions, the built-in
    /// states, the engine's default screens and player settings, and an empty simulation.
    pub fn new(dir: &str, title: &str) -> Self {
        let mut registry = ActionRegistry::new();
        let menu = MenuActions::register(&mut registry);
        let dialogue_actions = DialogueActions::register(&mut registry);
        #[cfg(feature = "editor")]
        let play_test_actions = crate::PlayTestActions::register(&mut registry);
        #[cfg(feature = "devtools")]
        let devtools = crate::DevTools::register(&mut registry);
        let bindings = Bindings::new(&registry);
        let mut screens = Screens::new();
        // A game registers the menus again with its function that decides whether saving is
        // allowed.
        register_menu_screens(&mut screens, &[menu.set], MenuSetup::default());
        register_settings_screens(&mut screens, &[menu.set]);
        register_rebinding_screens(&mut screens, &[menu.set]);
        register_notification_screen(&mut screens);
        register_performance_overlay(&mut screens);
        // A game registers the subtitle overlay again with its bark subtitle distance.
        register_subtitle_screen(&mut screens, SubtitleSetup::default());
        // A game registers the inventory again with its tabs, columns, and detail lines.
        let inventory = ScreenDecl::modal().sets(vec![menu.set]).pausing();
        register_inventory_screen(&mut screens, inventory, InventorySetup::default());
        // A game registers the dialogue screen again to make it not pause (ENG-DLG-017).
        let dialogue = ScreenDecl::modal()
            .sets(vec![menu.set, dialogue_actions.set])
            .pausing();
        register_dialogue_screen(&mut screens, dialogue, dialogue_actions);
        // A game registers the save and load screens again with its lines, such as location.
        let saves = ScreenDecl::modal().sets(vec![menu.set]);
        register_save_screens(&mut screens, saves, SaveScreenSetup::default());
        register_mod_list_screens(&mut screens, ScreenDecl::modal().sets(vec![menu.set]));
        register_boot_screen(&mut screens, &[menu.set]);
        let mut states = States::new();
        states.set_screens(StateId::BOOT, &[BOOT_SCREEN]);
        states.set_screens(StateId::MAIN_MENU, &[MAIN_MENU_SCREEN]);
        let mut settings = Settings::new();
        if let Err(e) = register_engine_settings(&mut settings) {
            unreachable!("the engine's settings are valid: {e}");
        }
        Self {
            dir: GameDir::new(dir),
            title: title.to_owned(),
            version: "unversioned".to_owned(),
            default_language: "en".to_owned(),
            startup_translations: Vec::new(),
            tick: TickSettings::default(),
            registry,
            menu,
            dialogue_actions,
            bindings,
            #[cfg(feature = "editor")]
            play_test_actions,
            #[cfg(feature = "devtools")]
            devtools,
            rebindable: Vec::new(),
            states,
            screens,
            simulation: Box::new(|_| {}),
            close_handler: None,
            on_event: None,
            packages: Vec::new(),
            content_kinds: KindRegistry::with_engine_kinds(),
            logic: LogicRegistry::new(),
            content_sources: None,
            mods: ModSetup::default(),
            dialogue: DialogueSettings::default(),
            audio: AudioStateSettings::default(),
            settings,
        }
    }
}

/// Checks the game settings that have no default, at startup: an error naming the first
/// one unset, or a line reporting every setting (ENG-DLG-057).
pub fn game_settings(game: &Game) -> Result<String, String> {
    let d = &game.dialogue;
    let Some(leave) = &d.leave_text else {
        return Err(
            "the dialogue setting `leave text` isn't set: a game sets it at registration"
                .to_owned(),
        );
    };
    let advance = match d.advance {
        LineAdvance::Wait => "wait",
        LineAdvance::Auto => "advance on its own",
    };
    Ok(format!(
        "dialogue settings: detention {}, conversation distance {} m, line advance {advance}, \
         reading time {} s + {} s per character, leave text `{leave}`",
        if d.detention { "on" } else { "off" },
        d.distance,
        d.reading_base,
        d.reading_per_char,
    ))
}

/// The option that turns the test hooks on (ENG-ARCH-040).
pub const TEST_HOOKS: &str = "--test-hooks";

/// The test hooks of a run, which do nothing unless [`TEST_HOOKS`] is given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TestHooks {
    /// Whether the hooks are on.
    pub active: bool,
    /// Window creation fails (ENG-PLAT-046).
    pub fail_window: bool,
    /// The gamepad subsystem fails to initialize (ENG-PLAT-065).
    pub fail_gamepads: bool,
    /// Exit is requested at this frame, and Exit's reports are confirmed in the player's
    /// place.
    pub quit_at_frame: Option<u64>,
    /// A close request, as from the window's close button, is read at each of these frames,
    /// once per entry.
    pub close_at_frames: Vec<u64>,
    /// A debug command that panics on purpose at this frame.
    pub panic_at_frame: Option<u64>,
    /// A debug command that panics on purpose on a thread at a frame (ENG-ARCH-004).
    pub panic_on: Option<(PanicThread, u64)>,
    /// This many numbered lines are logged at Boot, to fill the log's ring buffer.
    pub log_lines: Option<u64>,
    /// Extra required packages, by file name, to test missing ones (ENG-LOOP-048).
    pub require_packages: Vec<String>,
    /// Another data content source root, to hot reload a copy (ENG-PLAT-017).
    pub content_root: Option<String>,
    /// The seed of the tagging command's tag source, so it draws known tags (ENG-DLG-008).
    pub tag_seed: Option<u64>,
    /// The log file can't be opened at start (ENG-CORE-046).
    pub unwritable_log: bool,
    /// The log file becomes unwritable at this frame (ENG-CORE-046).
    pub unwritable_log_at_frame: Option<u64>,
    /// Keys, by SDL's scancode name, pressed through SDL's event queue at a frame and
    /// released at the next.
    pub keys_at_frames: Vec<(u64, String)>,
    /// Screens whose drawn texts are logged whenever they change, to see what a screen shows.
    pub log_texts: Vec<String>,
    /// Keys, as `keys_at_frames` names them, each pressed once after a screen first shows a
    /// text holding the given one: screen, text, and key. Keys due at once are pressed one
    /// after another, in the order given.
    pub keys_on_texts: Vec<(String, String, String)>,
    /// A development build boots as a release build does: no content from sources, and the
    /// mods cooked (ENG-MOD, Cooking mods).
    pub release: bool,
    /// No crash notice is shown, for tests whose runs end killed and so leave lost reports
    /// (ENG-DIAG-005).
    pub no_crash_notice: bool,
    /// The crash helper's start fails (ENG-DIAG-020).
    pub fail_crash_helper: bool,
    /// The crash helper stops answering from this frame, as if suspended (ENG-DIAG-020).
    pub stall_crash_helper_at_frame: Option<u64>,
    /// A debug command blocks the main thread at a frame for some seconds (ENG-DIAG-002).
    pub block_at_frame: Option<(u64, u64)>,
    /// The system seems suspended for 60 s at this frame (ENG-DIAG-002).
    pub suspend_at_frame: Option<u64>,
    /// A debug command crashes the main thread at this frame without a panic (ENG-DIAG-001).
    pub crash_at_frame: Option<(u64, crash::DebugCrash)>,
    /// A fatal error is forced at this frame, which Exit shows in a message box.
    pub fatal_at_frame: Option<u64>,
    /// Each native message box stays open this many seconds, as if the player left it open.
    pub hold_message_box: Option<u64>,
    /// The hook options given without [`TEST_HOOKS`], ignored.
    pub ignored: Vec<String>,
}

impl TestHooks {
    /// Takes the hook options out of the arguments, returning the others.
    pub fn parse(args: Vec<OsString>) -> (Self, Vec<OsString>) {
        let mut hooks = Self::default();
        let mut given = Vec::new();
        let mut rest = Vec::new();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let Some(text) = arg.to_str().map(str::to_owned) else {
                rest.push(arg);
                continue;
            };
            let mut number = || {
                args.next()
                    .and_then(|v| v.to_str().and_then(|v| v.parse::<u64>().ok()))
            };
            match text.as_str() {
                TEST_HOOKS => hooks.active = true,
                "--test-fail-window" => hooks.fail_window = true,
                "--test-fail-gamepads" => hooks.fail_gamepads = true,
                "--test-quit-at-frame" => hooks.quit_at_frame = number(),
                "--test-panic-at-frame" => hooks.panic_at_frame = number(),
                "--test-close-at-frame" => hooks.close_at_frames.extend(number()),
                "--test-tag-seed" => hooks.tag_seed = number(),
                "--test-unwritable-log" => hooks.unwritable_log = true,
                "--test-unwritable-log-at-frame" => hooks.unwritable_log_at_frame = number(),
                "--test-key-at-frame" => {
                    let frame = number();
                    let key = args.next().and_then(|v| v.into_string().ok());
                    if let (Some(frame), Some(key)) = (frame, key) {
                        hooks.keys_at_frames.push((frame, key));
                    }
                }
                "--test-key-on-text" => {
                    let mut text = || args.next().and_then(|v| v.into_string().ok());
                    if let (Some(screen), Some(shown), Some(key)) = (text(), text(), text()) {
                        hooks.keys_on_texts.push((screen, shown, key));
                    }
                }
                "--test-release" => hooks.release = true,
                "--test-fail-crash-helper" => hooks.fail_crash_helper = true,
                "--test-no-crash-notice" => hooks.no_crash_notice = true,
                "--test-stall-crash-helper-at-frame" => {
                    hooks.stall_crash_helper_at_frame = number();
                }
                "--test-block-at-frame" => {
                    if let (Some(frame), Some(seconds)) = (number(), number()) {
                        hooks.block_at_frame = Some((frame, seconds));
                    }
                }
                "--test-suspend-at-frame" => hooks.suspend_at_frame = number(),
                "--test-crash-at-frame" => {
                    let frame = number();
                    let kind = args
                        .next()
                        .and_then(|v| v.to_str().and_then(crash::DebugCrash::from_name));
                    if let (Some(frame), Some(kind)) = (frame, kind) {
                        hooks.crash_at_frame = Some((frame, kind));
                    }
                }
                "--test-fatal-at-frame" => hooks.fatal_at_frame = number(),
                "--test-log-lines" => hooks.log_lines = number(),
                "--test-panic-at-frame-on" => {
                    let frame = number();
                    let thread = args
                        .next()
                        .and_then(|v| v.to_str().and_then(PanicThread::from_name));
                    if let (Some(frame), Some(thread)) = (frame, thread) {
                        hooks.panic_on = Some((thread, frame));
                    }
                }
                "--test-hold-message-box" => hooks.hold_message_box = number(),
                "--test-require-package" => {
                    if let Some(name) = args.next().and_then(|v| v.into_string().ok()) {
                        hooks.require_packages.push(name);
                    }
                }
                "--test-content-root" => {
                    hooks.content_root = args.next().and_then(|v| v.into_string().ok());
                }
                "--test-log-texts" => {
                    if let Some(screen) = args.next().and_then(|v| v.into_string().ok()) {
                        hooks.log_texts.push(screen);
                    }
                }
                _ => {
                    rest.push(arg);
                    continue;
                }
            }
            if text != TEST_HOOKS && !given.contains(&text) {
                given.push(text);
            }
        }
        if !hooks.active {
            hooks = Self {
                ignored: given,
                ..Self::default()
            };
        }
        (hooks, rest)
    }
}

/// The directory the log sink writes to: the user data directory, or with the
/// unwritable-log hook a path below a file, which no directory can be created at.
fn log_dir(user_data: &std::path::Path, hooks: &TestHooks) -> std::path::PathBuf {
    if !hooks.unwritable_log {
        return user_data.to_owned();
    }
    let blocked = user_data.join("log-blocked-by-a-test-hook");
    if let Err(e) = std::fs::write(&blocked, b"") {
        eprintln!("test hook: can't block the log directory: {e}");
    }
    blocked.join("log")
}

/// The folder of the user data directory that holds crash and hang reports (ENG-DIAG, Crash
/// reports).
pub const CRASH_REPORTS: &str = "crash-reports";

/// Opens the crash report folder in the OS's file manager (ENG-DIAG-005). With the test hooks,
/// it only logs that it would, so test runs start no file manager.
fn open_crash_reports(reports: &std::path::Path, hooks: &TestHooks) {
    if hooks.active {
        log::info!("test hook: opens the folder {}", reports.display());
        return;
    }
    // The folder may be gone if the player deleted it meanwhile.
    if let Err(e) = std::fs::create_dir_all(reports) {
        log::warn!("can't create the folder {}: {e}", reports.display());
    }
    match mudwright_platform::open_folder(reports) {
        Ok(()) => log::info!("opened the folder {}", reports.display()),
        Err(e) => log::warn!("can't open the folder {}: {e}", reports.display()),
    }
}

/// The command that starts the crash helper: the game executable, or with the failing-helper
/// hook a file that doesn't exist.
fn helper_command(user_data: &std::path::Path, hooks: &TestHooks) -> std::process::Command {
    if hooks.fail_crash_helper {
        return std::process::Command::new(user_data.join("no-crash-helper-by-a-test-hook"));
    }
    std::process::Command::new(std::env::current_exe().unwrap_or_default())
}

/// The crash report's mod section before the mod list has been read (ENG-ARCH, Error
/// handling and panics).
const MODS_NOT_READ: &str = "the mod list has not been read yet";

/// The crash report's mod list: the mods this run loads, numbered in load order.
fn active_mods(list: &ModList) -> String {
    let lines: Vec<String> = list
        .entries
        .iter()
        .filter(|e| e.state == ModState::Ready)
        .filter_map(|e| e.id.as_deref())
        .enumerate()
        .map(|(i, id)| format!("{}. {id}", i + 1))
        .collect();
    if lines.is_empty() {
        "none".to_owned()
    } else {
        lines.join("\n")
    }
}

/// The crash report's build version: the game's version, the kind of build, and the engine's
/// version.
fn build_version(game: &str) -> String {
    let kind = if DEVELOPMENT {
        "development"
    } else if cfg!(feature = "profiler") {
        "profiling"
    } else {
        "release"
    };
    let engine = env!("CARGO_PKG_VERSION");
    format!("{game} ({kind} build, engine {engine})")
}

/// The running crash helper, told of the clean exit when the run ends.
struct HelperRun;

impl Drop for HelperRun {
    fn drop(&mut self) {
        crash::stop_helper();
    }
}

/// A native message box; the hang watch doesn't count the time it is open (ENG-DIAG, Crash
/// reports).
fn show_error_box(title: &str, message: &str) -> bool {
    let _pause = crash::pause_hang_watch();
    mudwright_platform::show_error_box(title, message)
}

/// Runs the game with the process's arguments and returns its exit code. The game's binary
/// installs [`Allocator`](crate::Allocator) as its global allocator, so a failed allocation
/// leaves a crash report on Windows too (ENG-DIAG-001).
pub fn run(game: Game) -> i32 {
    run_with_args(game, std::env::args_os().skip(1).collect())
}

/// A fatal environment error before the log file opens: standard error and the native
/// message box, which can't be shown without a display server. The message is in the
/// language the settings file at `settings` saves, if there is one (ENG-PLAT-053).
fn fatal_early(game: &Game, settings: Option<&std::path::Path>, error: &PlatformError) -> i32 {
    let messages =
        StartupMessages::for_start(settings, &game.default_language, &game.startup_translations);
    let text = messages.platform_error(error);
    eprintln!("{}: {text}", game.title);
    show_error_box(&game.title, &text);
    1
}

/// The command line of cook mode for data content: `--cook-content <root> <package>`.
pub const COOK_CONTENT: &str = "--cook-content";

/// Cook mode for data content: validates the root and writes the package, or reports every
/// error on standard error and exits with code 1, writing nothing (ENG-DATA-008).
fn cook_mode(game: &Game, args: &[OsString]) -> i32 {
    let [root, package] = args else {
        eprintln!("usage: {COOK_CONTENT} <content root> <package>");
        return 2;
    };
    match cook_content_mode(
        std::path::Path::new(root),
        &game.content_kinds,
        &game.logic,
        std::path::Path::new(package),
    ) {
        Ok(count) => {
            println!("cooked {count} entries");
            print_reports(game, std::path::Path::new(root));
            0
        }
        Err(e) => {
            eprint!("{e}");
            1
        }
    }
}

/// The command line of the tagging command: `--tag-lines <content root>` (ENG-DLG, Line
/// tags and voice).
pub const TAG_LINES: &str = "--tag-lines";

/// The tagging command: gives every untagged line, choice, and menu of the root's dialogue
/// files a tag, and writes each changed file atomically.
fn tag_mode(args: &[OsString]) -> i32 {
    let (hooks, args) = TestHooks::parse(args.to_vec());
    let [root] = args.as_slice() else {
        eprintln!("usage: {TAG_LINES} <content root>");
        return 2;
    };
    let root = std::path::Path::new(root);
    let files = match mudwright_content::read_root(root) {
        Ok(files) => files,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let seed = hooks.tag_seed.unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64)
            ^ u64::from(std::process::id())
    });
    let mut draw = mudwright_world::dialogue::tag_source(seed);
    match mudwright_world::dialogue::tag_lines(&files, &mut draw) {
        Ok(tagged) => {
            for (name, text) in &tagged.files {
                let target = root.join(name);
                if let Err(e) =
                    mudwright_platform::replace_file(&target, text.as_bytes(), &mut |_| {}, None)
                {
                    eprintln!("can't write {}: {e}", target.display());
                    return 1;
                }
            }
            println!(
                "{} tags added, {} files changed",
                tagged.added,
                tagged.files.len()
            );
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// The command line of the export command: `--export-text <content root> [<mod ID>]`
/// (ENG-LOC, Exchange format). Without a mod ID, the root is the game's.
pub const EXPORT_TEXT: &str = "--export-text";

/// The export command: refreshes the root's PO files and templates from its
/// default-language messages, and for the game's root the `engine` root's too, writing each
/// changed file atomically.
fn export_mode(game: &Game, args: &[OsString]) -> i32 {
    let (root, mod_id) = match args {
        [root] => (root, None),
        [root, id] => (root, id.to_str()),
        _ => {
            eprintln!("usage: {EXPORT_TEXT} <content root> [<mod ID>]");
            return 2;
        }
    };
    let root = std::path::Path::new(root);
    let read = mudwright_content::read_root(root)
        .and_then(|sources| Ok((sources, mudwright_content::read_lang_files(root)?)));
    let (sources, lang_files) = match read {
        Ok(read) => read,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let engine = engine_export_texts();
    let exported = mudwright_content::export_root(
        &sources,
        &lang_files,
        &game.content_kinds,
        mod_id.unwrap_or(mudwright_content::GAME_ROOT),
        &game.default_language,
        mod_id.is_none().then_some(engine.as_slice()),
        &mudwright_content::po_date(now),
    );
    let files = match exported {
        Ok(files) => files,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    for (name, text) in &files {
        let target = root.join(name);
        let written = target
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .map_err(|e| e.to_string())
            .and_then(|()| {
                mudwright_platform::replace_file(&target, text.as_bytes(), &mut |_| {}, None)
                    .map_err(|e| e.to_string())
            });
        if let Err(e) = written {
            eprintln!("can't write {}: {e}", target.display());
            return 1;
        }
    }
    println!("{} translation files changed", files.len());
    0
}

/// The process RAM budget the region reports check the worst case against (ENG-GOAL,
/// Budgets).
pub const RAM_BUDGET: u64 = 6 << 30;

/// Prints the cook's warnings, which don't fail it: character entries whose clip sets lack
/// locomotion cues (ENG-ANIM-041), and each region's areas with their sizes and the
/// worst-case loaded set (ENG-WORLD-012). Asset sizes are their source files' sizes until
/// cooked sizes reach the content cook.
fn print_reports(game: &Game, root: &std::path::Path) {
    let Ok(files) = mudwright_content::read_root(root) else {
        return;
    };
    let validated = mudwright_content::validate(&files, &game.content_kinds, &game.logic);
    for warning in mudwright_world::animation::clip_set_warnings(validated.entries.values()) {
        println!("warning: {warning}");
    }
    let tables =
        mudwright_world::area_tables(validated.entries.values(), &mudwright_world::NoBounds);
    let size = |path: &str| std::fs::metadata(root.join(path)).map_or(0, |m| m.len());
    for table in tables.values() {
        print!(
            "{}",
            mudwright_world::region_report(table, &tables, &size, RAM_BUDGET)
        );
    }
}

/// Runs the game with the given arguments and returns its exit code.
pub fn run_with_args(mut game: Game, args: Vec<OsString>) -> i32 {
    // The game executable started as its own crash helper does nothing else (ADR-0032).
    if let Some(code) = crash::run_helper_if_asked() {
        return i32::from(code != std::process::ExitCode::SUCCESS);
    }
    // The engine's content kinds that need the game's registrations.
    game.content_kinds
        .register(bindings_kind(Arc::new(game.registry.clone())));
    mudwright_world::register_world_kinds(
        &mut game.content_kinds,
        Arc::new(mudwright_world::NoBounds),
    );
    if args.first().is_some_and(|a| a == COOK_CONTENT) {
        return cook_mode(&game, &args[1..]);
    }
    if args.first().is_some_and(|a| a == TAG_LINES) {
        return tag_mode(&args[1..]);
    }
    if args.first().is_some_and(|a| a == EXPORT_TEXT) {
        return export_mode(&game, &args[1..]);
    }
    // Startup order (ENG-PLAT, File system paths): options, directories, lock, log.
    let (options, rest) = match Options::parse(args) {
        Ok(parsed) => parsed,
        Err(e) => return fatal_early(&game, None, &e),
    };
    // Render's `--vsync` overrides the vsync setting for one run (ENG-REN, Presentation).
    let (render_options, rest) = match mudwright_render::Options::parse(rest) {
        Ok(parsed) => parsed,
        Err(e) => {
            eprintln!("{}: {e}", game.title);
            show_error_box(&game.title, &e.to_string());
            return 1;
        }
    };
    let (editor_option, rest) = take_editor_option(rest);
    let (mods_option, rest) = take_mods_option(rest);
    let (hooks, _rest) = TestHooks::parse(rest);
    let dirs = match Environment::with_process(|env| {
        Ok(Dirs::resolve(&game.dir, options.user_data.as_deref(), env))
    }) {
        Ok(Ok(dirs)) => dirs,
        Ok(Err(e)) => return fatal_early(&game, None, &e),
        Err(e) => {
            eprintln!("{}: can't find the executable's folder: {e}", game.title);
            return 1;
        }
    };
    let settings_path = dirs.user_data.join(SETTINGS_FILE);
    if let Err(e) = dirs.create() {
        return fatal_early(&game, Some(&settings_path), &e);
    }
    let _lock = match InstanceLock::acquire(&dirs.user_data) {
        Ok(lock) => lock,
        Err(e) => return fatal_early(&game, Some(&settings_path), &e),
    };
    let sink = LogSink::start(LogConfig::new(log_dir(&dirs.user_data, &hooks), false));
    logging::install(sink.clone());
    // Step 4 has the user data directory: the crash helper starts, so a crash during the rest
    // of Boot is caught (ENG-DIAG, Crash reports).
    let reports = dirs.user_data.join(CRASH_REPORTS);
    crash::install_panic_hook(sink.clone(), &reports);
    let _helper = crash::start_helper(helper_command(&dirs.user_data, &hooks), &reports, &sink)
        .ok()
        .map(|()| HelperRun);
    // In a development or profiling build, the profiler listens from here on, so a viewer can
    // connect during Boot (ENG-DIAG, Full profiler); in other builds this is nothing.
    mudwright_core::profiler::start();
    // A report from an earlier run that the player hasn't been told about, told over the
    // first main menu (ENG-DIAG-005).
    let mut unseen_report = crash::unseen_report(&reports).filter(|_| !hooks.no_crash_notice);
    // The report sections a crash report names (ENG-DIAG, Crash reports).
    crash::register_section("Build version", build_version(&game.version));
    let mods_section = crash::register_section("Active mods", MODS_NOT_READ);
    let state_section = crash::register_section("Application state", "boot");
    for option in &hooks.ignored {
        log::warn!("ignored the test hook `{option}`: `{TEST_HOOKS}` isn't given");
    }
    if let Some(n) = hooks.log_lines {
        for i in 1..=n {
            log::info!("test hook: line {i} of {n}");
        }
    }
    log::info!("user data: {}", dirs.user_data.display());
    match game_settings(&game) {
        Ok(report) => log::info!("{report}"),
        Err(e) => {
            log::error!("{e}");
            eprintln!("{}: {e}", game.title);
            show_error_box(&game.title, &e);
            sink.flush();
            return 1;
        }
    }

    let mut pool: WorkerPool<()> = WorkerPool::new();
    let config = WindowConfig {
        title: game.title.clone(),
        fail_window_creation: hooks.fail_window,
        fail_gamepad_subsystem: hooks.fail_gamepads,
        ..WindowConfig::default()
    };
    let mut platform = match Platform::init(&config) {
        Ok(p) => p,
        Err(e) => {
            let messages = StartupMessages::for_start(
                Some(&settings_path),
                &game.default_language,
                &game.startup_translations,
            );
            let text = messages.platform_error(&e);
            log::error!("{text}");
            show_error_box(&game.title, &text);
            sink.flush();
            return 1;
        }
    };

    // The audio output runs the mixer on SDL's device thread, or silently without a device
    // (ENG-AUD, Output devices). It is opened after the platform and dropped before it.
    let (mut audio, mixer) = Audio::open(MixConfig::default());
    // With the audio panic hook, the mixer is wrapped so a debug command panics inside the
    // audio callback (ENG-ARCH-004).
    let (source, panic_audio): (Box<dyn AudioSource>, _) =
        if matches!(hooks.panic_on, Some((PanicThread::Audio, _))) {
            let (source, armed) = PanickingSource::new(Box::new(mixer));
            (Box::new(source), Some(armed))
        } else {
            (Box::new(mixer), None)
        };
    let mut audio_out = AudioOut::open(&OutputConfig::default(), source);

    // Boot: the shipped packages. A required one that is missing or damaged is fatal.
    let install = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(std::path::Path::to_path_buf))
        .unwrap_or_default();
    game.packages
        .extend(hooks.require_packages.iter().map(|name| ShippedPackage {
            name: name.clone(),
            required: true,
        }));
    let mut packages = match open_shipped(&install, &game.packages) {
        Ok((stack, mismatches)) => {
            for m in mismatches {
                log::error!("{m}");
            }
            stack
        }
        Err(e) => {
            // Before content loads, so as a startup message.
            let messages = StartupMessages::for_start(
                Some(&settings_path),
                &game.default_language,
                &game.startup_translations,
            );
            let text = messages.package_error(&e);
            log::error!("{text}");
            show_error_box(&game.title, &text);
            drop(audio_out);
            drop(platform);
            sink.flush();
            return 1;
        }
    };

    // Boot: data content from sources in a development build.
    let development = DEVELOPMENT && !hooks.release;
    let kinds = Arc::new(std::mem::take(&mut game.content_kinds));
    let logic = Arc::new(std::mem::take(&mut game.logic));
    let sources = hooks
        .content_root
        .clone()
        .map(std::path::PathBuf::from)
        .or_else(|| game.content_sources.clone())
        .filter(|_| development);
    // The run's mod list, which the mod list screen shows.
    let mut mod_view = ModListView::default();
    let mut content = sources.map(|root| {
        let (mut content, errors) = DevContent::boot(&root, kinds.clone(), logic.clone());
        for e in errors {
            log::error!("{e}");
        }
        // The active mods run from sources over it (ENG-MOD, Mods in development builds).
        let mut list = find_dev_mods(&game.mods, &dirs.user_data, mods_option.ids.as_deref());
        run_dev_mods(&mut list, &mut content);
        mod_view = ModListView::new(list, None);
        mods_section.set(active_mods(mod_view.list()));
        content
    });
    if let Some(e) = &mods_option.error {
        log::error!("{e}");
    }
    if !development && mods_option.ids.is_some() {
        log::warn!("ignored `{MODS_OPTION}`: a release build runs the stored mod list");
    }
    if let Some(b) = content
        .as_ref()
        .and_then(DevContent::store)
        .and_then(|s| content_bindings(s, &game.registry))
    {
        game.bindings = b;
    }
    // Without content, they were made before the game registered its actions.
    game.bindings.cover(&game.registry);
    // The console compiles `do` and `eval` against the content, and keeps its history and
    // the debug views that are on across runs.
    #[cfg(feature = "devtools")]
    {
        let store = content.as_ref().and_then(DevContent::store);
        game.devtools.set_content(store, &kinds, logic.clone());
        game.devtools.restore(&dirs.user_data);
    }

    // The active content's languages and translations (ENG-LOC, Languages). Its language
    // settings are registered once they are known, before the settings file is read.
    let mut localization = Localization::for_content(
        &game.default_language,
        content
            .as_ref()
            .and_then(|c| Some((c.store()?, &*kinds, c.root()))),
        &logic.message_globals(),
        |declared| installed_voices_in(&packages, declared),
    );
    let os = mudwright_platform::preferred_languages();
    if let Err(e) = register_language_settings(&mut game.settings, &localization, &os) {
        log::error!("the language settings can't be registered: {e:?}");
    }
    // The player settings, read before the main loop carries them out (ENG-UI, Storage).
    let mut player = PlayerSettings::new(std::mem::take(&mut game.settings), settings_path.clone());
    player.load();
    localization.carry_out_language(&player.targets, &mut pool);
    // Render isn't created by the main loop yet; the run's vsync is logged for it.
    let vsync = render_options.vsync(&player.targets.graphics);
    let cap = options
        .frame_cap
        .unwrap_or_else(|| player.targets.frame_cap());
    log::info!(
        "this run: vsync {}, frame cap {} (0 for unlimited)",
        if vsync { "on" } else { "off" },
        cap.value()
    );

    let states = std::mem::take(&mut game.states);
    let mut runner = Runner::new(states, game.registry.clone(), game.tick);
    // The bindings in use: the defaults with the player's overrides (ENG-UI, Rebinding).
    let mut rebinding = Rebinding::new(
        game.registry.clone(),
        with_engine_defaults(&game, game.bindings.clone()),
        game.rebindable.clone(),
    );
    // The player's overrides from the settings file, on top of the defaults (ENG-PLAT-019,
    // ENG-PLAT-054); the file keeps only those that still name a registered action.
    rebinding.set_overrides(player.overrides());
    player.set_overrides(rebinding.overrides(), rebinding.registry());
    if let Err(errors) = runner.mapper.set_bindings(rebinding.bindings().clone()) {
        panic!("the game's default bindings are invalid: {errors:?}");
    }
    runner.mapper.set_layout(platform.keyboard_layout());
    runner.set_screens(std::mem::take(&mut game.screens));
    #[cfg(feature = "editor")]
    runner.set_play_test_actions(game.play_test_actions);
    // Boot: a release build finds its mods and cooks the changed ones on a worker (ENG-MOD,
    // Cooking mods), which loads the base content too; a development build runs mods from
    // sources, loaded above, so its startup is complete at once. Boot ends in Edit with the
    // editor option in a build with the editor (ENG-GOAL-017).
    let mut boot_mods = (!development).then(|| {
        start_at_boot(
            &mut pool,
            &game.mods,
            &dirs.user_data,
            &packages,
            (kinds.clone(), logic.clone()),
            &dirs.cache,
        )
    });
    let request = boot_request(editor_option, EDITOR_BUILT);
    let mut boot_end = match boot_mods {
        Some(_) => Some(request),
        None => {
            runner.request(request);
            None
        }
    };

    let mut close = CloseRequests::new();
    let mut exit: Option<ExitLifecycle> = None;
    let mut pacer = FramePacer::new();
    // The main-thread time of each frame, which the performance overlay shows. Only the
    // frame's two clock reads run yet; the steps' timers join with the benchmark scene (M22).
    let mut timers = Timers::new(&dirs.user_data);
    let mut baseline: Option<Instant> = None;
    let mut frame: u64 = 0;
    let mut shown_state = StateId::BOOT;
    let mut nav = NavRepeat::default();
    let mut logged_texts: Vec<(String, String)> = hooks
        .log_texts
        .iter()
        .map(|screen| (screen.clone(), String::new()))
        .collect();
    let mut keys_at_frames = hooks.keys_at_frames.clone();
    let mut keys_on_texts = hooks.keys_on_texts.clone();
    let code = loop {
        let start = Instant::now();
        let frame_time = baseline.map_or(Duration::ZERO, |b| start - b);
        baseline = Some(start);
        timers.begin_frame();
        if let Some(c) = &mut content {
            c.poll(start, &mut pool);
        }
        // A development build's changed PO files (ENG-LOC, Hot reload).
        localization.poll(start, &mut pool);
        // The key hook's events, queued before step 1 reads the OS events.
        for (at, name) in &keys_at_frames {
            if *at == frame || *at + 1 == frame {
                match scancode_from_name(name) {
                    Some(key) => {
                        if *at == frame {
                            log::info!("test hook: {name} pressed at frame {frame}");
                        }
                        platform.push_key(key, *at == frame);
                    }
                    None if *at == frame => log::warn!("test hook: no key is named `{name}`"),
                    None => {}
                }
            }
        }
        let mut steps = AppSteps {
            platform: &mut platform,
            menu: game.menu,
            nav: &mut nav,
            frame_time,
            dialogue: game.dialogue_actions,
            events: Vec::new(),
            pool: &mut pool,
            localization: &mut localization,
            simulation: &mut game.simulation,
        };
        let report = runner.frame(frame_time, &mut steps);
        let events = steps.events;
        if runner.states.current() != shown_state {
            shown_state = runner.states.current();
            state_section.set(runner.states.name(shown_state));
            if shown_state == StateId::MAIN_MENU
                && let Some(report) = unseen_report.take()
            {
                runner.screens.open(CRASH_NOTICE_SCREEN);
                log::info!("told the player of the report {}", report.display());
                if let Err(e) = crash::mark_seen(&report) {
                    log::warn!("can't record the report as told: {e}");
                }
            }
        }
        // The game's own bindings, so the player can skip the mod cook.
        if let Some(bindings) = boot_mods
            .as_ref()
            .and_then(BootMods::take_base_bindings)
            .and_then(|base| entry_bindings(&base, &game.registry))
        {
            use_defaults(&game, bindings, &mut rebinding, &mut runner);
        }
        // Boot ends once the mod cook has finished or stopped (ENG-LOOP-033); its result was
        // applied with the frame's job results.
        if let Some(done) = boot_mods.as_mut().and_then(BootMods::take) {
            let (list, active) = take_in(done, &mut packages);
            mod_view = ModListView::new(list, None);
            mods_section.set(active_mods(mod_view.list()));
            // The active content, the mods' included. Its languages, texts, and theme don't
            // reach a release build's main loop yet.
            if let Some(bindings) = entry_bindings(&active, &game.registry) {
                use_defaults(&game, bindings, &mut rebinding, &mut runner);
            }
            if runner.states.current() == StateId::BOOT
                && let Some(request) = boot_end.take()
            {
                runner.request(request);
            }
        }
        // The game's handler sees the window and device events before step 4, so a screen
        // it opens opens in this frame. The process runs no world session yet, so it has no
        // world for messages.
        if let Some(handler) = &mut game.on_event {
            let mut cx = EventCx {
                state: runner.states.current(),
                screens: &mut runner.screens,
                world: None,
            };
            pass_events(handler, &events, &mut cx);
        }
        // The focus and activation sounds of step 1's screen input (ENG-UI, Themes).
        for event in runner.ui.take_sounds() {
            audio.play_event(&event, None);
        }
        // Step 4: the screens. Mouse capture follows the modal screens (ENG-UI-046).
        let (width, height) = platform.size_in_pixels();
        // The screens show text in the current language; the process runs no world session
        // yet, so the message globals have no values.
        let texts = LocalizerTexts::new(localization.localizer(), &NoValues);
        let boot_view = boot_mods
            .as_ref()
            .filter(|_| runner.states.current() == StateId::BOOT)
            .map(BootMods::view);
        let mut views = Views::new(&player.settings)
            .with_rebinding(&rebinding)
            .with_mods(&mod_view)
            .with_texts(&texts)
            .with_editor(EDITOR_BUILT)
            // The last frame's times; the process draws no world yet, so no GPU time.
            .with_frame(FrameReadout {
                frame_time,
                cpu: timers.last().main_thread,
                gpu: None,
            });
        views.boot = boot_view.as_ref();
        let viewport = Viewport::new(width, height).with_scale_setting(player.targets.ui_scale);
        runner.ui_update(viewport, views);
        for (screen, last) in &mut logged_texts {
            let shown = runner.ui.texts(screen).join(" | ");
            if shown != *last {
                log::info!("test hook: {screen} shows: {shown}");
                *last = shown;
            }
        }
        keys_on_texts.retain(|(screen, text, key)| {
            let shown = runner.ui.texts(screen).iter().any(|t| t.contains(text));
            if shown {
                // A key is pressed for one frame, so the next one comes 2 frames later.
                let last = keys_at_frames.iter().map(|&(at, _)| at + 2).max();
                keys_at_frames.push((last.unwrap_or(0).max(frame + 1), key.clone()));
            }
            !shown
        });
        // The game process runs no world session yet, so UI commands have nothing to apply
        // to; the session applies them where one runs (`Session::ui_commands`).
        drop(runner.screens.take_commands());
        // Nor are there saves to list, write, or check without one.
        drop(runner.screens.take_save_requests());
        for request in runner.screens.take_menu_requests() {
            match request {
                MenuRequest::Quit => {
                    // From the close confirmation, this answers the close request too.
                    close.answered();
                    runner.request(Request::to(StateId::EXIT, "quit").0);
                }
                MenuRequest::DismissClose => {
                    log::info!("the game's close handler dismissed the close request");
                    close.answered();
                }
                MenuRequest::MainMenu => {
                    runner.request(Request::to(StateId::MAIN_MENU, "quit to the main menu").0);
                }
                // Nor a world to start.
                MenuRequest::NewGame => log::warn!("no world session runs to start a new game"),
                MenuRequest::SkipMods => {
                    if let Some(mods) = &boot_mods {
                        log::info!("the player starts without the mods still cooking");
                        mods.stop();
                    }
                }
                // The player's change to the mod list takes effect at the next start, so the
                // run's list stays as it is (ENG-UI-040).
                MenuRequest::EditModList(edit) => {
                    if let Some(stored) = mod_view.edit(edit) {
                        match store_mod_list(&dirs.user_data, stored) {
                            Ok(()) => log::info!(
                                "the mod list for the next start: {}",
                                stored_text(stored)
                            ),
                            Err(e) => log::error!("{e}"),
                        }
                    }
                }
                MenuRequest::Editor => {
                    if let Some(request) = editor_request(EDITOR_BUILT) {
                        runner.request(request);
                    }
                }
                MenuRequest::OpenCrashReports => open_crash_reports(&reports, &hooks),
            }
        }
        // Rebinding first, so the settings file written when the settings screen closes
        // holds this frame's overrides (ENG-PLAT-019).
        let mut rebound = false;
        for request in runner.screens.take_binding_requests() {
            rebound |= rebinding.request(request);
        }
        if rebound {
            player.set_overrides(rebinding.overrides(), rebinding.registry());
            if let Err(errors) = runner.mapper.set_bindings(rebinding.bindings().clone()) {
                log::error!("the rebound bindings are invalid: {errors:?}");
            }
        }
        player.update(&mut runner.screens, frame_time, !report.applied.is_empty());
        // A changed language shows once its table arrives (ENG-LOC, Switching language and
        // fallback).
        localization.carry_out_language(&player.targets, &mut pool);
        if let Some(mode) = player.window_mode_change(platform.mode()) {
            platform.set_mode(mode);
            let ((w, h), (x, y)) = (platform.window_size(), platform.window_position());
            log::info!("window mode {:?}: {w}x{h} at ({x}, {y})", platform.mode());
        }
        if let Some(captured) = runner.take_capture_change() {
            platform.set_capture(&mut runner.mapper, captured);
        }
        if let Some(on) = runner.take_text_input_change() {
            platform.set_text_input(&mut runner.mapper, on);
        }
        // Step 6: the audio commands, after what the state and the window's focus let play.
        // The process runs no world session yet, so Edit plays no music; where one runs,
        // step 6 passes the editor's music toggle, `Session::editor_music`.
        audio_out.update();
        player.carry_out_audio(&mut audio);
        game.audio.play_unfocused = player.targets.play_unfocused;
        audio.set_mode(audio_mode(
            &runner.states,
            platform.is_focused(),
            &game.audio,
            false,
        ));
        audio.flush(frame_time.as_secs_f64());
        // A reload batch applied in step 2: kinds pick up their new content. New bindings
        // apply at the next step 1 (ENG-PLAT-017).
        let applied = content.as_mut().and_then(DevContent::take_applied);
        #[cfg(feature = "devtools")]
        if applied.is_some() {
            let store = content.as_ref().and_then(DevContent::store);
            game.devtools.set_content(store, &kinds, logic.clone());
        }
        if let Some(reload) = applied
            && touches_bindings(&reload)
            && let Some(store) = content.as_ref().and_then(DevContent::store)
        {
            let bindings =
                content_bindings(store, &game.registry).unwrap_or_else(|| game.bindings.clone());
            if use_defaults(&game, bindings, &mut rebinding, &mut runner) {
                log::info!("bindings reloaded");
            }
        }

        // Close requests and OS quit requests; the test hook's are read after the platform's.
        let mut events = events;
        for &f in &hooks.close_at_frames {
            if f == frame {
                log::info!("test hook: a close request at frame {frame}");
                events.push(PlatformEvent::CloseRequested);
            }
        }
        let mut ended = None;
        for e in &events {
            let os_quit = match e {
                PlatformEvent::CloseRequested => false,
                PlatformEvent::QuitRequested => true,
                _ => continue,
            };
            match close.on_request(
                runner.states.current(),
                game.close_handler.is_some(),
                os_quit,
                exit.as_ref(),
                Instant::now(),
            ) {
                CloseAction::RequestExit => {
                    let why = if os_quit {
                        "OS quit request"
                    } else {
                        "close request"
                    };
                    log::info!("{why}: requesting Exit");
                    runner.request(Request::to(StateId::EXIT, why).0);
                }
                CloseAction::CallHandler => {
                    log::info!("close request: the game's close handler handles it");
                    if let Some(handler) = &mut game.close_handler {
                        handler(&mut runner.screens);
                    }
                }
                CloseAction::Ignore => {}
                CloseAction::EndNow => {
                    ended = exit.as_ref().map(|x| x.abandoned_code(false));
                }
            }
        }
        if let Some(code) = ended {
            log::info!("a close request ended Exit");
            player.store();
            sink.flush_after_close(Duration::from_millis(100));
            return code;
        }

        // Exit.
        if report.applied.iter().any(|a| a.to == StateId::EXIT) {
            let fatal = runner.states.exit_errors().to_vec();
            exit = Some(ExitLifecycle::enter(Instant::now(), fatal));
            // A mod cook stops after the file it is cooking (ENG-LOOP-052).
            if let Some(m) = &boot_mods {
                m.stop();
            }
            pool.shutdown();
            platform.stop_rumble();
        }
        if let Some(x) = &mut exit {
            let known = x
                .reports()
                .iter()
                .filter(|r| matches!(r, ExitReport::Fatal(_)))
                .count();
            for e in runner.states.exit_errors().iter().skip(known) {
                x.add_fatal(e.clone());
            }
            match x.step(false, pool.pending() > 0) {
                ExitStep::Wait => {}
                ExitStep::Show(reports) => {
                    // In the current language, as the screens show text (ENG-LOC-001).
                    let texts = LocalizerTexts::new(localization.localizer(), &NoValues);
                    let shown = ShownTexts::new(&texts);
                    let text: Vec<String> = reports.iter().map(|r| r.shown(shown)).collect();
                    for line in &text {
                        log::error!("{line}");
                    }
                    if hooks.quit_at_frame.is_none() {
                        show_error_box(&game.title, &text.join("\n"));
                    }
                    if let Some(seconds) = hooks.hold_message_box {
                        let _pause = crash::pause_hang_watch();
                        log::info!("test hook: the message box stays open for {seconds} s");
                        std::thread::sleep(Duration::from_secs(seconds));
                    }
                    x.confirm();
                }
                ExitStep::Done(code) => {
                    #[cfg(feature = "devtools")]
                    game.devtools.store(&dirs.user_data);
                    break code;
                }
            }
        }

        // Test hooks, by frame number.
        if hooks.quit_at_frame == Some(frame) {
            log::info!("test hook: quitting at frame {frame}");
            runner.request(Request::to(StateId::EXIT, "test hook").0);
        }
        if hooks.unwritable_log_at_frame == Some(frame) {
            sink.flush();
            sink.break_file();
            log::info!("test hook: the log file is unwritable from frame {frame}");
            // The write fails now, not whenever a busy worker runs the writer job.
            sink.write_pending();
        }
        if hooks.stall_crash_helper_at_frame == Some(frame) {
            log::info!("test hook: the crash helper stops answering at frame {frame}");
            crash::stall_helper_for_test();
        }
        if let Some((at, seconds)) = hooks.block_at_frame
            && at == frame
        {
            log::info!("test hook: a debug command blocks the main thread for {seconds} s");
            sink.flush();
            std::thread::sleep(Duration::from_secs(seconds));
            log::info!("test hook: the main thread runs again");
        }
        if hooks.suspend_at_frame == Some(frame) {
            // The main thread stalls; the helper sees it stall, then both clocks jump 60 s
            // with no frame between, as when the system suspends during a frame.
            log::info!("test hook: a 60 s suspend at frame {frame}");
            std::thread::sleep(Duration::from_millis(500));
            crash::simulate_suspend_for_test(60);
            std::thread::sleep(Duration::from_millis(500));
        }
        if hooks.fatal_at_frame == Some(frame) {
            log::info!("test hook: a fatal error at frame {frame}");
            runner.request(fatal(crate::exit::gpu_failure("a test hook forced it")));
        }
        if let Some((at, kind)) = hooks.crash_at_frame
            && at == frame
        {
            crash::debug_crash(kind);
        }
        if hooks.panic_at_frame == Some(frame) {
            panic!("test hook: a debug command panics on purpose at frame {frame}");
        }
        if let Some((thread, at)) = hooks.panic_on
            && at == frame
        {
            debug_panic::panic_on(thread, frame, &mut pool, panic_audio.as_deref());
        }

        // End of step 7: the log writer, then the frame cap wait.
        // In Exit the writer isn't submitted, so Exit waits only for real work; the log
        // is flushed at shutdown.
        if exit.is_none() {
            sink.submit_writer(&mut pool);
        }
        timers.end_frame();
        // `--frame-cap` overrides the player's cap for this run (ENG-PLAT, Timing).
        let cap = options
            .frame_cap
            .unwrap_or_else(|| player.targets.frame_cap())
            .effective(platform.is_hidden());
        if let Some(until) = pacer.end_frame(Instant::now(), cap) {
            sleep_until(until);
        }
        if report.entry_frame {
            baseline = Some(Instant::now());
        }
        // The frame signal that hang detection watches.
        crash::frame_done();
        mudwright_core::profiler::frame_mark();
        frame += 1;
    };
    runner.states.run_exit_hooks();
    // The settings are written at exit, a change waiting for confirmation reverted first.
    player.store();
    // The engine's on-exit work: subsystems shut down in the reverse order of creation.
    log::info!("shutting down the audio output");
    drop(audio_out);
    drop(audio);
    log::info!("shutting down the platform");
    drop(platform);
    log::info!("shutting down the worker pool");
    pool.shutdown();
    log::info!("exiting with code {code}");
    sink.flush();
    code
}

/// The stored mod list in load order for the log, such as `b, a (off)`.
fn stored_text(list: &StoredList) -> String {
    let mods: Vec<String> = list
        .mods
        .iter()
        .map(|m| match m.active {
            true => m.id.clone(),
            false => format!("{} (off)", m.id),
        })
        .collect();
    mods.join(", ")
}

/// The default bindings with the engine's own defaults for the actions they leave unbound:
/// the play-test keys in a build with the editor, and the console's key in a development
/// build.
#[cfg_attr(not(feature = "devtools"), expect(unused_variables, unused_mut))]
fn with_engine_defaults(game: &Game, mut bindings: Bindings) -> Bindings {
    #[cfg(feature = "editor")]
    game.play_test_actions.bind_defaults(&mut bindings);
    #[cfg(feature = "devtools")]
    game.devtools.bind_defaults(&mut bindings);
    bindings
}

/// Makes `bindings` the default bindings, under the player's overrides, from the next step 1
/// on (ENG-PLAT-017). Returns whether they are valid.
fn use_defaults(
    game: &Game,
    bindings: Bindings,
    rebinding: &mut Rebinding,
    runner: &mut Runner,
) -> bool {
    rebinding.set_defaults(with_engine_defaults(game, bindings));
    let set = runner.mapper.set_bindings(rebinding.bindings().clone());
    if let Err(errors) = &set {
        log::error!("the content's bindings are invalid: {errors:?}");
    }
    set.is_ok()
}

/// Requests Exit with a fatal error, as a hook that meets one it can't handle does.
pub fn fatal(error: FatalError) -> Request {
    Request::to(StateId::EXIT, "fatal error")
        .0
        .with_payload(error)
}

struct AppSteps<'a> {
    platform: &'a mut Platform,
    menu: MenuActions,
    nav: &'a mut NavRepeat,
    frame_time: Duration,
    dialogue: DialogueActions,
    events: Vec<PlatformEvent>,
    pool: &'a mut WorkerPool<()>,
    localization: &'a mut Localization,
    simulation: &'a mut Simulation,
}

impl FrameSteps for AppSteps<'_> {
    fn input(&mut self, mapper: &mut InputMapper) {
        self.events = self.platform.poll(mapper);
    }

    fn screens(&mut self, mapper: &mut InputMapper, input: &mut ScreenInput<'_>) {
        for e in &self.events {
            match e {
                PlatformEvent::Pointer(p) => input.pointer(p),
                PlatformEvent::Device(d) => input.device(d),
                _ => {}
            }
            input.field(e, &mut *self.platform);
        }
        self.menu.route(self.nav, self.frame_time, mapper, input);
        self.dialogue.route(mapper, input);
    }

    fn results(&mut self) {
        self.pool.apply_results(&mut (), || true);
        if self.localization.apply_loaded() {
            log::info!("language {} shown", self.localization.language());
        }
    }

    fn tick(&mut self, cx: &mut TickCx<'_>) {
        (self.simulation)(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    // req: ENG-ARCH-040
    #[test]
    fn hook_options_without_the_activating_option_are_ignored() {
        let (hooks, rest) = TestHooks::parse(args(&[
            "--test-panic-at-frame",
            "3",
            "--test-fail-window",
            "--test-fail-window",
            "--other",
        ]));
        assert!(!hooks.active && !hooks.fail_window && hooks.panic_at_frame.is_none());
        assert_eq!(
            hooks.ignored,
            ["--test-panic-at-frame", "--test-fail-window"]
        );
        assert_eq!(rest, args(&["--other"]));
        let (hooks, _) = TestHooks::parse(args(&[TEST_HOOKS, "--test-quit-at-frame", "5"]));
        assert!(hooks.active && hooks.ignored.is_empty());
        assert_eq!(hooks.quit_at_frame, Some(5));
    }

    #[test]
    fn the_key_and_log_hooks_take_their_values() {
        let (hooks, rest) = TestHooks::parse(args(&[
            TEST_HOOKS,
            "--test-key-at-frame",
            "30",
            "Return",
            "--test-key-at-frame",
            "40",
            "Down",
            "--test-unwritable-log-at-frame",
            "7",
            "--test-unwritable-log",
            "--test-key-on-text",
            "boot",
            "of 200",
            "Return",
            "--test-release",
        ]));
        assert!(rest.is_empty() && hooks.release);
        let on_text = ["boot", "of 200", "Return"].map(str::to_owned);
        assert_eq!(hooks.keys_on_texts, [on_text.into()]);
        assert_eq!(
            hooks.keys_at_frames,
            [(30, "Return".to_owned()), (40, "Down".to_owned())]
        );
        assert_eq!(hooks.unwritable_log_at_frame, Some(7));
        assert!(hooks.unwritable_log);
    }
}
