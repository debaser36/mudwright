use mudwright_content::{Names, RunValue, Scope, compile_condition, parse_condition};
use mudwright_core::math::Vec3;
use mudwright_ecs::Transform;

use super::*;
use crate::effects::WorldVars;
use crate::ids::placed_id;
use crate::npc::tests::Sim;
use crate::npc::{Engaged, FullySimulated, SimSettings};
use crate::testkit::{logs, place};

const CHARACTERS: &str = r#"[[character]]
id = "smith"
name = "Smith"
body = "bodies/smith"

[[character]]
id = "guard"
name = "Guard"
body = "bodies/guard"

[[vars]]
id = "world"
vars = { asked = false, rewards = 0 }

"#;

/// The smith and two guards near the player at the origin, and a guard 8 m away.
fn people() -> String {
    place(
        "home",
        0.0,
        "",
        "{ id = \"s\", position = [1, 0, 0], defines = \"smith\" }, { id = \"g1\", position = [2, 0, 0], defines = \"guard\" }, { id = \"g2\", position = [-2, 0, 0], defines = \"guard\" }, { id = \"far\", position = [0, 0, 8], defines = \"guard\" }",
        "tex/other",
    )
}

fn smith() -> u64 {
    placed_id("home", "s")
}

/// A simulation of the people and a dialogue file, with the player at the origin.
fn talk(dialogue: &str) -> Sim {
    let mut s = Sim::new(&format!("{CHARACTERS}{}\n#!dlg\n{dialogue}", people()));
    s.f.update(0.0);
    s.f.settle();
    s.player(Vec3::ZERO);
    s
}

fn start(s: &mut Sim, npc: u64) {
    s.effect("start_conversation", vec![RunValue::Entity(npc)]);
}

fn menu_texts(s: &Sim) -> Vec<String> {
    match shown(&s.f.world) {
        Shown::Menu(items, leave) => items
            .into_iter()
            .map(|(t, _)| t)
            .chain(std::iter::once(leave))
            .collect(),
        other => panic!("not at the menu: {other:?}"),
    }
}

fn line(s: &Sim) -> String {
    match shown(&s.f.world) {
        Shown::Line { text, .. } => text,
        other => panic!("no line: {other:?}"),
    }
}

fn active(s: &Sim) -> bool {
    s.f.world.resource::<Conversation>().active
}

fn var(s: &Sim, name: &str) -> RunValue {
    s.f.world.resource::<WorldVars>().0[&format!("vars.world.{name}")].clone()
}

fn set_var(s: &Sim, name: &str, v: RunValue) {
    s.f.world
        .resource_mut::<WorldVars>()
        .0
        .insert(format!("vars.world.{name}"), v);
}

fn reset_vars(s: &Sim) {
    set_var(s, "asked", RunValue::Bool(false));
    set_var(s, "rewards", RunValue::Int(0));
}

/// Picks the shown entry with this text, then steps the runtime.
fn pick(s: &mut Sim, text: &str) {
    let index = match shown(&s.f.world) {
        Shown::Menu(items, leave) => items
            .iter()
            .map(|(t, _)| t.clone())
            .chain(std::iter::once(leave))
            .position(|t| t == text),
        Shown::Choices(items) => items.iter().position(|(t, _, _)| t == text),
        other => panic!("nothing to pick: {other:?}"),
    };
    pick_choice(&s.f.world, index.unwrap_or_else(|| panic!("no `{text}`")));
    s.tick();
}

fn advance(s: &mut Sim) {
    advance_line(&s.f.world);
    s.tick();
}

const MENU: &str = r#"dialogue a
topic a_new for smith
  menu "New?"
  speaker: Hello.
topic a_five for smith
  order 5
  menu "Five"
  speaker: Five.

dialogue b
topic b_rep for smith
  repeatable
  menu "Rep"
  speaker: Again.
topic b_false for smith
  when false
  menu "False"
  speaker: No.
topic b_told for smith
  menu "Told"
  speaker: Told.
