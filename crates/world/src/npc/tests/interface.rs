//! The query functions and effect types of ENG-SIM's content interface, each on a live, a
//! stored, and an absent NPC.

use super::*;

const ROLES_HOME: &str = "{ post = \"work#post\", bed = \"bed\" }";

/// The guard at home, another guard at home to destroy, and one on the far farm.
fn three() -> String {
    region(GUARD, ROLES, "")
        .replace(
            "{ id = \"bed\", position = [0, 0, 0] }",
            &format!(
                "{{ id = \"bed\", position = [0, 0, 0] }}, {{ id = \"d\", position = [0, 0, 2], defines = \"guard\", roles = {ROLES_HOME} }}"
            ),
        )
        .replace(
            "{ id = \"barn\", position = [3000, 0, 0] }",
            "{ id = \"barn\", position = [3000, 0, 0] }, { id = \"f\", position = [3000, 0, 1], defines = \"guard\", roles = { post = \"barn\", bed = \"barn\" } }",
        )
}

fn holds(s: &mut Sim, name: &str, id: u64) -> bool {
    s.query(name, vec![entity(id)]) == RunValue::Bool(true)
}

fn on_normal(s: &mut Sim, id: u64) -> bool {
    s.query(
        "on_plan",
        vec![
            entity(id),
            RunValue::SubEntry(
                "character".to_owned(),
                "guard".to_owned(),
                "normal".to_owned(),
            ),
        ],
    ) == RunValue::Bool(true)
}

// req: ENG-SIM-042
#[test]
fn every_query_function_and_effect_type_on_a_live_a_stored_and_an_absent_npc() {
    let mut s = Sim::new(&three());
    s.set_time(3, 0);
    s.f.update(0.0);
    s.f.settle();
    let (live, stored, absent) = (
        placed_id("home", "g"),
        placed_id("farm", "f"),
        placed_id("home", "d"),
    );
    s.live(live);
    assert!(matches!(s.f.streaming.resolve(stored), Resolved::NotLoaded));
    s.f.streaming.destroy(&mut s.f.world, absent);
    assert!(matches!(s.f.streaming.resolve(absent), Resolved::Gone));
    s.tick();
    // The clock's functions, and the time skip's, which take no entity.
    assert_eq!(s.query("day", Vec::new()), RunValue::Int(1));
    assert_eq!(s.query("hour", Vec::new()), RunValue::Int(3));
    assert_eq!(s.query("minute", Vec::new()), RunValue::Int(0));
    assert_eq!(
        s.query("time_skip_settling", Vec::new()),
        RunValue::Bool(false)
    );
    s.effect("advance_clock", vec![RunValue::Int(0), RunValue::Int(30)]);
    assert_eq!(
        s.query("time_skip_settling", Vec::new()),
        RunValue::Bool(true)
    );
    s.tick();
    assert_eq!(s.query("minute", Vec::new()), RunValue::Int(30));
    // A live and a stored NPC.
    logs::start();
    for id in [live, stored] {
        assert!(!holds(&mut s, "routine_suspended", id));
        s.effect("suspend_routine", vec![entity(id)]);
        assert!(holds(&mut s, "routine_suspended", id), "{id:#x}");
        s.effect("release_routine", vec![entity(id)]);
        assert!(!holds(&mut s, "routine_suspended", id));
        assert!(!holds(&mut s, "is_inert", id));
        s.effect("set_inert", vec![entity(id)]);
        assert!(holds(&mut s, "is_inert", id), "{id:#x}");
        s.effect("clear_inert", vec![entity(id)]);
        assert!(!holds(&mut s, "is_inert", id));
        assert!(on_normal(&mut s, id), "{id:#x}");
        s.effect("refresh_routine", vec![entity(id)]);
    }
    assert!(logs::at(log::Level::Warn).is_empty());
    // The live one rechecks its plan at its next update.
    let rechecks = s.f.world.resource::<SimState>().rechecks;
    s.effect("refresh_routine", vec![entity(live)]);
    assert!(s.f.world.get::<RoutineState>(s.live(live)).unwrap().recheck);
    s.tick();
    assert_eq!(s.f.world.resource::<SimState>().rechecks, rechecks + 1);
    // An absent one: the queries give false, and each effect does nothing with a warning.
    for query in ["routine_suspended", "is_inert"] {
        assert!(!holds(&mut s, query, absent), "{query}");
    }
    assert!(!on_normal(&mut s, absent));
    let effects = [
        "suspend_routine",
        "release_routine",
        "set_inert",
        "clear_inert",
        "refresh_routine",
    ];
    for effect in effects {
        logs::start();
        s.effect(effect, vec![entity(absent)]);
        let warned = logs::at(log::Level::Warn);
        assert_eq!(warned.len(), 1, "{effect}: {warned:?}");
        assert!(warned[0].contains(&format!("{absent:#x}")), "{warned:?}");
    }
    assert!(matches!(s.f.streaming.resolve(absent), Resolved::Gone));
}
