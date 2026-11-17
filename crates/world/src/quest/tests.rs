use mudwright_content::RunValue;
use mudwright_ecs::{Phase, World};

use super::*;
use crate::effects::WorldVars;
use crate::npc::tests::Sim;
use crate::state::{capture, decode_body, encode_body, install, schema_of};

/// A quest with three steps, a quest whose steps all advance on their own, and a
/// repeatable one. Step `b` counts its entries in `letters`.
const QUESTS: &str = r#"[[quest]]
id = "q"
title = "The letter"
vars = { kills = 0, letters = 0 }

[[quest.steps]]
id = "a"
journal = "Step A."
next = [{ when = "kills > 5", to = "b" }]

[[quest.steps]]
id = "b"
journal = "Step B."
effects = ['letters = letters + 1']
next = [{ when = "kills > 50", to = "c" }]

[[quest.steps]]
id = "c"
end = true
journal = "Done."

[[quest]]
id = "chain"
title = "Chain"

[[quest.steps]]
id = "s1"
next = [{ when = "true", to = "s2" }]

[[quest.steps]]
id = "s2"
next = [{ when = "true", to = "s3" }, { when = "true", to = "s1" }]

[[quest.steps]]
id = "s3"
end = true

[[quest]]
id = "bounty"
title = "Bounty"
repeatable = true
vars = { done = 0 }

[[quest.steps]]
id = "hunt"
journal = "Hunt the wolf."
next = [{ when = "false", to = "paid" }]

[[quest.steps]]
id = "paid"
end = true
journal = "Paid."
"#;

fn step(quest: &str, step: &str) -> RunValue {
    RunValue::SubEntry("quest".to_owned(), quest.to_owned(), step.to_owned())
}

fn quest(id: &str) -> RunValue {
    RunValue::Entry("quest".to_owned(), id.to_owned())
}

fn yes(s: &mut Sim, name: &str, arg: RunValue) -> bool {
    s.query(name, vec![arg]) == RunValue::Bool(true)
}

fn set(s: &mut Sim, q: &str, st: &str) {
    s.effect("set_step", vec![step(q, st)]);
}

fn var(s: &Sim, name: &str) -> RunValue {
    s.f.world
        .resource::<WorldVars>()
        .0
        .get(name)
        .cloned()
        .unwrap_or(RunValue::Int(0))
}

fn put(s: &Sim, name: &str, v: i64) {
    s.f.world
        .resource_mut::<WorldVars>()
        .0
        .insert(name.to_owned(), RunValue::Int(v));
}

fn sim() -> Sim {
    let s = Sim::new(QUESTS);
    put(&s, "quest.q.kills", 0);
    put(&s, "quest.q.letters", 0);
    put(&s, "quest.bounty.done", 0);
    s
}

fn steps_of(s: &mut Sim, q: &str, ids: &[&str]) -> Vec<bool> {
    ids.iter()
        .map(|id| yes(s, "quest_at", step(q, id)))
        .collect()
}

fn journal_steps(s: &Sim) -> Vec<String> {
    journal(&s.f.world)
        .into_iter()
        .map(|l| format!("{}#{}", l.quest, l.step))
        .collect()
}

// req: ENG-DLG-024
#[test]
fn a_quest_is_not_started_at_one_step_or_finished_at_an_end_step() {
    let mut s = sim();
    assert!(!yes(&mut s, "quest_started", quest("q")));
    assert!(!yes(&mut s, "quest_finished", quest("q")));
    set(&mut s, "q", "a");
    assert!(yes(&mut s, "quest_started", quest("q")));
    assert_eq!(
        steps_of(&mut s, "q", &["a", "b", "c"]),
        [true, false, false]
    );
    set(&mut s, "q", "c");
    assert!(yes(&mut s, "quest_finished", quest("q")));
    assert!(!yes(&mut s, "quest_started", quest("q")));
    assert_eq!(
        steps_of(&mut s, "q", &["a", "b", "c"]),
        [false, false, true]
    );
}