"#;

// req: ENG-DLG-002, ENG-DLG-040
#[test]
fn the_topic_menu_lists_offered_topics_in_order_and_then_the_leave_choice() {
    for _ in 0..10 {
        let mut s = talk(MENU);
        s.f.world.resource_mut::<ToldTopics>().topics = vec!["b#b_rep".into(), "b#b_told".into()];
        start(&mut s, smith());
        s.tick();
        assert_eq!(menu_texts(&s), ["New?", "Rep", "Five", "Goodbye."]);
        // The leave choice ends the conversation in the runtime's next step.
        let index = menu_texts(&s).len() - 1;
        pick_choice(&s.f.world, index);
        assert!(active(&s));
        s.tick();
        assert!(!active(&s));
    }
}

const FLOW: &str = r#"dialogue f
topic chat for smith
  menu "Chat"
  speaker: First.
  choice "Left"
    speaker: Went left.
  choice "Right"
    speaker: Went right.
    -> aside
  speaker: After the group.
topic hidden for smith
  menu "Hidden"
  choice "A"
    when false
    shown
    speaker: a
  choice "B"
    when false
    speaker: b
  speaker: Nothing to pick.
topic three for smith
  menu "Three"
  choice "True"
    speaker: t
  choice "Shown"
    when false
    shown
    speaker: s
  choice "Gone"
    when false
    speaker: g
topic branch for smith
  menu "Branch"
  do vars.world.asked = true
  if vars.world.asked
    speaker: Asked.
  else
    speaker: Not asked.
topic reward for smith
  menu "Reward"
  speaker: Here.
  do vars.world.rewards = vars.world.rewards + 1
  speaker: Enjoy.
  do vars.world.rewards = vars.world.rewards + 10
topic leave for smith
  menu "Leave"
  do vars.world.rewards = vars.world.rewards + 1
  -> end

node aside
  speaker: An aside.
"#;

// req: ENG-DLG-004, ENG-DLG-037
#[test]
fn flow_rejoins_after_a_group_and_a_topics_or_nodes_end_returns_to_the_menu() {
    for (choice, middle) in [("Left", "Went left."), ("Right", "Went right.")] {
        let mut s = talk(FLOW);
        reset_vars(&s);
        start(&mut s, smith());
        s.tick();
        pick(&mut s, "Chat");
        assert_eq!(line(&s), "First.");
        advance(&mut s);
        pick(&mut s, choice);
        assert_eq!(line(&s), middle);
        advance(&mut s);
        if choice == "Left" {
            // The body ended: flow continues after the group, to the topic's last line.
            assert_eq!(line(&s), "After the group.");
        } else {
            // A jump doesn't return: the node ends the topic.
            assert_eq!(line(&s), "An aside.");
        }
        advance(&mut s);
        // Back at the menu, the told topic gone.
        assert!(!menu_texts(&s).contains(&"Chat".to_owned()));
        assert!(told(&s, "f#chat"));
    }
}

fn told(s: &Sim, key: &str) -> bool {
    s.f.world
        .resource::<ToldTopics>()
        .topics
        .contains(&key.to_owned())
}

// req: ENG-DLG-007, ENG-DLG-038
#[test]
fn a_choice_that_doesnt_hold_is_hidden_or_shown_disabled_and_a_group_none_can_pick_is_skipped() {
    let mut s = talk(FLOW);
    reset_vars(&s);
    start(&mut s, smith());
    s.tick();
    pick(&mut s, "Three");
    match shown(&s.f.world) {
        Shown::Choices(items) => {
            let items: Vec<(String, bool)> = items.into_iter().map(|(t, _, ok)| (t, ok)).collect();
            assert_eq!(
                items,
                [("True".to_owned(), true), ("Shown".to_owned(), false)]
            );
        }
        other => panic!("{other:?}"),
    }
    // Picking the disabled one is ignored.
    pick(&mut s, "Shown");
    assert!(matches!(shown(&s.f.world), Shown::Choices(_)));
    pick(&mut s, "True");
    assert_eq!(line(&s), "t");
    advance(&mut s);
    // A group none of whose choices can be picked is skipped.
    pick(&mut s, "Hidden");
    assert_eq!(line(&s), "Nothing to pick.");
}

