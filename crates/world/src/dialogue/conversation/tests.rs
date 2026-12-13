use mudwright_content::{Names, RunValue, Scope, compile_condition, parse_condition};
use mudwright_core::math::Vec3;
use mudwright_ecs::Transform;

use super::*;
use crate::dialogue::voice::{Cue, LineVoice, VoiceClips};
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

[[item]]
id = "letter"
name = "Letter"
mesh = "items/letter"

[[vars]]
id = "world"
vars = { asked = false, rewards = 0 }

"#;

/// The smith and two guards near the player at the origin, and a guard 6 m away.
fn people() -> String {
    place(
        "home",
        0.0,
        "",
        "{ id = \"s\", position = [1, 0, 0], defines = \"smith\" }, { id = \"g1\", position = [2, 0, 0], defines = \"guard\" }, { id = \"g2\", position = [-2, 0, 0], defines = \"guard\" }, { id = \"far\", position = [0, 0, 6], defines = \"guard\" }",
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
  speaker: After the group.
topic wander for smith
  menu "Wander"
  speaker: Off we go.
  -> aside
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
  do give_item(letter)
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
        // The body ended: flow continues after the group, to the topic's last line.
        assert_eq!(line(&s), "After the group.");
        advance(&mut s);
        // Back at the menu, the told topic gone.
        assert!(!menu_texts(&s).contains(&"Chat".to_owned()));
        assert!(told(&s, "f#chat"));
    }
    // A node reached by a jump doesn't return to the topic: its end shows the menu.
    let mut s = talk(FLOW);
    reset_vars(&s);
    start(&mut s, smith());
    s.tick();
    pick(&mut s, "Wander");
    advance(&mut s);
    assert_eq!(line(&s), "An aside.");
    advance(&mut s);
    assert!(!menu_texts(&s).contains(&"Wander".to_owned()));
    assert!(menu_texts(&s).contains(&"Chat".to_owned()));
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

// req: ENG-DLG-018, ENG-DLG-017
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
    let player = s.live(1);
    s.f.world.insert(player, crate::items::Carrier {});
    s.f.streaming.set_counter(1000);
    start(&mut s, smith());
    s.tick();
    pick(&mut s, "Leave");
    s.tick();
    assert!(!active(&s), "`-> end` ends it");
    s.tick();
    let carried: Vec<String> =
        s.f.streaming
            .carried_items(1)
            .into_iter()
            .filter_map(|id| s.f.streaming.entry_of(id).map(|e| e.id))
            .collect();
    assert_eq!(carried, ["letter"]);
}

const WIELD: &str = r#"dialogue smith_arms
topic arms for smith
  menu "Arm yourself."
  do wield(speaker)
  speaker: With what?
"#;

