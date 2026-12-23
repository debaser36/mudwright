//! The engine's test game (ENG-GOAL-001). It grows a scene or test for every capability
//! goal as the engine implements it (ENG-GOAL-039). Its registration is a library, so its
//! tests start from the game the binary runs.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use mudwright::{EventCx, Game, Request, StateDecl, StateId};
use mudwright_content::{ContentKind, Field, FieldType, Schema};
use mudwright_platform::{ActionId, ActionRegistry, PlatformEvent, ValueType};
use mudwright_screens::{
    PAUSE_MENU_SCREEN, ScreenCx, ScreenDecl, SettingDef, SettingValue, input_prompt,
    register_dialogue_screen,
};
use mudwright_ui::{Decl, Key, Screen, WidgetId};
use mudwright_world::{Notice, PlayerActions, notify};

/// The test game's own player setting: a toggle on the settings screen's gameplay page
/// (ENG-UI-031).
pub const HINTS: &str = "testgame.hints";

thread_local! {
    static HINTS_APPLIED: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
}

/// The values the hints toggle's apply function was called with on this thread, in order.
pub fn hints_applied() -> Vec<bool> {
    HINTS_APPLIED.with_borrow(Clone::clone)
}

/// The directory next to the executable that holds the content sources of a build made
/// elsewhere, such as CI's Windows build (ENG-PLAT-003).
pub const INSTALLED_CONTENT: &str = "content";

/// The test game's data content sources, hot reloaded in development builds: those in
/// [`INSTALLED_CONTENT`] if it exists, and otherwise the checkout's.
fn content_root() -> std::path::PathBuf {
    beside_executable(INSTALLED_CONTENT)
        .unwrap_or_else(|| concat!(env!("CARGO_MANIFEST_DIR"), "/content").into())
}

/// The directory `name` in the install directory, if there is one.
fn beside_executable(name: &str) -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.join(name)).filter(|dir| dir.is_dir())
}

/// The directory next to the executable whose mods the test game finds beside those in the
/// user data directory (ENG-MOD-015), if it exists.
pub const INSTALLED_MODS: &str = "mods";

/// The set Play enables after the on-foot set, whose lantern shares F with the on-foot
/// attack (ENG-PLAT-020).
pub const TOOLS: &str = "tools";

/// The test game's notes screen: a text field on a screen that doesn't pause, over Play with
/// the on-foot set enabled (ENG-PLAT-045).
pub const NOTES_SCREEN: &str = "testgame.notes";

/// The note's text before the player types, so play with a gamepad alone never has to type
/// (ENG-UI, Navigation).
pub const NOTE_DEFAULT: &str = "note";

/// The notes screen's text field.
pub fn note_field() -> WidgetId {
    WidgetId::root(NOTES_SCREEN)
        .child(Key::Index(0))
        .child(Key::Name("note"))
}

/// The test game's HUD in Play: the interact prompt, which shows the binding of the device
/// type the player last used (ENG-PLAT-014).
pub const HUD_SCREEN: &str = "testgame.hud";

/// The HUD's input prompt of interact.
pub fn interact_prompt() -> WidgetId {
    WidgetId::root(HUD_SCREEN)
        .child(Key::Name("hint"))
        .child(Key::Name("prompt"))
}

/// The message shown when a gamepad is disconnected (ENG-PLAT-009).
pub const PAD_DISCONNECTED: &str = "text.pad_disconnected";

/// The test game's cutscene state, entered from Play and left back to it: ticks run, so
/// NPCs keep moving, but it enables no action set of the player's, and its screen takes the
/// input (ENG-ARCH-028).
pub const CUTSCENE: &str = "cutscene";

/// The cutscene state's screen: a skip button, and back, which skip the cutscene.
pub const CUTSCENE_SCREEN: &str = "testgame.cutscene";

/// The cutscene screen's skip button.
pub fn skip_button() -> WidgetId {
    WidgetId::root(CUTSCENE_SCREEN)
        .child(Key::Index(0))
        .child(Key::Name("skip"))
}

