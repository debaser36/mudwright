use std::cell::RefCell;
use std::rc::Rc;

use mudwright_content::{LogicRegistry, Names, Type};
use mudwright_ecs::{Phase, Schedule, ScheduleBuilder};
use mudwright_world::effects::SharedLogic;
use mudwright_world::entity_logic::register_entity_logic;
use mudwright_world::{LogicFns, WorldVars, install_effects, ui_commands_queued};

use super::*;

const ASKED: &str = "quest.missing_smith.asked";
const TRIES: &str = "quest.missing_smith.tries";

/// Items the stub `give_item` gave the player, as a world resource.
#[derive(Default)]
struct Given(Vec<String>);

/// A world whose ticks apply UI commands at the start of pre-tick, with two quest variables,
/// the engine's entity logic, and a `give_item` that records what it gave.
struct Sim {
    world: World,
    schedule: Schedule,
    console: Console,
    views: DebugViews,
}

impl Sim {
    fn new() -> Self {
        let mut logic = LogicRegistry::new();
        let mut fns = LogicFns::default();
        register_entity_logic(&mut logic, &mut fns, &[]);
        let give = (0..)
            .map_while(|i| logic.effect_sig(i))
            .position(|sig| sig.name == "give_item")
            .unwrap();
        fns.effects[give] = Rc::new(|args, cx| {
            if let Some(RunValue::Entry(_, id)) = args.first() {
                cx.world.resource_mut::<Given>().0.push(id.clone());
            }
        });
        let mut names = Names::default();
        names.entries.insert(
            "item".to_owned(),
            vec!["letter".to_owned(), "lantern".to_owned()],
        );
        names.vars.insert(ASKED.to_owned(), Type::Bool);
        names.vars.insert(TRIES.to_owned(), Type::Int);

        let mut world = World::new();
        let mut builder = ScheduleBuilder::new();
        install_effects(&mut world, &mut builder);
        let mut vars = WorldVars::default();
        vars.0.insert(ASKED.to_owned(), RunValue::Bool(false));
        vars.0.insert(TRIES.to_owned(), RunValue::Int(2));
        world.insert_resource(vars);
        world.insert_resource(Given::default());
        world.insert_resource(SharedLogic(Rc::new(fns)));
        world.end_startup();
        let schedule = builder.build(&mut world);
        let mut console = Console::new();
        console.set_logic(Some(ConsoleLogic {
            logic: Arc::new(logic),
            names: Arc::new(names),
        }));
        Self {
            world,
            schedule,
            console,
            views: DebugViews::new(),
        }
    }

    fn run(&mut self, line: &str) -> Vec<String> {
        self.console
            .run(line, Some(&mut self.world), &mut self.views)
    }

    fn tick(&mut self) {
        for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
            self.schedule.run_phase(&mut self.world, phase);
        }
    }

    fn var(&self, name: &str) -> RunValue {
        self.world.resource::<WorldVars>().0[name].clone()
    }

    /// What a save would hold of this world's state: its variables and what was given.
    fn state(&self) -> String {
        format!(
            "{:?} {:?}",
            self.world.resource::<WorldVars>().0,
            self.world.resource::<Given>().0
        )
    }
}

// req: ENG-DIAG-014
#[test]
fn do_applies_an_assignment_and_eval_prints_it_after_one_tick() {
    let mut s = Sim::new();
    assert_eq!(s.run(&format!("eval {ASKED}")), ["false"]);
    let out = s.run(&format!("do {ASKED} = true"));
    assert_eq!(out.len(), 1, "{out:?}");
    assert!(!out[0].starts_with("error"), "{out:?}");
    s.tick();
    assert_eq!(s.run(&format!("eval {ASKED}")), ["true"]);
}

// req: ENG-DIAG-014
#[test]
fn do_applies_a_registered_effect_type_in_the_next_tick() {
    let mut s = Sim::new();
    let out = s.run("do give_item(letter)");
    assert!(!out[0].starts_with("error"), "{out:?}");
    assert!(s.world.resource::<Given>().0.is_empty());
    s.tick();
    assert_eq!(s.world.resource::<Given>().0, ["letter"]);
}

// req: ENG-DIAG-014
#[test]
fn eval_reads_conditions_with_queries_and_the_player() {
    let mut s = Sim::new();
    assert_eq!(
        s.run(&format!("eval {TRIES} > 1 and not {ASKED}")),
        ["true"]
    );
    // A conversation's names aren't bound in the console.
    let out = s.run("eval speaker == player");
    assert!(
        out[0].starts_with("error") && out[0].contains("speaker"),
        "{out:?}"
    );
}

// req: ENG-DIAG-015
#[test]
fn a_console_change_waits_for_the_next_steps_pre_tick() {
    let mut s = Sim::new();
    // Frozen: frames run, ticks don't, so the queued command waits.
    s.run(&format!("do {TRIES} = {TRIES} + 1"));
    assert_eq!(ui_commands_queued(&s.world), 1);
    for _ in 0..5 {
        s.schedule.run_phase(&mut s.world, Phase::RenderExtract);
        assert_eq!(s.var(TRIES), RunValue::Int(2));
    }
    // One step: one tick, whose pre-tick applies it before the first system.
    s.tick();
    assert_eq!(s.var(TRIES), RunValue::Int(3));
    s.tick();
    assert_eq!(s.var(TRIES), RunValue::Int(3));
}