// req: ENG-ANIM-035
#[test]
fn a_wield_in_a_do_line_that_cant_happen_warns_naming_the_stack_and_the_dialogue_entry() {
    logs::start();
    let mut s = talk(WIELD);
    start(&mut s, smith());
    s.tick();
    pick(&mut s, "Arm yourself.");
    s.tick();
    assert_eq!(line(&s), "With what?");
    // The smith isn't an equipped stack, so its `wield` changes nothing.
    assert!(!s.f.streaming.is_wielded(&s.f.world, smith()));
    let warnings: Vec<String> = logs::at(log::Level::Warn)
        .into_iter()
        .filter(|w| w.contains("`wield`"))
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let stack = format!("{:#x}", smith());
    assert!(
        warnings[0].contains("dialogue:smith_arms") && warnings[0].contains(&stack),
        "{warnings:?}"
    );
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
    // An inert NPC, and one 6 m away with a 5 m distance: one debug entry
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
    // At 5.5 m a conversation can't start, but one already running doesn't end there.
    put(&mut s, far, Vec3::new(0.0, 0.0, 5.5));
    start(&mut s, far);
    assert!(!active(&s), "start uses the distance, not the end rule");
    put(&mut s, far, Vec3::new(0.0, 0.0, 4.5));
    start(&mut s, far);
    s.tick();
    assert!(active(&s));
    put(&mut s, far, Vec3::new(0.0, 0.0, 5.5));
    s.tick();
    assert!(active(&s), "running at 5.5 m");
    end_conversation_now(&mut s.f.world);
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

// req: ENG-DLG-057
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

const SPEAKERS: &str = r#"dialogue w
topic with_guard for smith
  with home#g1
  menu "With the guard"
  speaker: Ask him.
  g1: Yes?
topic alone for smith
  menu "Alone"
  speaker: Just us.
"#;

fn put(s: &mut Sim, id: u64, at: Vec3) {
    let e = s.live(id);
    s.f.world.get_mut::<Transform>(e).unwrap().translation = at;
}

// req: ENG-DLG-014
#[test]
fn a_topic_whose_extra_speakers_arent_present_is_not_offered() {
    let mut s = talk(SPEAKERS);
    let g1 = placed_id("home", "g1");
    put(&mut s, g1, Vec3::new(3.0, 0.0, 0.0));
    start(&mut s, smith());
    s.tick();
    assert_eq!(menu_texts(&s), ["Alone", "With the guard", "Goodbye."]);
    end_conversation_now(&mut s.f.world);
    put(&mut s, g1, Vec3::new(20.0, 0.0, 0.0));
    start(&mut s, smith());
    s.tick();
    assert_eq!(menu_texts(&s), ["Alone", "Goodbye."]);
}

/// A conversation in the topic with the guard, who now takes part.
fn with_guard() -> (Sim, u64) {
    let mut s = talk(SPEAKERS);
    start(&mut s, smith());
    s.tick();
    pick(&mut s, "With the guard");
    let g1 = placed_id("home", "g1");
    assert!(s.f.world.resource::<Conversation>().speakers.contains(&g1));
    advance(&mut s);
    match shown(&s.f.world) {
        Shown::Line { by, .. } => assert_eq!(by, Some(g1), "the extra speaker's line"),
        other => panic!("{other:?}"),
    }
    (s, g1)
}

// req: ENG-DLG-020
#[test]
fn a_participant_beyond_the_distance_plus_1_m_ends_the_conversation() {
    let mut s = talk(SPEAKERS);
    start(&mut s, smith());
    s.tick();
    put(&mut s, smith(), Vec3::new(5.9, 0.0, 0.0));
    s.tick();
    assert!(active(&s), "at 5.9 m");
    put(&mut s, smith(), Vec3::new(6.1, 0.0, 0.0));
    s.tick();
    assert!(!active(&s), "at 6.1 m");
    // So does an extra speaker.
    let (mut s, g1) = with_guard();
    put(&mut s, g1, Vec3::new(0.0, 0.0, 6.1));
    s.tick();
    assert!(!active(&s));
}

// req: ENG-DLG-041
#[test]
fn a_participant_that_stops_being_live_or_becomes_inert_ends_the_conversation() {
    let (mut s, g1) = with_guard();
    s.f.streaming.destroy(&mut s.f.world, g1);
    s.tick();
    assert!(!active(&s), "the extra speaker despawned");
    let mut s = talk(SPEAKERS);
    start(&mut s, smith());
    s.tick();
    s.effect("set_inert", vec![RunValue::Entity(smith())]);
    s.tick();
    assert!(!active(&s), "the owner became inert");
}

const GUARD_TALK: &str = r#"dialogue gt
topic hello for guard
  repeatable
  menu "Hello"
  speaker: Hm.
"#;

/// The routine guard asleep at home just before its period changes at 06:00, with the
/// player beside it.
fn at_dawn(detention: bool) -> (Sim, u64) {
    let content = format!(
        "{}\n#!dlg\n{GUARD_TALK}",
        crate::sim::tests::region(crate::sim::tests::GUARD, crate::sim::tests::ROLES, "")
    );
    let mut s = Sim::new(&content);
    s.f.world.resource_mut::<DialogueSettings>().detention = detention;
    s.set_time(5, 59);
    s.f.update(0.0);
    s.f.settle();
    s.player(Vec3::new(0.0, 0.0, 2.0));
    let g = placed_id("home", "g");
    s.ticks(2);
    assert_eq!(s.at(g), Vec3::ZERO);
    (s, g)
}

// req: ENG-DLG-015
#[test]
fn a_detained_participants_routine_doesnt_move_it_while_it_takes_part() {
    let (mut s, g) = at_dawn(true);
    start(&mut s, g);
    s.tick();
    // 06:00 passes 30 clock seconds later, at 2 ticks a clock second.
    s.ticks(200);
    assert_eq!(s.at(g), Vec3::ZERO, "it stays");
    let leave = menu_texts(&s).len() - 1;
    pick_choice(&s.f.world, leave);
    s.ticks(60);
    assert!(s.at(g).x > 0.1, "it walks to its post: {:?}", s.at(g));
    // With the setting off, it walks at the period change, conversation or not.
    let (mut s, g) = at_dawn(false);
    start(&mut s, g);
    s.tick();
    s.ticks(200);
    assert!(s.at(g).x > 0.1, "{:?}", s.at(g));
}

// req: ENG-DLG-016
#[test]
fn ending_detention_leaves_a_suspension_in_place() {
    let (mut s, g) = at_dawn(true);
    s.effect("suspend_routine", vec![RunValue::Entity(g)]);
    start(&mut s, g);
    s.tick();
    let leave = menu_texts(&s).len() - 1;
    pick_choice(&s.f.world, leave);
    s.ticks(300);
    assert_eq!(
        s.query("routine_suspended", vec![RunValue::Entity(g)]),
        RunValue::Bool(true)
    );
    assert_eq!(s.at(g), Vec3::ZERO, "it doesn't walk");
}

const VOICED: &str = r#"dialogue v
topic speak for smith
  menu "Speak"
  speaker: Twenty characters ok #line:rrrrr1
  speaker: A voiced line. #line:vvvvv1
  speaker: After it. #line:vvvvv2
"#;

/// The voice events sent, as a test system read them.
#[derive(Default)]
struct Voices(Vec<LineVoice>);

/// The people with voiced lines, the 4 s clip of `vvvvv1`, and a log of voice events.
fn voiced(advance: LineAdvance) -> Sim {
    let mut s = Sim::with(
        &format!("{CHARACTERS}{}\n#!dlg\n{VOICED}", people()),
        |w, b| {
            w.insert_resource(Voices::default());
            b.add(mudwright_ecs::Phase::PostTick, "voices", |world, _| {
                let got = world
                    .try_resource_mut::<VoiceClips>()
                    .map(|mut v| v.take_voices())
                    .unwrap_or_default();
                world.resource_mut::<Voices>().0.extend(got);
            });
        },
    );
    s.f.update(0.0);
    s.f.settle();
    s.player(Vec3::ZERO);
    s.f.world.resource_mut::<DialogueSettings>().advance = advance;
    s.f.world
        .insert_resource(VoiceClips::from_lengths(Box::new(|tag| {
            (tag == "vvvvv1").then(|| std::time::Duration::from_secs(4))
        })));
    s
}

fn voices(s: &Sim) -> Vec<LineVoice> {
    s.f.world.resource::<Voices>().0.clone()
}

/// One frame of 1/60 s: its time passes for the line, then a tick runs.
fn frame(s: &mut Sim) {
    pass_line_time(&s.f.world, std::time::Duration::from_secs_f64(1.0 / 60.0));
    s.tick();
}

/// Frames until the shown line changes, at most `limit`.
fn frames_until_next(s: &mut Sim, limit: usize) -> Option<usize> {
    let before = shown(&s.f.world);
    (1..=limit).find(|_| {
        frame(s);
        shown(&s.f.world) != before
    })
}

// req: ENG-DLG-019
#[test]
fn a_line_that_advances_on_its_own_lasts_its_reading_time_in_real_time() {
    for rate in [30, 60] {
        let mut s = voiced(LineAdvance::Auto);
        crate::clock::set_clock_rate_hook(&s.f.world, rate);
        start(&mut s, smith());
        s.tick();
        pick(&mut s, "Speak");
        assert_eq!(line(&s).chars().count(), 20);
        // 1 s plus 20 times 0.05 s: 2 s, 120 frames.
        let frames = frames_until_next(&mut s, 400).unwrap();
        assert!(
            (119..=121).contains(&frames),
            "{frames} frames at rate {rate}"
        );
    }
}

// req: ENG-DLG-045
#[test]
fn a_voiced_line_lasts_its_clip_then_waits_or_advances() {
    for advance in [LineAdvance::Wait, LineAdvance::Auto] {
        let mut s = voiced(advance);
        start(&mut s, smith());
        s.tick();
        pick(&mut s, "Speak");
        if advance == LineAdvance::Wait {
            advance_line(&s.f.world);
        }
        frames_until_next(&mut s, 400).unwrap();
        assert_eq!(line(&s), "A voiced line.");
        assert_eq!(
            voices(&s),
            [LineVoice {
                tag: "vvvvv1".into(),
                cue: Cue::Play,
                by: Some(smith()),
                bark: false,
            }]
        );
        match advance {
            LineAdvance::Wait => {
                // The advance command is ignored while the clip plays, up to 3.9 s.
                for _ in 0..234 {
                    advance_line(&s.f.world);
                    frame(&mut s);
                }
                assert_eq!(line(&s), "A voiced line.");
                // After the clip, it waits 60 s more without input.
                for _ in 0..(6 + 3600) {
                    frame(&mut s);
                }
                assert_eq!(line(&s), "A voiced line.");
                advance_line(&s.f.world);
                frame(&mut s);
                assert_eq!(line(&s), "After it.");
            }
            LineAdvance::Auto => {
                let frames = frames_until_next(&mut s, 400).unwrap();
                assert!((240..=241).contains(&frames), "{frames}");
            }
        }
    }
}

// req: ENG-DLG-046
#[test]
fn the_skip_command_ends_the_line_at_once_and_stops_its_clip() {
    let mut s = voiced(LineAdvance::Wait);
    start(&mut s, smith());
    s.tick();
    pick(&mut s, "Speak");
    advance(&mut s);
    assert_eq!(line(&s), "A voiced line.");
    for _ in 0..60 {
        frame(&mut s);
    }
    skip_line(&s.f.world);
    s.tick();
    assert_eq!(line(&s), "After it.");
    assert_eq!(
        voices(&s).last(),
        Some(&LineVoice {
            tag: "vvvvv1".into(),
            cue: Cue::Stop,
            by: None,
            bark: false,
        })
    );

    // A conversation that ends while the clip plays stops it too.
    let mut s = voiced(LineAdvance::Wait);
    start(&mut s, smith());
    s.tick();
    pick(&mut s, "Speak");
    advance(&mut s);
    assert_eq!(line(&s), "A voiced line.");
    frame(&mut s);
    end_conversation_now(&mut s.f.world);
    s.tick();
    assert_eq!(
        voices(&s).last(),
        Some(&LineVoice {
            tag: "vvvvv1".into(),
            cue: Cue::Stop,
            by: None,
            bark: false,
        })
    );
}

/// The cues sent so far, including those not yet read by a tick.
fn cues(s: &Sim) -> Vec<Cue> {
    let pending = s.f.world.resource_mut::<VoiceClips>().take_voices();
    s.f.world.resource_mut::<Voices>().0.extend(pending);
    voices(s).iter().map(|v| v.cue).collect()
}

/// A frame whose time doesn't count for the line, as under a pause menu: the runtime steps
/// at the end of the UI update.
fn frozen_frame(s: &mut Sim) {
    freeze_line(&s.f.world);
    crate::access::lend(
        &mut s.f.world,
        &mut s.f.streaming,
        super::super::step_conversation_ui,
    );
}

// req: ENG-AUD-021
#[test]
fn a_frozen_line_pauses_its_clip_once_and_time_passing_again_resumes_it() {
    let mut s = voiced(LineAdvance::Wait);
    start(&mut s, smith());
    s.tick();
    pick(&mut s, "Speak");
    assert_eq!(line(&s), "Twenty characters ok");
    // A line without a clip freezes without a cue.
    frozen_frame(&mut s);
    assert_eq!(cues(&s), []);
    // A voiced line that starts frozen starts its clip paused.
    advance_line(&s.f.world);
    frozen_frame(&mut s);
    assert_eq!(line(&s), "A voiced line.");
    frozen_frame(&mut s);
    assert_eq!(cues(&s), [Cue::Play, Cue::Pause]);
    frame(&mut s);
    // Each freeze pauses it once, and each frame that counts after one resumes it.
    for _ in 0..3 {
        frozen_frame(&mut s);
    }
    frame(&mut s);
    frame(&mut s);
    assert_eq!(
        cues(&s),
        [Cue::Play, Cue::Pause, Cue::Resume, Cue::Pause, Cue::Resume]
    );
    // Ended while frozen, the clip stops, and nothing resumes.
    frozen_frame(&mut s);
    end_conversation_now(&mut s.f.world);
    frame(&mut s);
    assert_eq!(cues(&s)[5..], [Cue::Pause, Cue::Stop]);
}

const BARKS: &str = r#"dialogue bk
node call
  speaker: Twenty characters ok
  if true
    speaker: And twenty more, yes
node choice_node
  speaker: Hi.
  choice "x"
    speaker: y
node jump_node
  -> call
node do_node
  do vars.world.asked = true
node label_node
  player: Hi.
topic hi for smith
  menu "Hi"
  speaker: Hello.
"#;

fn barking(s: &Sim, id: u64) -> bool {
    s.f.world.has::<crate::dialogue::Barking>(s.live(id))
}

fn bark(s: &mut Sim, id: u64) {
    s.effect(
        "say",
        vec![
            RunValue::Entity(id),
            RunValue::SubEntry("dialogue".into(), "bk".into(), "call".into()),
        ],
    );
}

// req: ENG-DLG-032, ENG-DLG-047
#[test]
fn say_plays_a_node_as_a_bark_on_its_own_without_engaging_or_detaining() {
    let mut s = talk(BARKS);
    s.f.world.resource_mut::<DialogueSettings>().detention = true;
    assert_eq!(
        s.f.world.resource::<DialogueSettings>().advance,
        LineAdvance::Wait
    );
    bark(&mut s, smith());
    let e = s.live(smith());
    let mut lines: Vec<String> = Vec::new();
    let mut frames = 0;
    while barking(&s, smith()) && frames < 1000 {
        frame(&mut s);
        frames += 1;
        for crate::dialogue::ShownBark { by: npc, text, .. } in crate::dialogue::barks(&s.f.world) {
            assert_eq!(npc, smith());
            if lines.last() != Some(&text) {
                lines.push(text);
            }
        }
        assert!(!s.f.world.has::<Engaged>(e));
        assert!(!s.f.world.has::<crate::npc::Detained>(e));
    }
    assert_eq!(lines, ["Twenty characters ok", "And twenty more, yes"]);
    // Two lines of 20 characters, 2 s each, with no input.
    assert!((239..=242).contains(&frames), "{frames} frames");
}

// req: ENG-DLG-033
#[test]
fn a_say_naming_a_node_that_cant_be_a_bark_is_invalid_at_the_offending_element() {
    let s = talk(BARKS);
    let mut quests = String::new();
    for (i, node) in ["choice_node", "jump_node", "do_node", "label_node"]
        .iter()
        .enumerate()
    {
        quests.push_str(&format!(
            "[[quest]]\nid = \"q{i}\"\ntitle = \"Q\"\n\n[[quest.steps]]\nid = \"e\"\nend = true\neffects = ['say(home#s, bk#{node})']\n\n"
        ));
    }
    let (v, _) = crate::testkit::validate_content(
        &s.f.world,
        &format!("{CHARACTERS}{}{quests}\n#!dlg\n{BARKS}", people()),
        s.logic_registry(),
    );
    let mut at: Vec<(u32, String)> = v
        .errors
        .iter()
        .map(|e| {
            assert_eq!(e.location.file(), "d.dlg", "{e}");
            match e.location.position() {
                mudwright_core::Position::LineColumn { line, .. } => {
                    (*line, e.location.entry().to_owned())
                }
                other => panic!("{other:?}"),
            }
        })
        .collect();
    at.sort();
    // The choice, the jump, the `do`, and the `player` line.
    assert_eq!(
        at,
        [
            (8, "q0".to_owned()),
            (11, "q1".to_owned()),
            (13, "q2".to_owned()),
            (15, "q3".to_owned())
        ],
        "{:?}",
        v.errors
    );
    assert!(
        v.errors
            .iter()
            .all(|e| e.message.contains("can't be a bark"))
    );
}

// req: ENG-DLG-048
#[test]
fn starting_a_conversation_with_a_barking_npc_cuts_the_bark_off() {
    let mut s = talk(BARKS);
    bark(&mut s, smith());
    for _ in 0..60 {
        frame(&mut s);
    }
    assert!(barking(&s, smith()));
    start(&mut s, smith());
    for _ in 0..300 {
        frame(&mut s);
        assert!(
            crate::dialogue::barks(&s.f.world).is_empty(),
            "the second line never shows"
        );
    }
    assert!(!barking(&s, smith()));
    assert!(active(&s));
}

// req: ENG-DLG-049
#[test]
fn say_does_nothing_for_an_npc_barking_talking_not_live_or_inert() {
    let debug_after = |s: &mut Sim, id: u64| -> usize {
        logs::start();
        bark(s, id);
        logs::at(log::Level::Debug)
            .into_iter()
            .filter(|l| l.contains("`say("))
            .count()
    };
    let mut s = talk(BARKS);
    let (g1, g2) = (placed_id("home", "g1"), placed_id("home", "g2"));
    // Barking.
    bark(&mut s, smith());
    s.tick();
    assert_eq!(debug_after(&mut s, smith()), 1);
    // In a conversation.
    start(&mut s, g1);
    s.tick();
    assert_eq!(debug_after(&mut s, g1), 1);
    assert!(!barking(&s, g1));
    // Inert.
    s.effect("set_inert", vec![RunValue::Entity(g2)]);
    assert_eq!(debug_after(&mut s, g2), 1);
    s.tick();
    assert!(!barking(&s, g2));
    // Not live: stored once its area unloads.
    let mut s = talk(BARKS);
    s.f.update(5000.0);
    s.f.settle();
    assert_eq!(debug_after(&mut s, g1), 1);
}

// req: ENG-DLG-034
#[test]
fn building_the_menu_of_200_topics_fits_its_budget() {
    let mut dialogue = String::new();
    for d in 0..20 {
        dialogue.push_str(&format!("dialogue d{d}\nvar asked = false\n"));
        for t in 0..10 {
            dialogue.push_str(&format!(
                "topic t{t} for smith\n  when not asked\n  menu \"Topic {d}.{t}\"\n  speaker: Hi.\n"
            ));
        }
    }
    let mut s = talk(&dialogue);
    let runs = 200;
    let (count, spent) = crate::access::lend(&mut s.f.world, &mut s.f.streaming, |w| {
        let count = menu(w, smith()).len();
        let start = std::time::Instant::now();
        for _ in 0..runs {
            std::hint::black_box(menu(w, smith()));
        }
        (count, start.elapsed())
    });
    assert_eq!(count, 200);
    let per_menu = spent / runs;
    eprintln!("a menu of 200 topics takes {per_menu:?}");
    crate::testkit::within_budget(
        "a menu of 200 topics",
        per_menu,
        std::time::Duration::from_micros(100),
    );
}

/// Saves the world and loads it into a simulation of other content, with its areas spawned
/// and the player beside the smith again.
fn save_and_load(s: &Sim, dialogue: &str) -> (Sim, Vec<String>) {
    use crate::state::{capture, decode_body, encode_body, install, schema_of};
    let schema = schema_of(&s.f.world);
    let state = capture(&s.f.world, &s.f.streaming, "vale", 0);
    let decoded = decode_body(&encode_body(&state, &schema).unwrap(), &schema).unwrap();
    let mut loaded = Sim::new(&format!("{CHARACTERS}{}\n#!dlg\n{dialogue}", people()));
    let table = loaded.f.tables.get("vale").cloned().unwrap_or_default();
    let warnings = install(
        &decoded,
        &mut loaded.f.world,
        &mut loaded.f.streaming,
        &table,
    );
    loaded.f.update(0.0);
    loaded.f.settle();
    if loaded.f.streaming.player_entity().is_none() {
        loaded.player(Vec3::ZERO);
    }
    (loaded, warnings)
}

/// Applies edited dialogue as hot reload does, returning the warnings.
fn reload(s: &mut Sim, dialogue: &str) -> Vec<String> {
    let entries = crate::testkit::checked(
        &s.f.world,
        &format!("{CHARACTERS}{}\n#!dlg\n{dialogue}", people()),
        s.logic_registry(),
    );
    let table = std::sync::Arc::new(DialogueTable::of(&entries));
    crate::access::lend(&mut s.f.world, &mut s.f.streaming, |w| {
        super::super::reload_dialogues(w, table)
    })
}

const SAVED: &str = r#"dialogue sv
topic talk for smith
  menu "Talk" #line:sssss0
  speaker: First line. #line:sssss1
  speaker: Second line. #line:sssss2
  choice "Yes" #line:sssss3
    speaker: Yes then. #line:sssss4
  choice "No" #line:sssss5
    speaker: No then. #line:sssss6
topic tally for smith
  menu "Count" #line:sssss7
  do vars.world.rewards = vars.world.rewards + 1
  speaker: Counted. #line:sssss8
  -> deep
node deep
  speaker: Deep one. #line:dddd01
  speaker: Deep two. #line:dddd02
"#;

// req: ENG-DLG-022
#[test]
fn loading_a_save_taken_in_a_conversation_resumes_at_its_wait_point() {
    let mut s = talk(SAVED);
    start(&mut s, smith());
    s.tick();
    pick(&mut s, "Talk");
    advance(&mut s);
    assert_eq!(line(&s), "Second line.");
    let (mut loaded, warnings) = save_and_load(&s, SAVED);
    assert!(warnings.is_empty(), "{warnings:?}");
    loaded.tick();
    assert_eq!(line(&loaded), "Second line.", "the line from its start");
    // At a choice group, the group.
    advance(&mut s);
    assert!(matches!(shown(&s.f.world), Shown::Choices(_)));
    let (mut loaded, _) = save_and_load(&s, SAVED);
    loaded.tick();
    match shown(&loaded.f.world) {
        Shown::Choices(items) => assert_eq!(items.len(), 2),
        other => panic!("{other:?}"),
    }
    pick(&mut loaded, "No");
    assert_eq!(line(&loaded), "No then.");
}

/// A conversation at the node's second line.
fn in_the_node() -> Sim {
    let mut s = talk(SAVED);
    reset_vars(&s);
    start(&mut s, smith());
    s.tick();
    pick(&mut s, "Count");
    s.tick();
    assert_eq!(line(&s), "Counted.");
    advance(&mut s);
    advance(&mut s);
    assert_eq!(line(&s), "Deep two.");
    s
}

// req: ENG-DLG-023
#[test]
fn hot_reload_keeps_the_position_while_it_resolves_and_otherwise_falls_back() {
    // Editing the line's text shows the new text.
    let mut s = in_the_node();
    let warnings = reload(&mut s, &SAVED.replace("Deep two.", "Deep two, edited."));
    assert!(warnings.is_empty(), "{warnings:?}");
    s.tick();
    assert_eq!(line(&s), "Deep two, edited.");
    // Inserting a line before it keeps the conversation at the same line.
    let mut s = in_the_node();
    let inserted = SAVED.replace(
        "  speaker: Deep one. #line:dddd01\n",
        "  speaker: Deep one. #line:dddd01\n  speaker: New. #line:dddd09\n",
    );
    assert!(reload(&mut s, &inserted).is_empty());
    s.tick();
    assert_eq!(line(&s), "Deep two.");
    // Removing the line returns it to the topic menu, with one warning.
    let mut s = in_the_node();
    let warnings = reload(
        &mut s,
        &SAVED.replace("  speaker: Deep two. #line:dddd02\n", ""),
    );
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    s.tick();
    assert!(menu_texts(&s).contains(&"Talk".to_owned()));
    // Removing the node ends it, with one warning naming the entry and node.
    let mut s = in_the_node();
    let gone = SAVED.replace("  -> deep\n", "").replace(
        "node deep\n  speaker: Deep one. #line:dddd01\n  speaker: Deep two. #line:dddd02\n",
        "",
    );
    let warnings = reload(&mut s, &gone);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("sv#deep"), "{warnings:?}");
    assert!(!active(&s));
    s.ticks(3);
}

