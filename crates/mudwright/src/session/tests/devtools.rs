//! The debug console run against the world session and the runner in a development build
//! (ENG-DIAG, Debug views and the debug console): `do` and `eval` reach the content, world
//! changes wait for the next tick's pre-tick, freeze and step come from the console, and bad
//! input changes nothing.

use mudwright_content::{ContentStore, RunValue};
use mudwright_platform::{ActionSetId, Bindings, DeviceType, Slot};
use mudwright_world::effects::SharedLogic;
use mudwright_world::{LogicFns, WorldVars, register_entity_logic, ui_commands_queued};

use super::*;
use crate::devtools::{DevTools, TICK_COMMANDS};

const ASKED: &str = "quest.missing_smith.asked";
const TRIES: &str = "quest.missing_smith.tries";
const ITEMS: &str = "[[item]]\nid = \"lantern\"\nname = \"Lantern\"\nmesh = \"items/lantern\"\n\n[[item]]\nid = \"letter\"\nname = \"Letter\"\nmesh = \"items/letter\"\n\n[[character]]\nid = \"hero\"\nname = \"Hero\"\nbody = \"bodies/hero\"\nunique = true\ncomponents = { carrier = {} }\n\n";
const QUEST: &str = "[[quest]]\nid = \"missing_smith\"\ntitle = \"The missing smith\"\nsteps = [{ id = \"ask_around\", end = true }]\nvars = { asked = false, tries = 2 }\n\n";

fn content() -> String {
    format!("{ITEMS}{QUEST}{}", place("home", 0.0, "", "tex/a", ""),)
}

/// A harness in Play whose world has the engine's entity logic and the quest's variables, and
/// the console set to the same content, as a development build's Boot sets it.
fn playing() -> (Harness, DevTools) {
    let mut h = Harness::new(&content(), 5.0, &[], &[]);
    h.new_game();
    let mut logic = LogicRegistry::new();
    let mut fns = LogicFns::default();
    register_entity_logic(&mut logic, &mut fns, &[]);
    let mut kinds = KindRegistry::with_engine_kinds();
    register_world_kinds(&mut kinds, Arc::new(NoBounds));
    {
        let mut s = h.session.borrow_mut();
        let mut entity_kinds =
            mudwright_world::EntityKinds::new(mudwright_world::ComponentTypes::of(&s.world));
        entity_kinds.set_player("hero");
        entity_kinds.register(&mut kinds);
        s.world.insert_resource(fns.clone());
        s.world.insert_resource(SharedLogic(Rc::new(fns)));
        let mut vars = s.world.resource_mut::<WorldVars>();
        vars.0.insert(ASKED.to_owned(), RunValue::Bool(false));
        vars.0.insert(TRIES.to_owned(), RunValue::Int(2));
    }
    let files = vec![
        ("p.toml".to_owned(), content()),
        (
            "r.toml".to_owned(),
            "[[region]]\nid = \"vale\"\n\n[[region]]\nid = \"cave\"\n".to_owned(),
        ),
    ];
    let (store, errors) = ContentStore::load(files, &kinds, &logic);
    assert!(errors.is_empty(), "{errors:?}");
    let mut registry = ActionRegistry::new();
    let mut tools = DevTools::register(&mut registry);
    tools.set_content(Some(&store), &kinds, Arc::new(logic));
    (h, tools)
}

fn run(h: &mut Harness, tools: &mut DevTools, line: &str) -> Vec<String> {
    let mut s = h.session.borrow_mut();
    tools.run(line, Some(&mut s), &mut h.runner)
}

/// A frame whose ticks run the systems on the session's world with its streaming lent, as
/// the game's simulation does.
fn tick_frame(h: &mut Harness) -> FrameReport {
    let schedule = h.schedule.clone();
    h.frame_with(&mut |s, _| {
        s.with_world(|world| {
            let mut schedule = schedule.borrow_mut();
            for phase in [
                mudwright_ecs::Phase::PreTick,
                mudwright_ecs::Phase::Tick,
                mudwright_ecs::Phase::PostTick,
            ] {
                schedule.run_phase(world, phase);
            }
        });
    })
}

fn var(h: &Harness, name: &str) -> Option<RunValue> {
    h.session
        .borrow()
        .world
        .resource::<WorldVars>()
        .0
        .get(name)
        .cloned()
}

fn letters(h: &Harness) -> usize {
    let s = h.session.borrow();
    let streaming = s.regions().unwrap().streaming();
    streaming
        .carried_items(PLAYER_ID)
        .into_iter()
        .filter(|id| streaming.item_entry(*id).as_deref() == Some("letter"))
        .count()
}

