use std::cell::RefCell;
use std::rc::Rc;

use mudwright_content::{LogicRegistry, Names, Scope, Type, compile_effect, parse_effect};
use mudwright_ecs::{Schedule, ScheduleBuilder};

use super::*;

/// A log of what applied, as a world resource.
#[derive(Default)]
struct Log(Vec<String>);

struct Sim {
    world: World,
    schedule: Schedule,
}

impl Sim {
    fn new(add: impl FnOnce(&mut ScheduleBuilder)) -> Self {
        let mut world = World::new();
        let mut builder = ScheduleBuilder::new();
        install_effects(&mut world, &mut builder);
        world.insert_resource(Log::default());
        world.insert_resource(WorldVars::default());
        add(&mut builder);
        world.end_startup();
        let schedule = builder.build(&mut world);
        Self { world, schedule }
    }

    fn tick(&mut self) {
        for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
            self.schedule.run_phase(&mut self.world, phase);
        }
    }

    fn log(&self) -> Vec<String> {
        self.world.resource::<Log>().0.clone()
    }

    fn queue(&self) -> std::cell::Ref<'_, EffectQueue> {
        self.world.resource::<EffectQueue>()
    }
}

fn logging(entry: &str, text: &str) -> Effect {
    let text = text.to_owned();
    Effect::new(entry, "log", move |cx: &mut EffectCx<'_, '_>| {
        cx.world.resource_mut::<Log>().0.push(text);
    })
}

/// An effect that logs and queues itself again.
fn again(entry: &'static str) -> Effect {
    Effect::new(entry, "again", move |cx: &mut EffectCx<'_, '_>| {
        cx.world.resource_mut::<Log>().0.push("again".to_owned());
        cx.queue(again(entry));
    })
}

/// An effect that queues `n` copies of itself.
fn fan(entry: Arc<str>, name: Arc<str>, n: usize) -> Effect {
    Effect::new(
        entry.clone(),
        name.clone(),
        move |cx: &mut EffectCx<'_, '_>| {
            for _ in 0..n {
                cx.queue(fan(entry.clone(), name.clone(), n));
            }
        },
    )
}

fn fanning(entry: &str, n: usize) -> Effect {
    fan(Arc::from(entry), Arc::from("fan"), n)
}

// req: ENG-ARCH-039
#[test]
fn effects_queued_by_systems_apply_in_order_at_the_end_of_their_phase() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let seen2 = seen.clone();
    let mut sim = Sim::new(|b| {
        for name in ["first", "second", "third"] {
            b.add(Phase::Tick, name, move |world, cx| {
                queue_effect(world, cx, logging("test", name));
                // Nothing applies before the phase ends.
                assert!(world.resource::<Log>().0.is_empty());
            });
        }
        b.add(Phase::PostTick, "observer", move |world, _| {
            seen2.borrow_mut().push(world.resource::<Log>().0.clone());
        });
    });
    sim.tick();
    assert_eq!(*seen.borrow(), [vec!["first", "second", "third"]]);
}

// req: ENG-ARCH-024
#[test]
fn an_effect_queued_while_effects_apply_waits_for_the_next_tick() {
    let mut sim = Sim::new(|b| {
        b.add(Phase::Tick, "starter", |world, cx| {
            if cx.last_run() == 0 {
                queue_effect(world, cx, again("loop"));
            }
        });
    });
    for tick in 1..=600 {
        sim.tick();
        assert_eq!(sim.log().len(), tick, "once per tick");
    }
    // A chain of two started by a UI command while no tick runs: the first step at once,
    // the second in the first tick after.
    let mut sim = Sim::new(|_| {});
    let chain = Effect::new("chain", "first", |cx: &mut EffectCx<'_, '_>| {
        cx.world.resource_mut::<Log>().0.push("step 1".to_owned());
        cx.queue(logging("chain", "step 2"));
    });
    apply_ui(&mut sim.world, chain);
    assert_eq!(sim.log(), ["step 1"]);
    sim.tick();
    assert_eq!(sim.log(), ["step 1", "step 2"]);
}

// req: ENG-ARCH-035
#[test]
fn a_growing_chain_warns_once_naming_its_entry() {
    let mut sim = Sim::new(|_| {});
    apply_ui(&mut sim.world, fanning("doubler", 2));
    let mut warned_at = None;
    for tick in 1..=30 {
        sim.tick();
        if warned_at.is_none() && !sim.queue().reports().is_empty() {
            warned_at = Some(tick);
        }
    }
    let at = warned_at.expect("a warning");
    assert!(at <= 11, "warned at tick {at}");
    let reports = sim.queue().reports().to_vec();
    let warnings: Vec<&String> = reports
        .iter()
        .filter(|r| r.contains("deferred effects applied"))
        .collect();
    assert_eq!(warnings.len(), 1, "{reports:?}");
    assert!(warnings[0].contains("`doubler`"));
}