// req: ENG-DLG-043
#[test]
fn a_save_after_a_do_applies_its_effect_exactly_once() {
    let mut s = talk(SAVED);
    reset_vars(&s);
    start(&mut s, smith());
    s.tick();
    pick(&mut s, "Count");
    // The save point after the `do`'s tick.
    assert_eq!(var(&s, "rewards"), RunValue::Int(1));
    let (mut loaded, _) = save_and_load(&s, SAVED);
    loaded.ticks(3);
    assert_eq!(line(&loaded), "Counted.");
    assert_eq!(
        var(&loaded, "rewards"),
        RunValue::Int(1),
        "one higher than before the topic"
    );
}

// req: ENG-DLG-042
#[test]
fn loading_engages_and_detains_the_participants_again() {
    let mut s = talk(SAVED);
    s.f.world.resource_mut::<DialogueSettings>().detention = true;
    start(&mut s, smith());
    s.tick();
    let (mut loaded, _) = save_and_load(&s, SAVED);
    loaded.f.world.resource_mut::<DialogueSettings>().detention = true;
    loaded.tick();
    let e = loaded.live(smith());
    assert!(
        loaded
            .f
            .world
            .get::<Engaged>(e)
            .is_some_and(|g| g.reasons.contains(CONVERSATION_REASON))
    );
    assert!(loaded.f.world.has::<crate::npc::Detained>(e));
}