// req: ENG-DIAG-014
#[test]
fn do_and_eval_reach_the_world_sessions_content_and_the_letter_reaches_the_inventory() {
    let (mut h, mut tools) = playing();
    assert_eq!(
        run(&mut h, &mut tools, "eval quest.missing_smith.asked"),
        ["false"]
    );
    run(&mut h, &mut tools, "do quest.missing_smith.asked = true");
    assert_eq!(tick_frame(&mut h).ticks, 1);
    assert_eq!(
        run(&mut h, &mut tools, "eval quest.missing_smith.asked"),
        ["true"]
    );

    assert_eq!(letters(&h), 0);
    let out = run(&mut h, &mut tools, "do give_item(letter)");
    assert!(!out.iter().any(|l| l.starts_with("error")), "{out:?}");
    assert_eq!(letters(&h), 0, "nothing changes before the next tick");
    assert_eq!(tick_frame(&mut h).ticks, 1);
    assert_eq!(letters(&h), 1);
}

// req: ENG-DIAG-015
#[test]
fn a_console_change_waits_for_a_step_while_frozen_and_rises_by_exactly_one() {
    let (mut h, mut tools) = playing();
    run(&mut h, &mut tools, "freeze");
    assert_eq!(tick_frame(&mut h).ticks, 0);
    assert!(h.runner.frozen());
    run(
        &mut h,
        &mut tools,
        "do quest.missing_smith.tries = quest.missing_smith.tries + 1",
    );
    for _ in 0..5 {
        assert_eq!(tick_frame(&mut h).ticks, 0);
        assert_eq!(var(&h, TRIES), Some(RunValue::Int(2)));
    }
    run(&mut h, &mut tools, "step");
    assert_eq!(tick_frame(&mut h).ticks, 1);
    assert_eq!(var(&h, TRIES), Some(RunValue::Int(3)));
    for _ in 0..3 {
        assert_eq!(tick_frame(&mut h).ticks, 0);
    }
    assert_eq!(var(&h, TRIES), Some(RunValue::Int(3)));
    run(&mut h, &mut tools, "unfreeze");
    let ticks: u32 = (0..3).map(|_| tick_frame(&mut h).ticks).sum();
    assert!(!h.runner.frozen());
    assert!(ticks > 0, "ticks run again after unfreeze");
}

// req: ENG-DIAG-016
#[test]
fn bad_console_input_prints_an_error_and_leaves_the_world_state_unchanged() {
    let (mut h, mut tools) = playing();
    let before = h.session.borrow().snapshot().unwrap();
    for (line, names) in [
        ("do give_item(no_such_item)", "no_such_item"),
        (
            "do quest.missing_smith.asked =",
            "quest.missing_smith.asked =",
        ),
    ] {
        let out = run(&mut h, &mut tools, line);
        assert_eq!(out.len(), 1, "{line}: {out:?}");
        assert!(
            out[0].starts_with("error") && out[0].contains(names),
            "{line}: {out:?}"
        );
        assert_eq!(ui_commands_queued(&h.session.borrow().world), 0);
    }
    // The whole serialized state, the deferred effects included, is as before.
    assert_eq!(h.session.borrow().snapshot().unwrap(), before);
    // A tick applies nothing from them; the in-game clock moves on, the variables don't.
    assert_eq!(tick_frame(&mut h).ticks, 1);
    let after = h.session.borrow().snapshot().unwrap();
    assert_eq!(after.variables, before.variables);
    assert_eq!(after.effects, before.effects);
    assert_eq!(letters(&h), 0);
}

// req: ENG-DIAG-014
#[test]
fn without_a_world_do_and_eval_print_that_there_is_none() {
    let mut h = Harness::new(&content(), 5.0, &[], &[]);
    let mut tools = DevTools::register(&mut ActionRegistry::new());
    for line in ["do quest.missing_smith.asked = true", "eval true"] {
        let out = {
            let mut s = h.session.borrow_mut();
            tools.run(line, Some(&mut s), &mut h.runner)
        };
        assert_eq!(out.len(), 1);
        assert!(out[0].contains("there is no world"), "{out:?}");
    }
}

// req: ENG-DIAG-013
#[test]
fn a_development_build_registers_the_console_action_and_the_tick_commands() {
    let game = crate::Game::new("testgame", "Test game");
    let action = game
        .registry
        .action(ActionSetId::ENGINE, mudwright_devtools::CONSOLE_ACTION);
    assert_eq!(action, Some(game.devtools.action));
    let commands: Vec<&str> = game.devtools.console.commands().map(|(n, _)| n).collect();
    let mut tick: Vec<&str> = TICK_COMMANDS.iter().map(|(n, _, _)| *n).collect();
    tick.sort_unstable();
    assert_eq!(commands, tick);
    let mut bindings = Bindings::new(&game.registry);
    game.devtools.bind_defaults(&mut bindings);
    assert!(
        bindings
            .of(game.devtools.action)
            .get(DeviceType::KeyboardMouse, Slot::Primary)
            .is_some()
    );
}
