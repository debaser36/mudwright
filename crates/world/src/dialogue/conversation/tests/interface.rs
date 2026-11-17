//! The query functions and effect types of ENG-DLG's Queries and effects, each on a live, a
//! stored, and an absent NPC.

use super::*;

const QUEST: &str = r#"[[quest]]
id = "q"
title = "Q"

[[quest.steps]]
id = "a"
next = [{ when = "false", to = "b" }]

[[quest.steps]]
id = "b"
end = true

"#;

const DIALOGUE: &str = r#"dialogue i
topic news for guard
  menu "News"
  speaker: News.
topic small for guard
  per_entity
  menu "Small talk"
  speaker: Nice weather.
node call
  speaker: Halt!
"#;

fn entity(id: u64) -> RunValue {
    RunValue::Entity(id)
}

fn topic(t: &str) -> RunValue {
    RunValue::SubEntry("dialogue".into(), "i".into(), t.into())
}

fn step(s: &str) -> RunValue {
    RunValue::SubEntry("quest".into(), "q".into(), s.into())
}

fn holds(s: &mut Sim, name: &str, args: Vec<RunValue>) -> bool {
    s.query(name, args) == RunValue::Bool(true)
}

fn say(s: &mut Sim, id: u64) {
    s.effect("say", vec![entity(id), topic("call")]);
}

/// The warnings an effect logs.
fn warnings_of(s: &mut Sim, name: &str, args: Vec<RunValue>) -> Vec<String> {
    logs::start();
    s.effect(name, args);
    logs::at(log::Level::Warn)
}

// req: ENG-DLG-050
#[test]
fn every_query_function_and_effect_type_on_a_live_a_stored_and_an_absent_npc() {
    let mut s = Sim::new(&format!(
        "{CHARACTERS}{QUEST}{}\n#!dlg\n{DIALOGUE}",
        people()
    ));
    s.f.update(0.0);
    s.f.settle();
    s.player(Vec3::ZERO);
    let (live, absent) = (placed_id("home", "g1"), placed_id("home", "g2"));
    s.f.streaming.destroy(&mut s.f.world, absent);
    assert!(matches!(
        s.f.streaming.resolve(absent),
        crate::stream::Resolved::Gone
    ));
    // The quest's functions, which take no entity.
    let q = || RunValue::Entry("quest".into(), "q".into());
    assert!(!holds(&mut s, "quest_started", vec![q()]));
    assert!(!holds(&mut s, "quest_at", vec![step("a")]));
    s.effect("set_step", vec![step("a")]);
    assert!(holds(&mut s, "quest_at", vec![step("a")]));
    assert!(holds(&mut s, "quest_started", vec![q()]));
    assert!(!holds(&mut s, "quest_finished", vec![q()]));
    s.effect("set_step", vec![step("b")]);
    assert!(holds(&mut s, "quest_at", vec![step("b")]));
    assert!(holds(&mut s, "quest_finished", vec![q()]));
    assert!(!holds(&mut s, "quest_started", vec![q()]));
    // A live NPC: a conversation tells a shared and a per-entity topic.
    assert!(!holds(&mut s, "told", vec![topic("news")]));
    assert!(!holds(&mut s, "in_conversation", vec![entity(live)]));
    s.effect("start_conversation", vec![entity(live)]);
    s.tick();
    assert!(holds(&mut s, "in_conversation", vec![entity(live)]));
    for t in ["News", "Small talk"] {
        pick(&mut s, t);
        advance(&mut s);
    }
    assert!(holds(&mut s, "told", vec![topic("news")]));
    assert!(holds(&mut s, "told_by", vec![topic("small"), entity(live)]));
    s.effect("end_conversation", Vec::new());
    s.tick();
    assert!(!active(&s));
    assert!(!holds(&mut s, "in_conversation", vec![entity(live)]));
    say(&mut s, live);
    s.tick();
    assert!(s.f.world.has::<crate::dialogue::Barking>(s.live(live)));
    // An absent one: the queries give false, and each effect does nothing with a warning.
    assert!(!holds(
        &mut s,
        "told_by",
        vec![topic("small"), entity(absent)]
    ));
    assert!(!holds(&mut s, "in_conversation", vec![entity(absent)]));
    let warned = warnings_of(&mut s, "start_conversation", vec![entity(absent)]);
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(warned[0].contains(&format!("{absent:#x}")), "{warned:?}");
    assert!(!active(&s));
    logs::start();
    say(&mut s, absent);
    let warned = logs::at(log::Level::Warn);
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(warned[0].contains(&format!("{absent:#x}")), "{warned:?}");
    // The live one, stored once its area unloads: it reads as it did, and the effects that
    // need a live NPC do nothing, with no warning.
    s.f.update(5000.0);
    s.f.settle();
    assert!(matches!(
        s.f.streaming.resolve(live),
        crate::stream::Resolved::NotLoaded
    ));
    assert!(holds(&mut s, "told_by", vec![topic("small"), entity(live)]));
    assert!(!holds(&mut s, "in_conversation", vec![entity(live)]));
    assert!(warnings_of(&mut s, "start_conversation", vec![entity(live)]).is_empty());
    assert!(!active(&s));
    logs::start();
    say(&mut s, live);
    assert!(logs::at(log::Level::Warn).is_empty());
}