// req: ENG-DLG-030
#[test]
fn the_told_set_and_per_entity_marks_survive_a_save_and_load() {
    let mut s = talk(SHARED);
    let g1 = placed_id("home", "g1");
    for topic in ["News", "Small talk"] {
        start(&mut s, g1);
        s.tick();
        pick(&mut s, topic);
        advance(&mut s);
        end_conversation_now(&mut s.f.world);
    }
    let topic = |t: &str| RunValue::SubEntry("dialogue".into(), "n".into(), t.into());
    let answers = |s: &mut Sim| {
        [
            s.query("told", vec![topic("news")]),
            s.query("told_by", vec![topic("small"), RunValue::Entity(g1)]),
            s.query(
                "told_by",
                vec![topic("small"), RunValue::Entity(placed_id("home", "g2"))],
            ),
        ]
    };
    let before = answers(&mut s);
    assert_eq!(before, [true, true, false].map(RunValue::Bool));
    let (mut loaded, _) = save_and_load(&s, SHARED);
    assert_eq!(answers(&mut loaded), before);
}

// req: ENG-DLG-031
#[test]
fn marks_of_content_that_no_longer_exists_are_dropped_with_a_warning_each() {
    // A save after telling `news` and entering a quest step with journal text.
    let quest = "[[quest]]\nid = \"q\"\ntitle = \"Q\"\n\n[[quest.steps]]\nid = \"a\"\njournal = \"A.\"\n\n[[quest.steps]]\nid = \"b\"\n\n[[quest.steps]]\nid = \"e\"\nend = true\n";
    let content =
        |dialogue: &str, quest: &str| format!("{CHARACTERS}{}{quest}\n#!dlg\n{dialogue}", people());
    let mut s = Sim::new(&content(SHARED, quest));
    s.f.update(0.0);
    s.f.settle();
    s.player(Vec3::ZERO);
    let g1 = placed_id("home", "g1");
    start(&mut s, g1);
    s.tick();
    pick(&mut s, "News");
    advance(&mut s);
    end_conversation_now(&mut s.f.world);
    for step in ["a", "b"] {
        s.effect(
            "set_step",
            vec![RunValue::SubEntry("quest".into(), "q".into(), step.into())],
        );
    }
    let schema = crate::state::schema_of(&s.f.world);
    let state = crate::state::capture(&s.f.world, &s.f.streaming, "vale", 0);
    let decoded = crate::state::decode_body(
        &crate::state::encode_body(&state, &schema).unwrap(),
        &schema,
    )
    .unwrap();
    // Loaded with the topic and the step gone.
    let no_news = SHARED.replace(
        "topic news for guard\n  menu \"News\"\n  speaker: News.\n",
        "",
    );
    let no_step = quest.replace("[[quest.steps]]\nid = \"a\"\njournal = \"A.\"\n\n", "");
    let mut loaded = Sim::new(&content(&no_news, &no_step));
    let table = loaded.f.tables.get("vale").cloned().unwrap_or_default();
    let warnings = crate::state::install(
        &decoded,
        &mut loaded.f.world,
        &mut loaded.f.streaming,
        &table,
    );
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings.iter().any(|w| w.contains("n#news")));
    assert!(warnings.iter().any(|w| w.contains("journal entry")));
    assert!(loaded.f.world.resource::<ToldTopics>().topics.is_empty());
    assert!(crate::quest::journal(&loaded.f.world).is_empty());
    // By hot reload: removing a told topic drops its mark.
    let mut s = talk(SHARED);
    start(&mut s, g1);
    s.tick();
    pick(&mut s, "News");
    advance(&mut s);
    end_conversation_now(&mut s.f.world);
    let warnings = reload(&mut s, &no_news);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    // Changing a told shared topic to per-entity offers it again to every NPC.
    let mut s = talk(SHARED);
    start(&mut s, g1);
    s.tick();
    pick(&mut s, "News");
    advance(&mut s);
    end_conversation_now(&mut s.f.world);
    let warnings = reload(
        &mut s,
        &SHARED.replace(
            "topic news for guard\n",
            "topic news for guard\n  per_entity\n",
        ),
    );
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    for g in [g1, placed_id("home", "g2")] {
        start(&mut s, g);
        s.tick();
        assert!(menu_texts(&s).contains(&"News".to_owned()), "{g:#x}");
        end_conversation_now(&mut s.f.world);
    }
}