/// The cutscene screen's code: confirm on the skip button or back asks the next tick to
/// leave the cutscene.
fn cutscene_screen(skip: Rc<Cell<bool>>) -> impl FnMut(&mut ScreenCx<'_>, &mut Screen<'_>) {
    move |cx, s| {
        cx.handle_back();
        let back = cx.back();
        s.panel(Decl::new().at(860.0, 980.0), |s| {
            let button = Decl::new().key(Key::Name("skip")).default_focus();
            if s.text_button(button, "text.skip").activated || back {
                skip.set(true);
            }
        });
    }
}

fn hud(interact: ActionId) -> impl FnMut(&mut ScreenCx<'_>, &mut Screen<'_>) {
    move |cx, s| {
        let hint = Decl::new()
            .key(Key::Name("hint"))
            .at(860.0, 960.0)
            .row()
            .gap(12.0);
        s.panel(hint, |s| {
            input_prompt(cx, s, Decl::new().key(Key::Name("prompt")), interact);
            s.label(Decl::new(), "text.hud_interact");
        });
    }
}

/// The test game's handler of the window and device events: losing focus in Play opens the
/// pause menu (ENG-PLAT, OS events), and a gamepad disconnected shows a message.
fn on_event(cx: &mut EventCx<'_>, event: &PlatformEvent) {
    match event {
        PlatformEvent::FocusLost if cx.state == StateId::PLAY => {
            log::info!("testgame: focus lost in Play, pausing");
            cx.screens.open(PAUSE_MENU_SCREEN);
        }
        PlatformEvent::GamepadConnected(info) => {
            log::info!("testgame: gamepad {} connected: {}", info.pad.0, info.name);
        }
        PlatformEvent::GamepadDisconnected(pad) => {
            log::info!("testgame: gamepad {} disconnected", pad.0);
            if let Some(world) = cx.world {
                notify(world, Notice::new(PAD_DISCONNECTED));
            }
        }
        _ => {}
    }
}

