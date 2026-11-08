//! The engine's test game (ENG-GOAL-001). It grows a scene or test for every capability
//! goal as the engine implements it (ENG-GOAL-039).

use mudwright::{Game, StateId};
use mudwright_content::{ContentKind, Field, FieldType, Schema};
use mudwright_platform::{Binding, KeyMatch, Scancode, Slot, Source, ValueType};

/// The test game's registration: on-foot actions with keyboard bindings, and a simulation
/// that logs the actions it sees.
fn game() -> Game {
    let mut game = Game::new("mudwright-testgame", "Mudwright Test Game");
    let on_foot = game.registry.add_set("on_foot");
    let jump = game
        .registry
        .add_action(on_foot, "jump", ValueType::Button, false);
    let movement = game
        .registry
        .add_action(on_foot, "move", ValueType::Axis2, false);
    let mut bindings = mudwright_platform::Bindings::new(&game.registry);
    bindings.set(jump, Slot::Primary, Some(Binding::key(Scancode::SPACE)));
    bindings.set(jump, Slot::Secondary, Some(Binding::key(Scancode::J)));
    bindings.set(
        movement,
        Slot::Primary,
        Some(Binding::new(Source::KeyVector {
            up: KeyMatch::Position(Scancode::W),
            down: KeyMatch::Position(Scancode::S),
            left: KeyMatch::Position(Scancode::A),
            right: KeyMatch::Position(Scancode::D),
        })),
    );
    game.bindings = bindings;
    game.content_kinds.register(ContentKind {
        name: "item".to_owned(),
        schema: Schema::new(vec![
            Field::optional("value", FieldType::Int),
            Field::optional("name", FieldType::PlayerText),
        ]),
        cook_version: 1,
        check: None,
    });
    game.states.set_action_sets(StateId::PLAY, vec![on_foot]);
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

fn main() {
    std::process::exit(mudwright::run(game()));
}