// req: ENG-ARCH-038
#[test]
fn the_deferred_queue_is_bounded_and_drops_name_their_entry_once() {
    // At the limit, the 1,000-copy entry queues 10^8 effects a tick, so a full 100-tick
    // run takes minutes: here it runs the 2 ticks that fill the queue and drop, and
    // MUDWRIGHT_EFFECT_TICKS asks for
    // all 100.
    let long: usize = std::env::var("MUDWRIGHT_EFFECT_TICKS")
        .ok()
        .and_then(|t| t.parse().ok())
        .unwrap_or(2);
    for (entry, n, ticks) in [("doubler", 2, 100), ("thousand", 1000, long)] {
        let mut sim = Sim::new(|_| {});
        apply_ui(&mut sim.world, fanning(entry, n));
        for _ in 0..ticks {
            sim.tick();
            assert!(sim.queue().deferred_len() <= DEFERRED_LIMIT);
        }
        assert!(sim.queue().largest() <= DEFERRED_LIMIT);
        let errors: Vec<String> = sim
            .queue()
            .reports()
            .iter()
            .filter(|r| r.contains("queue is full"))
            .cloned()
            .collect();
        assert_eq!(errors.len(), 1, "{entry}: {errors:?}");
        assert!(errors[0].contains(&format!("`{entry}`")));
    }
}