// req: ENG-DLG-018
#[test]
fn a_condition_after_a_do_sees_its_effect_in_play_and_in_paused() {
    // In Play: the runtime steps in pre-tick, and the effect applies at its end.
    let mut s = talk(FLOW);
    reset_vars(&s);
    start(&mut s, smith());
    s.tick();
    pick(&mut s, "Branch");
    s.tick();
    assert_eq!(line(&s), "Asked.");
    // In Paused: no tick runs; the runtime steps at the end of the UI update.
    let mut s = talk(FLOW);
    reset_vars(&s);
    start(&mut s, smith());
    let ui_step = |s: &mut Sim| {
        crate::access::lend(&mut s.f.world, &mut s.f.streaming, |w| {
            super::super::step_conversation_ui(w);
        });
    };
    ui_step(&mut s);
    let index = menu_texts(&s)
        .iter()
        .position(|t| t == "Branch")
        .unwrap_or_else(|| panic!("{:?}", menu_texts(&s)));
    pick_choice(&s.f.world, index);
    ui_step(&mut s);
    assert_eq!(var(&s, "asked"), RunValue::Bool(true));
    ui_step(&mut s);
    assert_eq!(line(&s), "Asked.");
}

// req: ENG-DLG-006, ENG-DLG-021
#[test]
fn a_topic_is_told_once_it_queues_an_effect_and_an_ended_conversation_runs_nothing_more() {
    let mut s = talk(FLOW);
    reset_vars(&s);
    start(&mut s, smith());
    s.tick();
    pick(&mut s, "Reward");
    assert_eq!(line(&s), "Here.");
    advance(&mut s);
    // The first reward is queued and applied, and the runtime shows the next line.
    s.tick();
    assert_eq!(line(&s), "Enjoy.");
    assert!(told(&s, "f#reward"));
    // Game code ends it at the line before the second `do`.
    end_conversation_now(&mut s.f.world);
    s.ticks(3);
    assert_eq!(
        var(&s, "rewards"),
        RunValue::Int(1),
        "the second never runs"
    );
    assert!(!active(&s));
    // Told: not offered in the next conversation.
    start(&mut s, smith());
    s.tick();
    assert!(!menu_texts(&s).contains(&"Reward".to_owned()));
}

// req: ENG-DLG-036
#[test]
fn a_topic_cut_off_before_its_first_effect_is_not_told() {
    let mut s = talk(FLOW);
    reset_vars(&s);
    start(&mut s, smith());
    s.tick();
    pick(&mut s, "Reward");
    assert_eq!(line(&s), "Here.");
    end_conversation_now(&mut s.f.world);
    assert!(!told(&s, "f#reward"));
    start(&mut s, smith());
    s.tick();
    assert!(menu_texts(&s).contains(&"Reward".to_owned()));
}

// req: ENG-DLG-044
#[test]
fn effects_queued_before_the_end_are_applied() {
    let mut s = talk(FLOW);
    reset_vars(&s);
    start(&mut s, smith());
    s.tick();
    pick(&mut s, "Leave");
    s.tick();
    assert!(!active(&s), "`-> end` ends it");
    assert_eq!(var(&s, "rewards"), RunValue::Int(1));
}

const OPENING: &str = r#"dialogue o
topic first for smith
  opening
  when false
  menu "First"
  speaker: First opening.
topic second for smith
  opening
  menu "Second"
  speaker: Second opening.
topic third for smith
  opening
  menu "Third"
  speaker: Third opening.
topic plain for smith
  menu "Plain"
  speaker: Plain.
"#;