const QUEST_VARS: &str = "[[quest]]\nid = \"q\"\ntitle = \"Q\"\nvars = { tries = 0 }\n\n[[quest.steps]]\nid = \"a\"\neffects = ['vars.world.rewards = vars.world.rewards + 1', 'vars.world.asked = not vars.world.asked']\nnext = [{ when = \"tries > 0\", to = \"b\" }]\n\n[[quest.steps]]\nid = \"b\"\n\n[[quest.steps]]\nid = \"e\"\nend = true\n";

const READS_QUEST: &str = r#"dialogue rq
topic try for smith
  menu "Try"
  if quest.q.tries == 0
    do quest.q.tries = quest.q.tries + 1
  speaker: Tried.
topic same for smith
  menu "Same"
  do vars.world.rewards = vars.world.rewards + 1
  do vars.world.asked = not vars.world.asked
  speaker: Done.
"#;

fn quest_talk() -> Sim {
    let mut s = Sim::new(&format!(
        "{CHARACTERS}{}{QUEST_VARS}\n#!dlg\n{READS_QUEST}",
        people()
    ));
    s.f.update(0.0);
    s.f.settle();
    s.player(Vec3::ZERO);
    reset_vars(&s);
    s.f.world
        .resource_mut::<WorldVars>()
        .0
        .insert("quest.q.tries".into(), RunValue::Int(0));
    s
}