#[test]
#[should_panic(expected = "the render-extract system `draw` queued the effect `log` of `test`")]
fn a_render_extract_system_that_queues_an_effect_panics() {
    // req: ENG-ARCH-044
    let mut sim = Sim::new(|b| {
        b.add(Phase::RenderExtract, "draw", |world, cx| {
            queue_effect(world, cx, logging("test", "x"));
        });
    });
    sim.schedule.run_phase(&mut sim.world, Phase::RenderExtract);
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Lit(u32);

// req: ENG-CORE-055
#[test]
fn an_effects_insert_on_an_entity_despawned_earlier_in_the_phase_is_skipped() {
    let target = Rc::new(RefCell::new(None));
    let mut world = World::new();
    let mut builder = ScheduleBuilder::new();
    install_effects(&mut world, &mut builder);
    world.register_transient::<Lit>("lit");
    let t3 = target.clone();
    builder.add(Phase::Tick, "despawner", move |world, cx| {
        let Some(e) = *t3.borrow() else { return };
        cx.commands(world).despawn(e);
        queue_effect(
            world,
            cx,
            Effect::new("test", "light", move |cx: &mut EffectCx<'_, '_>| {
                cx.commands.insert(e, Lit(1));
            }),
        );
    });
    world.end_startup();
    let mut schedule = builder.build(&mut world);
    let e = world.spawn();
    let other = world.spawn();
    *target.borrow_mut() = Some(e);
    schedule.run_phase(&mut world, Phase::Tick);
    assert!(!world.is_alive(e));
    assert!(world.is_alive(other) && world.get::<Lit>(other).is_none());
    assert_eq!(world.entity_count(), 1);
}

// req: ENG-DATA-027
#[test]
fn a_content_effect_list_applies_in_written_order() {
    let mut logic = LogicRegistry::new();
    logic.effect("note", vec![Type::Int]);
    let mut names = Names::default();
    names.vars.insert("quest.q.n".to_owned(), Type::Int);
    let scope = Scope {
        kind: "quest".to_owned(),
        id: "q".to_owned(),
        kind_names: Vec::new(),
    };
    let compile =
        |text: &str| compile_effect(&parse_effect(text).unwrap(), &logic, &names, &scope).unwrap();
    let list: Vec<CompiledEffect> = [
        "n = 1", "note(1)", "n = 2", "note(2)", "n = 3", "note(3)", "n = 4", "note(4)", "n = 5",
        "note(5)",
    ]
    .iter()
    .map(|t| compile(t))
    .collect();
    let fns = Rc::new(LogicFns {
        queries: Vec::new(),
        message_globals: Vec::new(),
        effects: vec![Rc::new(|args: &[RunValue], cx: &mut EffectCx<'_, '_>| {
            if let [RunValue::Int(i)] = args {
                cx.world.resource_mut::<Log>().0.push(i.to_string());
            }
        })],
    });
    let mut sim = Sim::new(|_| {});
    for effect in content_effects("quest:q", &list, &fns) {
        apply_ui(&mut sim.world, effect);
    }
    assert_eq!(sim.log(), ["1", "2", "3", "4", "5"]);
    assert_eq!(
        sim.world.resource::<WorldVars>().0["quest.q.n"],
        RunValue::Int(5)
    );
}

#[test]
fn a_condition_in_the_world_uses_the_named_conditions_it_names() {
    let content = |above: i64| {
        let text = format!(
            "[[vars]]\nid = \"world\"\nvars = {{ n = 5 }}\n\n\
             [[condition]]\nid = \"many\"\nwhen = 'vars.world.n > {above}'\n\n\
             [[condition]]\nid = \"not_many\"\nwhen = 'not many'\n"
        );
        let files = [("a.toml".to_owned(), text)];
        let v = mudwright_content::validate(
            &files,
            &mudwright_content::KindRegistry::with_engine_kinds(),
            &LogicRegistry::new(),
        );
        assert!(v.errors.is_empty(), "{:?}", v.errors);
        v.entries
    };
    let entries = content(3);
    let key = ("condition".to_owned(), "not_many".to_owned());
    let not_many = entries[&key].conditions[0].1.clone();
    let mut sim = Sim::new(|_| {});
    let fns = LogicFns::default();
    sim.world.insert_resource(WorldVars(
        [("vars.world.n".to_owned(), RunValue::Int(5))].into(),
    ));
    sim.world
        .insert_resource(NamedConditions::of(entries.values()));
    assert!(!condition_holds(&sim.world, &fns, &not_many));
    // Replacing one changes what uses it by name.
    sim.world
        .insert_resource(NamedConditions::of(content(8).values()));
    assert!(condition_holds(&sim.world, &fns, &not_many));
}

// req: ENG-DATA-020, ENG-DATA-059
#[test]
fn hot_reload_drops_resets_and_empties_world_state_variables_with_a_warning_each() {
    use mudwright_content::{ContentKind, ContentStore, Field, FieldType, KindRegistry, Schema};
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(ContentKind {
        name: "item".to_owned(),
        schema: Schema::new(vec![Field::optional("value", FieldType::Int)]),
        cook_version: 1,
        check: None,
    });
    kinds.register(ContentKind {
        name: "quest".to_owned(),
        schema: Schema::default(),
        cook_version: 1,
        check: None,
    });
    let logic = LogicRegistry::new();
    let items = "[[item]]\nid = \"letter\"\n\n[[item]]\nid = \"map\"\n";
    let quest = "[[quest]]\nid = \"q\"\nvars = { old = 1, tries = 0, carried = { ref = \"item\", default = \"letter\" } }\n";
    let (mut store, errors) = ContentStore::load(
        vec![
            ("i.toml".to_owned(), items.to_owned()),
            ("q.toml".to_owned(), quest.to_owned()),
        ],
        &kinds,
        &logic,
    );
    assert!(errors.is_empty(), "{errors:?}");
    let before: Vec<mudwright_content::Variable> =
        store.entries().flat_map(|c| c.vars.clone()).collect();
    let mut vars = WorldVars::default();
    vars.0.insert("quest.q.old".to_owned(), RunValue::Int(5));
    vars.0.insert("quest.q.tries".to_owned(), RunValue::Int(3));
    vars.0.insert(
        "quest.q.carried".to_owned(),
        RunValue::Entry("item".to_owned(), "map".to_owned()),
    );
    // `old` goes, `tries` becomes a boolean, and the map item is removed.
    let report = store.reload(
        vec![
            ("q.toml".to_owned(), Some("[[quest]]\nid = \"q\"\nvars = { tries = false, carried = { ref = \"item\", default = \"letter\" } }\n".to_owned())),
            ("i.toml".to_owned(), Some("[[item]]\nid = \"letter\"\n".to_owned())),
        ],
        &kinds,
        &logic,
    );
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let warnings = reconcile_world_vars(&store, &before, &mut vars);
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    assert!(!vars.0.contains_key("quest.q.old"));
    assert_eq!(vars.0["quest.q.tries"], RunValue::Bool(false));
    assert_eq!(
        vars.0["quest.q.carried"],
        RunValue::Entry("item".to_owned(), "letter".to_owned())
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("`quest.q.carried`") && w.contains("`map`"))
    );
}