// req: ENG-DLG-005
#[test]
fn the_first_offered_opening_topic_runs_before_the_menu() {
    let mut s = talk(OPENING);
    s.f.world.resource_mut::<ToldTopics>().topics = vec!["o#second".into()];
    start(&mut s, smith());
    s.tick();
    assert_eq!(line(&s), "Third opening.");
    // With none of the three offered, it starts at the menu.
    let mut s = talk(OPENING);
    s.f.world.resource_mut::<ToldTopics>().topics = vec!["o#second".into(), "o#third".into()];
    start(&mut s, smith());
    s.tick();
    assert_eq!(menu_texts(&s), ["Plain", "Goodbye."]);
}

// req: ENG-DLG-012
#[test]
fn start_conversation_does_nothing_while_one_runs_or_for_an_npc_that_cant_talk() {
    let mut s = talk(MENU);
    start(&mut s, smith());
    s.tick();
    let before = s.f.world.resource::<Conversation>().clone();
    let g1 = placed_id("home", "g1");
    start(&mut s, g1);
    assert_eq!(*s.f.world.resource::<Conversation>(), before);
    assert!(!s.f.world.has::<Engaged>(s.live(g1)));
    end_conversation_now(&mut s.f.world);
    // A stored NPC, an inert one, and one 8 m away with a 5 m distance: one debug entry
    // each.
    let g2 = placed_id("home", "g2");
    s.effect("set_inert", vec![RunValue::Entity(g2)]);
    let far = placed_id("home", "far");
    for npc in [g2, far] {
        logs::start();
        start(&mut s, npc);
        assert!(!active(&s));
        let debug: Vec<String> = logs::at(log::Level::Debug)
            .into_iter()
            .filter(|l| l.contains("start_conversation"))
            .collect();
        assert_eq!(debug.len(), 1, "{debug:?}");
    }
    // A stored NPC: the guard is stored once its area unloads.
    let mut s = talk(MENU);
    s.f.update(5000.0);
    s.f.settle();
    assert!(matches!(
        s.f.streaming.resolve(g1),
        crate::stream::Resolved::NotLoaded
    ));
    logs::start();
    start(&mut s, g1);
    assert!(!active(&s));
    let debug: Vec<String> = logs::at(log::Level::Debug)
        .into_iter()
        .filter(|l| l.contains("start_conversation"))
        .collect();
    assert_eq!(debug.len(), 1, "{debug:?}");
}

// req: ENG-DLG-013
#[test]
fn participants_are_engaged_while_they_take_part() {
    let mut s = talk(MENU);
    // The budget is full: one place, taken by the nearer guard.
    s.f.world.resource_mut::<SimSettings>().budget = 1;
    let g2 = placed_id("home", "g2");
    s.f.world
        .get_mut::<Transform>(s.live(g2))
        .unwrap()
        .translation = Vec3::new(0.5, 0.0, 0.0);
    s.tick();
    let e = s.live(smith());
    assert!(!s.f.world.has::<FullySimulated>(e));
    start(&mut s, smith());
    s.tick();
    assert!(
        s.f.world.has::<FullySimulated>(e),
        "fully simulated by the next tick"
    );
    let leave = menu_texts(&s).len() - 1;
    pick_choice(&s.f.world, leave);
    s.tick();
    assert!(
        s.f.world
            .get::<Engaged>(e)
            .is_none_or(|g| !g.reasons.contains(CONVERSATION_REASON))
    );
}

const SHARED: &str = r#"dialogue n
topic news for guard
  menu "News"
  speaker: News.
topic small for guard
  per_entity
  menu "Small talk"
  speaker: Nice weather.
"#;