// req: ENG-DATA-019
#[test]
fn a_dialogue_reads_and_changes_a_quests_variable_by_its_full_name() {
    let mut s = quest_talk();
    s.effect(
        "set_step",
        vec![RunValue::SubEntry("quest".into(), "q".into(), "a".into())],
    );
    s.ticks(3);
    let at = |s: &mut Sim, step: &str| {
        s.query(
            "quest_at",
            vec![RunValue::SubEntry("quest".into(), "q".into(), step.into())],
        ) == RunValue::Bool(true)
    };
    assert!(at(&mut s, "a"), "nothing advances it yet");
    start(&mut s, smith());
    s.tick();
    pick(&mut s, "Try");
    assert_eq!(
        s.f.world.resource::<WorldVars>().0["quest.q.tries"],
        RunValue::Int(1)
    );
    // The quest's condition sees it in the next tick.
    s.tick();
    assert_eq!(
        s.query(
            "quest_at",
            vec![RunValue::SubEntry("quest".into(), "q".into(), "b".into())]
        ),
        RunValue::Bool(true)
    );
}

// req: ENG-DATA-026
#[test]
fn an_effect_list_compiles_the_same_in_both_source_formats() {
    use mudwright_assets::{Package, write_package};
    let s = quest_talk();
    let entries = crate::testkit::checked(
        &s.f.world,
        &format!("{CHARACTERS}{}{QUEST_VARS}\n#!dlg\n{READS_QUEST}", people()),
        s.logic_registry(),
    );
    // Through the cooked form.
    let dir = crate::testkit::Dir::new();
    let path = dir.0.join("c.mwpk");
    let validated = mudwright_content::Validated {
        entries: entries
            .iter()
            .map(|c| ((c.entry.kind.clone(), c.entry.id.clone()), c.clone()))
            .collect(),
        ..Default::default()
    };
    let mut kinds = mudwright_content::KindRegistry::with_engine_kinds();
    crate::place::register_world_kinds(&mut kinds, std::sync::Arc::new(crate::place::NoBounds));
    write_package(&path, &mudwright_content::cook_entries(&validated, &kinds)).unwrap();
    let package = Package::open(&path).unwrap();
    let quest = mudwright_content::read_entry(&package, "quest", "q").unwrap();
    let dialogue = mudwright_content::read_entry(&package, "dialogue", "rq").unwrap();
    let toml: Vec<_> = quest
        .effects
        .iter()
        .find(|(p, _)| p == "steps#a.effects")
        .map(|(_, e)| e.clone())
        .unwrap();
    let dlg: Vec<_> = dialogue
        .effects
        .iter()
        .filter(|(p, _)| p.starts_with("topics#same."))
        .flat_map(|(_, e)| e.clone())
        .collect();
    assert_eq!(toml.len(), 2);
    assert_eq!(toml, dlg);
}