// req: ENG-DIAG-016
#[test]
fn bad_input_changes_nothing_and_prints_an_error_naming_the_problem() {
    let mut s = Sim::new();
    let before = s.state();
    let cases: [(&str, &str); 7] = [
        ("do give_item(no_such_item)", "no_such_item"),
        (&format!("do {ASKED} ="), "column"),
        (
            "do quest.missing_smith.nothing = 1",
            "quest.missing_smith.nothing",
        ),
        ("do no_such_effect()", "no_such_effect"),
        ("eval (", "column"),
        ("teleport 1 2", "teleport"),
        ("view no.such on", "no.such"),
    ];
    for (line, named) in cases {
        let out = s.run(line);
        assert_eq!(out.len(), 1, "{line}: {out:?}");
        assert!(out[0].starts_with("error: "), "{line}: {out:?}");
        assert!(
            out[0].contains(named),
            "{line}: {out:?} doesn't name `{named}`"
        );
    }
    assert_eq!(ui_commands_queued(&s.world), 0);
    s.tick();
    assert_eq!(s.state(), before);
}

// req: ENG-DIAG-016
#[test]
fn without_a_world_do_and_eval_say_so_and_change_nothing() {
    let mut s = Sim::new();
    for line in [format!("do {ASKED} = true"), format!("eval {ASKED}")] {
        let out = s.console.run(&line, None, &mut s.views);
        assert_eq!(out.len(), 1);
        assert!(out[0].contains("there is no world"), "{out:?}");
    }
    s.tick();
    assert_eq!(s.var(ASKED), RunValue::Bool(false));
}

// req: ENG-DIAG-016
#[test]
fn registered_commands_parse_typed_arguments_and_refuse_bad_ones() {
    let mut s = Sim::new();
    let seen: Rc<RefCell<Vec<Arg>>> = Rc::default();
    let log = seen.clone();
    s.console.register(
        "speed",
        vec![Param::Float, Param::Bool],
        "sets the test speed",
        move |args, cx| {
            log.borrow_mut().extend_from_slice(args);
            cx.print("ok");
            Ok(())
        },
    );
    assert_eq!(s.run("speed 1.5 on"), ["ok"]);
    assert_eq!(*seen.borrow(), [Arg::Float(1.5), Arg::Bool(true)]);
    for (line, named) in [
        ("speed fast on", "fast"),
        ("speed 1.5", "2 arguments"),
        ("speed NaN on", "NaN"),
        ("speed 2 maybe", "maybe"),
    ] {
        let out = s.run(line);
        assert!(
            out[0].starts_with("error") && out[0].contains(named),
            "{line}: {out:?}"
        );
    }
    assert_eq!(seen.borrow().len(), 2);
}

#[test]
fn commands_queue_world_changes_as_ui_commands() {
    let mut s = Sim::new();
    s.console
        .register("ask", Vec::new(), "sets the asked flag", |_, cx| {
            cx.queue(UiCommand::new("ask", |world| {
                world
                    .resource_mut::<WorldVars>()
                    .0
                    .insert(ASKED.to_owned(), RunValue::Bool(true));
                Ok(())
            }))
        });
    assert!(s.run("ask").is_empty());
    assert_eq!(s.var(ASKED), RunValue::Bool(false));
    s.tick();
    assert_eq!(s.var(ASKED), RunValue::Bool(true));
    let out = s.console.run("ask", None, &mut s.views);
    assert!(out[0].contains("there is no world"), "{out:?}");
}

#[test]
// Rust writes source paths with the build machine's separators.
#[cfg_attr(
    not(windows),
    should_panic(expected = "is registered twice: at crates/devtools/src/console/tests.rs:")
)]
#[cfg_attr(
    windows,
    should_panic(expected = "is registered twice: at crates\\devtools\\src\\console\\tests.rs:")
)]
fn a_duplicate_command_panics_naming_both_registrations() {
    let mut c = Console::new();
    c.register("noclip", Vec::new(), "a", |_, _| Ok(()));
    c.register("noclip", Vec::new(), "b", |_, _| Ok(()));
}

#[test]
#[should_panic(expected = "built-in")]
fn a_command_cannot_take_a_built_ins_name() {
    Console::new().register("do", Vec::new(), "a", |_, _| Ok(()));
}

#[test]
fn the_history_is_kept_across_runs() {
    let dir = std::env::temp_dir().join(format!("mw-console-history-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut views = DebugViews::new();
    let mut c = Console::new();
    c.run("help", None, &mut views);
    c.run("views", None, &mut views);
    c.run("views", None, &mut views);
    c.store_history(&dir).unwrap();
    let mut next = Console::new();
    next.restore_history(&dir);
    assert_eq!(next.history(), ["help", "views"]);
    std::fs::remove_dir_all(&dir).unwrap();
}