// req: ENG-DLG-035
#[test]
fn a_per_entity_topic_is_told_per_npc_and_a_shared_one_for_all() {
    let mut s = talk(SHARED);
    let (g1, g2) = (placed_id("home", "g1"), placed_id("home", "g2"));
    for topic in ["News", "Small talk"] {
        start(&mut s, g1);
        s.tick();
        pick(&mut s, topic);
        advance(&mut s);
        end_conversation_now(&mut s.f.world);
    }
    start(&mut s, g2);
    s.tick();
    assert_eq!(menu_texts(&s), ["Small talk", "Goodbye."]);
    end_conversation_now(&mut s.f.world);
    start(&mut s, g1);
    s.tick();
    assert_eq!(menu_texts(&s), ["Goodbye."]);
    // The queries read the same.
    let topic = |t: &str| RunValue::SubEntry("dialogue".into(), "n".into(), t.into());
    assert_eq!(
        s.query("told_by", vec![topic("small"), RunValue::Entity(g1)]),
        RunValue::Bool(true)
    );
    assert_eq!(
        s.query("told_by", vec![topic("small"), RunValue::Entity(g2)]),
        RunValue::Bool(false)
    );
    assert_eq!(s.query("told", vec![topic("news")]), RunValue::Bool(true));
    assert_eq!(
        s.query("in_conversation", vec![RunValue::Entity(g1)]),
        RunValue::Bool(true)
    );
}

// req: ENG-DLG-059
#[test]
fn told_on_a_per_entity_topic_or_told_by_on_a_shared_one_is_invalid() {
    let s = talk(SHARED);
    let mut names = Names::default();
    for c in s.f.all.values() {
        let e = &c.entry;
        for sub in &e.sub_entries {
            names
                .sub_entries
                .entry((e.kind.clone(), e.id.clone()))
                .or_default()
                .push(sub.id.clone());
        }
        names
            .entries
            .entry(e.kind.clone())
            .or_default()
            .push(e.id.clone());
    }
    names.marks.insert(
        ("dialogue".into(), "n".into(), "small".into()),
        vec!["topic".into(), "per_entity".into()],
    );
    names.marks.insert(
        ("dialogue".into(), "n".into(), "news".into()),
        vec!["topic".into()],
    );
    let compile = |text: &str| {
        compile_condition(
            &parse_condition(text).unwrap(),
            s.logic_registry(),
            &names,
            &Scope::default(),
        )
    };
    let e = compile("told(n#small)").unwrap_err();
    assert_eq!(e.at, "told(".len());
    assert!(e.message.contains("told_by"), "{}", e.message);
    let e = compile("not told_by(n#news, player)").unwrap_err();
    assert_eq!(e.at, "not told_by(".len());
    assert!(compile("told(n#news)").is_ok());
    // Validation collects the marks itself: a quest using the wrong one fails the cook.
    let quest = "[[quest]]\nid = \"q\"\ntitle = \"Q\"\n\n[[quest.steps]]\nid = \"a\"\nnext = [{ when = \"told(n#small)\", to = \"e\" }]\n\n[[quest.steps]]\nid = \"e\"\nend = true\n";
    let (v, _) = crate::testkit::validate_content(
        &s.f.world,
        &format!("{CHARACTERS}{quest}\n#!dlg\n{SHARED}"),
        s.logic_registry(),
    );
    assert_eq!(v.errors.len(), 1, "{:?}", v.errors);
    assert!(
        v.errors[0].message.contains("told_by"),
        "{}",
        v.errors[0].message
    );
    assert!(v.get("quest", "q").is_none());
}

// ENG-DLG-057 gets its tag once the test game registers dialogue.
#[test]
fn the_settings_default_as_the_spec_says_and_the_leave_text_is_required() {
    let d = DialogueSettings::default();
    assert_eq!(
        (
            d.detention,
            d.distance,
            d.advance,
            d.reading_base,
            d.reading_per_char
        ),
        (false, 5.0, LineAdvance::Wait, 1.0, 0.05)
    );
    assert!(d.leave_text.is_none());
    let result = std::panic::catch_unwind(|| {
        let mut world = mudwright_ecs::World::new();
        let mut schedule = mudwright_ecs::ScheduleBuilder::new();
        super::super::register_conversations(
            &mut world,
            &mut schedule,
            DialogueSettings::default(),
        );
    });
    let message = result.unwrap_err();
    let message = message
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| message.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default();
    assert!(message.contains("leave text"), "{message}");
}