// req: ENG-DLG-025
#[test]
fn each_tick_a_started_quest_takes_its_first_holding_step_transition_and_one_only() {
    let mut s = sim();
    // Set outside a tick: it counts toward the next tick, which takes no transition.
    set(&mut s, "chain", "s1");
    s.tick();
    assert_eq!(
        steps_of(&mut s, "chain", &["s1", "s2", "s3"]),
        [true, false, false]
    );
    s.tick();
    assert_eq!(
        steps_of(&mut s, "chain", &["s1", "s2", "s3"]),
        [false, true, false]
    );
    // Both of s2's transitions hold: the first is taken.
    s.tick();
    assert_eq!(
        steps_of(&mut s, "chain", &["s1", "s2", "s3"]),
        [false, false, true]
    );
    assert!(yes(&mut s, "quest_finished", quest("chain")));
}

// req: ENG-DLG-027
#[test]
fn entering_a_step_with_journal_text_adds_an_entry_and_the_journal_shows_current_text() {
    let mut s = sim();
    s.set_time(9, 30);
    s.f.world.resource_mut::<Clock>().day = 2;
    set(&mut s, "q", "a");
    let lines = journal(&s.f.world);
    assert_eq!(lines.len(), 1);
    let clock = *s.f.world.resource::<Clock>();
    assert_eq!((lines[0].day, lines[0].ms), (clock.day, clock.ms));
    assert_eq!(lines[0].text, "Step A.");
    // Steps without journal text add none.
    set(&mut s, "chain", "s1");
    assert_eq!(journal(&s.f.world).len(), 1);
    let warnings = s.reload_quests(&QUESTS.replace("Step A.", "Step A, edited."));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(journal(&s.f.world)[0].text, "Step A, edited.");
}

// req: ENG-DLG-028
#[test]
fn setting_a_step_of_a_finished_quest_that_isnt_repeatable_does_nothing() {
    let mut s = sim();
    set(&mut s, "q", "c");
    s.ticks(2);
    let entries = journal(&s.f.world).len();
    crate::testkit::logs::start();
    set(&mut s, "q", "b");
    s.ticks(2);
    assert!(yes(&mut s, "quest_finished", quest("q")));
    assert_eq!(
        steps_of(&mut s, "q", &["a", "b", "c"]),
        [false, false, true]
    );
    assert_eq!(
        var(&s, "quest.q.letters"),
        RunValue::Int(0),
        "no step effects"
    );
    assert_eq!(journal(&s.f.world).len(), entries);
    let debug: Vec<String> = crate::testkit::logs::at(log::Level::Debug)
        .into_iter()
        .filter(|l| l.contains("set_step"))
        .collect();
    assert_eq!(debug.len(), 1, "{debug:?}");
}

// req: ENG-DLG-029
#[test]
fn a_started_quest_whose_step_is_gone_is_not_started_again_and_keeps_its_variables() {
    let mut s = sim();
    set(&mut s, "q", "b");
    put(&s, "quest.q.kills", 3);
    s.tick();
    let letters = var(&s, "quest.q.letters");
    // Step `b` is removed, and `a` now goes to `c`.
    let edited = QUESTS
        .replace(
            "[[quest.steps]]\nid = \"b\"\njournal = \"Step B.\"\neffects = ['letters = letters + 1']\nnext = [{ when = \"kills > 50\", to = \"c\" }]\n\n",
            "",
        )
        .replace("to = \"b\"", "to = \"c\"");
    let warnings = s.reload_quests(&edited);
    let about_q: Vec<&String> = warnings.iter().filter(|w| w.contains("`q`")).collect();
    assert_eq!(about_q.len(), 1, "{warnings:?}");
    assert!(!yes(&mut s, "quest_started", quest("q")));
    assert!(!yes(&mut s, "quest_finished", quest("q")));
    assert_eq!(var(&s, "quest.q.kills"), RunValue::Int(3));
    assert_eq!(var(&s, "quest.q.letters"), letters);
}

