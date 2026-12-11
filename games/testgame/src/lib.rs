//! The engine's test game (ENG-GOAL-001). It grows a scene or test for every capability
//! goal as the engine implements it (ENG-GOAL-039). Its registration is a library, so its
//! tests start from the game the binary runs.

use std::cell::RefCell;

use mudwright::{Game, StateId};
use mudwright_content::{ContentKind, Field, FieldType, Schema};
use mudwright_platform::{ActionRegistry, ValueType};
use mudwright_screens::{SettingDef, SettingValue};
use mudwright_world::PlayerActions;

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

/// The test game's data content sources, hot reloaded in development builds.
fn content_root() -> std::path::PathBuf {
    std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/content"))
}

/// The set Play enables after the on-foot set, whose lantern shares F with the on-foot
/// attack (ENG-PLAT-020).
pub const TOOLS: &str = "tools";

/// The test game's registration: on-foot and tool actions with keyboard and gamepad
/// bindings, the engine's close confirmation as its close handler, and a simulation that logs
/// the actions it sees.
pub fn game() -> Game {
    let mut game = Game::new("mudwright-testgame", "Mudwright Test Game");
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
    game.registry
        .add_action(on_foot, "interact", ValueType::Button, false);
    game.registry
        .add_action(on_foot, "attack", ValueType::Button, false);
    let tools = game.registry.add_set(TOOLS);
    game.registry
        .add_action(tools, "lantern", ValueType::Button, false);
    // The default bindings are data content (ENG-PLAT-017).
    game.content_sources = Some(content_root());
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
    game.simulation = Box::new(move |cx| {
        if cx.input.button(jump).presses > 0 {
            log::info!("testgame: jump at tick {}", cx.tick);
        }
    });
    game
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