// req: ENG-DLG-003
#[test]
fn a_mod_adds_a_topic_to_a_game_character_without_replacing_an_entry() {
    use mudwright_content::{Layer, validate_stack};
    let s = talk(MENU);
    let game = format!("{CHARACTERS}{}", people());
    let mut kinds = mudwright_content::KindRegistry::with_engine_kinds();
    crate::place::register_world_kinds(&mut kinds, std::sync::Arc::new(crate::place::NoBounds));
    crate::define::EntityKinds::new(crate::define::ComponentTypes::of(&s.f.world))
        .register(&mut kinds);
    let layers = [
        Layer {
            mod_id: None,
            files: vec![
                (
                    "r.toml".to_owned(),
                    "[[region]]\nid = \"vale\"\n".to_owned(),
                ),
                ("p.toml".to_owned(), game),
                ("d.dlg".to_owned(), MENU.to_owned()),
            ],
        },
        Layer {
            mod_id: Some("gossip".to_owned()),
            files: vec![(
                "gossip/smith.dlg".to_owned(),
                "dialogue gossip\ntopic rumours for smith\n  menu \"Rumours?\" #line:gggg01\n  speaker: They say... #line:gggg02\n".to_owned(),
            )],
        },
    ];
    let report = validate_stack(&layers, &kinds, s.logic_registry());
    assert!(report.mods[0].active, "{:?}", report.mods[0].errors);
    let mut s = s;
    crate::dialogue::set_dialogues(
        &s.f.world,
        std::sync::Arc::new(DialogueTable::of(report.content.entries.values())),
    );
    start(&mut s, smith());
    s.tick();
    assert!(
        menu_texts(&s).contains(&"Rumours?".to_owned()),
        "{:?}",
        menu_texts(&s)
    );
    assert!(
        menu_texts(&s).contains(&"New?".to_owned()),
        "the game's topics stay"
    );
}