// req: ENG-DLG-051
#[test]
fn entering_a_step_queues_its_effects_by_set_step_and_by_step_transition() {
    // By `set_step`: the step's effect is queued and applies once.
    let mut s = sim();
    set(&mut s, "q", "b");
    s.ticks(3);
    assert_eq!(var(&s, "quest.q.letters"), RunValue::Int(1));
    // By a step transition, in a second run.
    let mut s = sim();
    set(&mut s, "q", "a");
    s.tick();
    put(&s, "quest.q.kills", 6);
    s.tick();
    assert!(yes(&mut s, "quest_at", step("q", "b")));
    s.ticks(3);
    assert_eq!(var(&s, "quest.q.letters"), RunValue::Int(1));
}

/// A test system that sets a quest's step from the tick phase on a given tick.
#[derive(Default)]
struct SetAt(Option<u64>);

// req: ENG-DLG-052
#[test]
fn a_quest_whose_step_an_effect_set_takes_no_transition_in_that_tick() {
    // From pre-tick, as a topic's `do` arrives: an effect deferred to the next tick.
    let mut s = sim();
    put(&s, "quest.q.kills", 6);
    let fns = s.fns();
    let index = s.effect_index("set_step");
    crate::effects::apply_ui(
        &mut s.f.world,
        Effect::new("t", "t", move |cx| {
            let f = fns.effects[index].clone();
            cx.queue(Effect::new("t", "set_step", move |cx| {
                f(&[step("q", "a")], cx)
            }));
        }),
    );
    s.tick();
    assert!(
        yes(&mut s, "quest_at", step("q", "a")),
        "the rest of the tick at `a`"
    );
    s.tick();
    assert!(
        yes(&mut s, "quest_at", step("q", "b")),
        "advanced in the next tick"
    );
    // From a tick-phase effect.
    let mut s = Sim::with(QUESTS, |w: &mut World, b| {
        w.insert_resource(SetAt::default());
        b.add(Phase::Tick, "set_from_tick", |world, cx| {
            let tick = world.tick();
            if world.resource::<SetAt>().0 == Some(tick) {
                let effects = set_step(world, "q", "a");
                assert!(effects.is_empty());
                crate::effects::queue_effect(
                    world,
                    cx,
                    Effect::new("t", "set_step", |cx| {
                        let _ = set_step(cx.world, "q", "a");
                    }),
                );
            }
        })
        .before("quest_transitions");
    });
    put(&s, "quest.q.kills", 6);
    put(&s, "quest.q.letters", 0);
    let next = s.f.world.tick();
    s.f.world.resource_mut::<SetAt>().0 = Some(next);
    s.tick();
    assert!(yes(&mut s, "quest_at", step("q", "a")));
    s.tick();
    assert!(yes(&mut s, "quest_at", step("q", "b")));
    // `set_step` twice to a step with an effect and journal text: one of each.
    let mut s = sim();
    set(&mut s, "q", "b");
    set(&mut s, "q", "b");
    s.ticks(3);
    assert_eq!(var(&s, "quest.q.letters"), RunValue::Int(1));
    assert_eq!(journal_steps(&s), ["q#b"]);
}

// req: ENG-DLG-053
#[test]
fn entering_a_step_again_adds_another_entry_in_order() {
    let mut s = sim();
    for st in ["a", "b", "a"] {
        set(&mut s, "q", st);
    }
    assert_eq!(journal_steps(&s), ["q#a", "q#b", "q#a"]);
}

// req: ENG-DLG-054
#[test]
fn a_finished_repeatable_quest_starts_again_without_its_journal_entries() {
    let mut s = sim();
    set(&mut s, "q", "a");
    set(&mut s, "bounty", "hunt");
    set(&mut s, "bounty", "paid");
    put(&s, "quest.bounty.done", 1);
    assert!(yes(&mut s, "quest_finished", quest("bounty")));
    set(&mut s, "bounty", "hunt");
    assert!(yes(&mut s, "quest_started", quest("bounty")));
    assert!(yes(&mut s, "quest_at", step("bounty", "hunt")));
    assert_eq!(journal_steps(&s), ["q#a", "bounty#hunt"]);
    assert_eq!(var(&s, "quest.bounty.done"), RunValue::Int(1));
}