/// The test game's registration: on-foot and tool actions with keyboard and gamepad
/// bindings, a HUD in Play, the engine's close confirmation as its close handler, an event
/// handler that pauses on focus loss, and a simulation that logs the actions it sees.
pub fn game() -> Game {
    let mut game = Game::new("mudwright-testgame", "Mudwright Test Game");
    game.version = env!("CARGO_PKG_VERSION").to_owned();
    let on_foot = game.registry.add_set("on_foot");
    let jump = game
        .registry
        .add_action(on_foot, "jump", ValueType::Button, false);
    game.registry
        .add_action(on_foot, "move", ValueType::Axis2, false);
    game.registry
        .add_action(on_foot, "crouch", ValueType::Button, false);
    game.registry
        .add_action(on_foot, "run", ValueType::Button, false);
    // E also picks the first reply in the dialogue set (ENG-PLAT-020).
    let interact = game
        .registry
        .add_action(on_foot, "interact", ValueType::Button, false);
    game.registry
        .add_action(on_foot, "attack", ValueType::Button, false);
    game.registry
        .add_action(on_foot, "aim", ValueType::Button, false);
    game.screens
        .register(HUD_SCREEN, ScreenDecl::overlay(), hud(interact));
    game.states.set_screens(StateId::PLAY, &[HUD_SCREEN]);
    game.on_event = Some(Box::new(on_event));
    let mut note = NOTE_DEFAULT.to_owned();
    let notes = ScreenDecl::modal().sets(vec![game.menu.set, on_foot]);
    let code = move |_: &mut ScreenCx<'_>, s: &mut Screen<'_>| {
        s.panel(Decl::new().at(660.0, 500.0).padding(10.0), |s| {
            let field = Decl::new().key(Key::Name("note")).size(600.0, 40.0);
            s.text_field(field.default_focus(), &mut note);
        });
    };
    game.screens.register(NOTES_SCREEN, notes, code);
    let tools = game.registry.add_set(TOOLS);
    game.registry
        .add_action(tools, "lantern", ValueType::Button, false);
    // The default bindings are data content (ENG-PLAT-017).
    game.content_sources = Some(content_root());
    game.mods
        .registered
        .extend(beside_executable(INSTALLED_MODS));
    // Startup messages show before content loads, so their German is compiled in
    // (ENG-PLAT-053).
    game.startup_translations = mudwright::startup_translations!("content", "de");
    game.content_kinds.register(ContentKind {
        name: "item".to_owned(),
        schema: Schema::new(vec![
            Field::optional("value", FieldType::Int),
            Field::optional("name", FieldType::PlayerText),
        ]),
        cook_version: 1,
        check: None,
    });
    game.dialogue.leave_text = Some("leave".to_owned());
    set_dialogue_pausing(&mut game, true);
    let hints = SettingDef::toggle(HINTS, true).category("gameplay");
    let apply = |_: &mut _, v: &SettingValue| {
        let on = matches!(v, SettingValue::Toggle(true));
        HINTS_APPLIED.with_borrow_mut(|a| a.push(on));
    };
    if let Err(e) = game.settings.register(hints, apply) {
        unreachable!("the hints toggle is a valid setting: {e}");
    }
    // A close request asks the player to confirm (ENG-PLAT-033).
    game.close_handler = Some(mudwright::confirm_close());
    game.states
        .set_action_sets(StateId::PLAY, vec![on_foot, tools]);
    // The player rebinds the on-foot actions on the rebinding screen (ENG-PLAT-019).
    game.rebindable = vec![on_foot];
    game.states.on_exit(
        StateId::EXIT,
        Box::new(|_| log::info!("testgame: exit hook")),
    );
    let skip = Rc::new(Cell::new(false));
    let cutscene = register_cutscene(&mut game, Rc::clone(&skip));
    game.simulation = Box::new(move |cx| {
        if cx.input.button(jump).presses > 0 {
            log::info!("testgame: jump at tick {}", cx.tick);
        }
        if skip.take() && cx.states.current() == cutscene {
            log::info!("testgame: cutscene skipped at tick {}", cx.tick);
            cx.requests
                .push(Request::to(StateId::PLAY, "testgame cutscene").0);
        }
    });
    game
}

/// Registers the dialogue screen again, pausing ticks or not; the test game's pauses
/// (ENG-DLG-017).
pub fn set_dialogue_pausing(game: &mut Game, pausing: bool) {
    let decl = ScreenDecl::modal().sets(vec![game.menu.set, game.dialogue_actions.set]);
    let decl = if pausing { decl.pausing() } else { decl };
    register_dialogue_screen(&mut game.screens, decl, game.dialogue_actions);
}

/// Registers the cutscene state and its screen, which sets `skip`; returns the state.
fn register_cutscene(game: &mut Game, skip: Rc<Cell<bool>>) -> StateId {
    let mut decl = StateDecl::new(CUTSCENE, true);
    decl.world_required = true;
    let state = game.states.register(decl);
    game.states.allow("play", CUTSCENE);
    game.states.allow(CUTSCENE, "play");
    game.states.set_screens(state, &[CUTSCENE_SCREEN]);
    // Only the menu set: the player's sets stay off while the cutscene runs.
    let screen = ScreenDecl::modal().sets(vec![game.menu.set]);
    game.screens
        .register(CUTSCENE_SCREEN, screen, cutscene_screen(skip));
    state
}

/// The on-foot actions the engine's player-movement system moves the character by
/// (ENG-PHYS, Physics crate and the world layer), from the registry [`game`] fills.
pub fn player_actions(registry: &ActionRegistry) -> Option<PlayerActions> {
    let on_foot = registry.set("on_foot")?;
    Some(PlayerActions {
        movement: registry.action(on_foot, "move")?,
        jump: registry.action(on_foot, "jump")?,
        crouch: registry.action(on_foot, "crouch")?,
        run: registry.action(on_foot, "run")?,
    })
}