// req: ENG-DLG-009
#[test]
fn an_untagged_line_plays_in_a_development_build() {
    // MENU's lines carry no tags.
    let mut s = talk(MENU);
    start(&mut s, smith());
    s.tick();
    pick(&mut s, "New?");
    assert_eq!(line(&s), "Hello.");
}

const LOGGED: &str = r#"dialogue lg
topic greet for smith
  opening
  menu "Greet"
  speaker: One.
  player: Two.
  choice "Pick"
    speaker: Three.
  choice "Other"
    speaker: Not this.
  speaker: Four.
topic more for smith
  repeatable
  menu "More"
  speaker: More.
"#;

fn said(by: Option<u64>, label: &str, text: &str) -> Logged {
    Logged::Line {
        label: label.to_owned(),
        by,
        text: text.to_owned(),
        tag: None,
        globals: Default::default(),
    }
}

// req: ENG-UI-036
#[test]
fn the_log_holds_the_lines_and_picks_of_the_current_conversation_only() {
    let mut s = talk(LOGGED);
    let player = s.f.streaming.player_id();
    start(&mut s, smith());
    s.tick();
    for _ in 0..2 {
        advance(&mut s);
    }
    pick(&mut s, "Pick");
    for _ in 0..2 {
        advance(&mut s);
    }
    assert_eq!(menu_texts(&s), ["More", "Goodbye."]);
    // 4 lines and 1 choice, in order; the line the group skipped isn't there.
    assert_eq!(
        conversation_log(&s.f.world),
        [
            said(Some(smith()), "speaker", "One."),
            said(player, "player", "Two."),
            Logged::Choice("Pick".to_owned(), None),
            said(Some(smith()), "speaker", "Three."),
            said(Some(smith()), "speaker", "Four."),
        ]
    );
    pick(&mut s, "Goodbye.");
    assert!(!active(&s));

    // A second conversation's log starts empty, and a topic picked from the menu is a pick.
    start(&mut s, smith());
    s.tick();
    assert_eq!(menu_texts(&s), ["More", "Goodbye."]);
    assert_eq!(conversation_log(&s.f.world), []);
    pick(&mut s, "More");
    assert_eq!(
        conversation_log(&s.f.world),
        [
            Logged::Choice("More".to_owned(), None),
            said(Some(smith()), "speaker", "More."),
        ]
    );
}

mod interface;