/// Saves the world and loads it into a simulation of other content.
fn save_and_load(s: &Sim, content: &str) -> (Sim, Vec<String>) {
    let schema = schema_of(&s.f.world);
    let state = capture(&s.f.world, &s.f.streaming, "vale", 0);
    let decoded = decode_body(&encode_body(&state, &schema).unwrap(), &schema).unwrap();
    let mut loaded = Sim::new(content);
    let table = loaded.f.tables.get("vale").cloned().unwrap_or_default();
    let warnings = install(
        &decoded,
        &mut loaded.f.world,
        &mut loaded.f.streaming,
        &table,
    );
    (loaded, warnings)
}

// req: ENG-DLG-055
#[test]
fn a_finished_quest_whose_end_step_is_gone_stays_finished_with_no_outcome() {
    let mut s = sim();
    set(&mut s, "q", "c");
    let edited = QUESTS
        .replace(
            "[[quest.steps]]\nid = \"c\"\nend = true\njournal = \"Done.\"\n",
            "[[quest.steps]]\nid = \"d\"\nend = true\n",
        )
        .replace("to = \"c\"", "to = \"d\"");
    let (mut loaded, warnings) = save_and_load(&s, &edited);
    let about: Vec<&String> = warnings
        .iter()
        .filter(|w| w.contains("finished quest `q`"))
        .collect();
    assert_eq!(about.len(), 1, "{warnings:?}");
    assert!(yes(&mut loaded, "quest_finished", quest("q")));
    assert_eq!(
        steps_of(&mut loaded, "q", &["a", "b", "d"]),
        [false, false, false]
    );
    set(&mut loaded, "q", "a");
    assert!(yes(&mut loaded, "quest_finished", quest("q")));
    assert!(!yes(&mut loaded, "quest_at", step("q", "a")));
}

// req: ENG-DLG-056
#[test]
fn the_quest_kind_rejects_no_end_step_an_end_step_with_transitions_and_an_unknown_target() {
    let cases = [
        (
            "[[quest]]\nid = \"x\"\ntitle = \"X\"\n\n[[quest.steps]]\nid = \"a\"\n",
            "no end step",
            (5, 1),
        ),
        (
            "[[quest]]\nid = \"x\"\ntitle = \"X\"\n\n[[quest.steps]]\nid = \"a\"\nend = true\nnext = [{ when = \"true\", to = \"a\" }]\n",
            "an end step",
            (8, 8),
        ),
        (
            "[[quest]]\nid = \"x\"\ntitle = \"X\"\n\n[[quest.steps]]\nid = \"a\"\nnext = [{ when = \"true\", to = \"z\" }]\n\n[[quest.steps]]\nid = \"e\"\nend = true\n",
            "`z`",
            (7, 31),
        ),
    ];
    let s = sim();
    for (text, word, at) in cases {
        let files = vec![("q.toml".to_owned(), text.to_owned())];
        let mut kinds = mudwright_content::KindRegistry::with_engine_kinds();
        register_quest_kind(&mut kinds);
        let v = mudwright_content::validate(&files, &kinds, s.logic_registry());
        assert_eq!(v.errors.len(), 1, "{text}: {:?}", v.errors);
        let e = &v.errors[0];
        assert!(e.message.contains(word), "{}", e.message);
        match e.location.position() {
            mudwright_core::Position::LineColumn { line, column } => {
                assert_eq!((*line, *column), at, "{}", e.message);
            }
            other => panic!("{other:?}"),
        }
    }
}

// req: ENG-DLG-058
#[test]
fn quest_states_and_the_journal_survive_a_save_and_load() {
    let mut s = sim();
    set(&mut s, "q", "a");
    set(&mut s, "q", "b");
    set(&mut s, "bounty", "hunt");
    set(&mut s, "bounty", "paid");
    let answers = |s: &mut Sim| {
        let mut out = Vec::new();
        for q in ["q", "chain", "bounty"] {
            out.push(yes(s, "quest_started", quest(q)));
            out.push(yes(s, "quest_finished", quest(q)));
        }
        out.extend(steps_of(s, "q", &["a", "b", "c"]));
        out.extend(steps_of(s, "bounty", &["hunt", "paid"]));
        out
    };
    let before = answers(&mut s);
    assert_eq!(journal(&s.f.world).len(), 4);
    let (mut loaded, warnings) = save_and_load(&s, QUESTS);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(answers(&mut loaded), before);
    assert_eq!(journal(&loaded.f.world), journal(&s.f.world));
}

// req: ENG-DLG-026
#[test]
fn checking_200_quests_of_three_false_transitions_fits_its_budget() {
    let mut content = String::new();
    for i in 0..200 {
        content.push_str(&format!(
            "[[quest]]\nid = \"b{i}\"\ntitle = \"B\"\nvars = {{ kills = 0 }}\n\n[[quest.steps]]\nid = \"a\"\nnext = [{{ when = \"kills > 5\", to = \"e\" }}, {{ when = \"kills > 5\", to = \"e\" }}, {{ when = \"kills > 5\", to = \"e\" }}]\n\n[[quest.steps]]\nid = \"e\"\nend = true\n\n"
        ));
    }
    let mut s = Sim::new(&content);
    for i in 0..200 {
        put(&s, &format!("quest.b{i}.kills"), 0);
        set(&mut s, &format!("b{i}"), "a");
    }
    s.tick();
    // The fastest of 10 batches of 20 ticks, so a batch a shared CI runner preempts
    // doesn't count.
    let ticks = 20;
    let (check, per_tick) = (0..10)
        .map(|_| {
            let _ = s.row_time(mudwright_core::BudgetRow::ContentLogic);
            let start = std::time::Instant::now();
            s.ticks(ticks as usize);
            let per_tick = start.elapsed() / ticks;
            (
                s.row_time(mudwright_core::BudgetRow::ContentLogic) / ticks,
                per_tick,
            )
        })
        .min()
        .unwrap();
    eprintln!("checking 200 quests: {check:?} per tick (a whole tick {per_tick:?})");
    crate::testkit::within_budget(
        "checking 200 quests",
        check,
        std::time::Duration::from_micros(100),
    );
    assert!(yes(&mut s, "quest_started", quest("b0")));
}

const ASK: &str = r#"[[quest]]
id = "smith"
title = "Smith"

[[quest.steps]]
id = "ask_around"
journal = "Ask around."

[[quest.steps]]
id = "after"

[[quest.steps]]
id = "done"
end = true
"#;

// req: ENG-DATA-013
#[test]
fn a_quest_at_a_step_that_still_exists_continues_under_the_new_definition() {
    let mut s = Sim::new(ASK);
    set(&mut s, "smith", "ask_around");
    let edited = ASK
        .replace("Ask around.", "Ask around the village.")
        .replace(
            "[[quest.steps]]\nid = \"ask_around\"",
            "[[quest.steps]]\nid = \"before\"\n\n[[quest.steps]]\nid = \"ask_around\"",
        )
        .replace("[[quest.steps]]\nid = \"after\"\n\n", "");
    let warnings = s.reload_quests(&edited);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(yes(&mut s, "quest_at", step("smith", "ask_around")));
    assert_eq!(journal(&s.f.world)[0].text, "Ask around the village.");
}

// req: ENG-DATA-014
#[test]
fn a_quest_at_a_step_that_is_gone_ends_its_running_state_with_one_warning() {
    let mut s = Sim::new(ASK);
    set(&mut s, "smith", "ask_around");
    let edited = ASK.replace(
        "[[quest.steps]]\nid = \"ask_around\"\njournal = \"Ask around.\"\n\n",
        "",
    );
    let warnings = s.reload_quests(&edited);
    let about: Vec<&String> = warnings
        .iter()
        .filter(|w| {
            w.contains("`smith`") && w.contains("`ask_around`") && w.contains("not started")
        })
        .collect();
    assert_eq!(about.len(), 1, "{warnings:?}");
    assert!(!yes(&mut s, "quest_started", quest("smith")));
    s.ticks(3);
}
