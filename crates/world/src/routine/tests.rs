use std::sync::Arc;

use mudwright_content::{KindRegistry, LogicRegistry, Type, Validated, validate};
use mudwright_ecs::World;

use super::*;
use crate::define::{ComponentTypes, EntityKinds};
use crate::place::{NoBounds, register_world_kinds};

fn setup() -> (KindRegistry, EntityKinds, LogicRegistry) {
    let mut world = World::new();
    crate::stream::register_components(&mut world);
    world.end_startup();
    let mut kinds = KindRegistry::with_engine_kinds();
    register_world_kinds(&mut kinds, Arc::new(NoBounds));
    let ek = EntityKinds::new(ComponentTypes::of(&world));
    ek.register(&mut kinds);
    let mut logic = LogicRegistry::new();
    logic.query(
        "on_plan",
        vec![Type::Entity, Type::SubEntry(CHARACTER_KIND.to_owned())],
        Type::Bool,
    );
    (kinds, ek, logic)
}

fn run(text: &str) -> Validated {
    let (kinds, _, logic) = setup();
    let files = vec![
        (
            "r.toml".to_owned(),
            "[[region]]\nid = \"vale\"\n\n[[region]]\nid = \"cave\"\n\n[[activity]]\nid = \"stand\"\nloop = \"idle\"\n\n[[activity]]\nid = \"sleep\"\nloop = \"sleep\"\n".to_owned(),
        ),
        ("c.toml".to_owned(), text.to_owned()),
    ];
    validate(&files, &kinds, &logic)
}

fn errors(v: &Validated) -> Vec<String> {
    v.errors.iter().map(|e| e.to_string()).collect()
}

/// A guard with a festival plan and a normal one, placed in the yard with both roles bound.
fn guard(plans: &str, extra: &str) -> String {
    format!(
        "[[character]]\nid = \"guard\"\nname = \"Guard\"\nbody = \"bodies/guard\"\n{extra}\n{plans}\n"
    )
}

const NORMAL: &str = "[[character.plans]]\nid = \"normal\"\nperiods = [\n  { at = \"06:00\", role = \"post\", activity = \"stand\" },\n  { at = \"22:00\", role = \"bed\", activity = \"sleep\" },\n]\n";

fn yard(roles: &str) -> String {
    format!(
        "[[place]]\nid = \"yard\"\nregion = \"vale\"\nentities = [\n  {{ id = \"gate\", position = [0, 0, 0] }},\n  {{ id = \"bunk\", position = [50, 0, 0] }},\n  {{ id = \"g\", position = [1, 0, 0], defines = \"guard\", roles = {roles} }},\n]\n\n[[place]]\nid = \"den\"\nregion = \"cave\"\nentities = [{{ id = \"nook\", position = [0, 0, 0] }}]\n"
    )
}

const BOUND: &str = "{ post = \"gate\", bed = \"yard#bunk\" }";

// req: ENG-SIM-007
#[test]
fn the_current_period_is_the_latest_started_wrapping_around_midnight() {
    let (_, ek, _) = setup();
    let v = run(&format!("{}{}", guard(NORMAL, ""), yard(BOUND)));
    assert!(v.errors.is_empty(), "{:?}", errors(&v));
    let defs = ek.definitions(v.entries.values());
    let routine = defs.routine("guard").unwrap();
    assert_eq!(routine.pace, DEFAULT_PACE);
    let plan = &routine.plans[0];
    let role = |h: u32, m: u32| plan.periods[plan.period_at(h * 60 + m)].role.as_str();
    assert_eq!(role(23, 0), "bed");
    assert_eq!(role(5, 0), "bed");
    assert_eq!(role(6, 0), "post");
    assert_eq!(role(21, 59), "post");
}

#[test]
fn the_current_plan_is_the_first_whose_condition_holds() {
    let (_, ek, _) = setup();
    let plans = format!(
        "[[character.plans]]\nid = \"a\"\nwhen = \"false\"\nperiods = [{{ at = \"06:00\", role = \"post\", activity = \"stand\" }}]\n\n[[character.plans]]\nid = \"b\"\nwhen = \"true\"\nperiods = [{{ at = \"06:00\", role = \"post\", activity = \"stand\" }}]\n\n{NORMAL}"
    );
    let v = run(&format!("{}{}", guard(&plans, "pace = 2"), yard(BOUND)));
    assert!(v.errors.is_empty(), "{:?}", errors(&v));
    let defs = ek.definitions(v.entries.values());
    let routine = defs.routine("guard").unwrap();
    assert_eq!(routine.pace, 2.0);
    let ids: Vec<&str> = routine.plans.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["a", "b", "normal"]);
    let holds = |c: &Compiled| *c == Compiled::Bool(true);
    assert_eq!(routine.plan_now(&holds), 1);
    assert_eq!(
        routine.plan_now(&|_| false),
        2,
        "the last plan always applies"
    );
    assert_eq!(routine.plan_now(&|_| true), 0);
}

// req: ENG-SIM-008
#[test]
fn a_role_the_placement_doesnt_bind_is_invalid() {
    let v = run(&format!(
        "{}{}",
        guard(NORMAL, ""),
        yard("{ post = \"gate\" }")
    ));
    let e = errors(&v);
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(e[0].contains("`yard#g`") && e[0].contains("`bed`"), "{e:?}");
}

// req: ENG-SIM-009
#[test]
fn a_routine_whose_last_plan_has_a_condition_is_invalid() {
    let plans = NORMAL.replace("id = \"normal\"\n", "id = \"normal\"\nwhen = \"true\"\n");
    let v = run(&format!("{}{}", guard(&plans, ""), yard(BOUND)));
    let e = errors(&v);
    assert!(
        e.iter()
            .any(|e| e.contains("entry `guard`") && e.contains("last plan")),
        "{e:?}"
    );
}

// req: ENG-SIM-036
#[test]
fn the_cooker_rejects_invalid_routines() {
    let with = |plans: &str, extra: &str, roles: &str| {
        errors(&run(&format!("{}{}", guard(plans, extra), yard(roles))))
    };
    let cases: Vec<(&str, Vec<String>, &str)> = vec![
        (
            "an `at` outside the day",
            with(&NORMAL.replace("22:00", "24:00"), "", BOUND),
            "`24:00` isn't a time",
        ),
        (
            "an `at` that isn't HH:MM",
            with(&NORMAL.replace("06:00", "6:00"), "", BOUND),
            "`6:00` isn't a time",
        ),
        (
            "two periods with one start time",
            with(&NORMAL.replace("22:00", "06:00"), "", BOUND),
            "start at 06:00",
        ),
        (
            "a plan with no periods",
            with(
                "[[character.plans]]\nid = \"normal\"\nperiods = []\n",
                "",
                "{}",
            ),
            "has no period",
        ),
        (
            "a marker in another region",
            with(NORMAL, "", "{ post = \"gate\", bed = \"den#nook\" }"),
            "another region",
        ),
        (
            "an activity that doesn't exist",
            with(&NORMAL.replace("\"sleep\"", "\"juggle\""), "", BOUND),
            "juggle",
        ),
        (
            "`on_plan` in a plan's condition",
            with(
                &format!(
                    "[[character.plans]]\nid = \"odd\"\nwhen = \"on_plan(yard#g, guard#normal)\"\nperiods = [{{ at = \"06:00\", role = \"post\", activity = \"stand\" }}]\n\n{NORMAL}"
                ),
                "",
                BOUND,
            ),
            "asks `on_plan`",
        ),
        (
            "a role bound to no placed entity",
            with(NORMAL, "", "{ post = \"gate\", bed = \"yard#hammock\" }"),
            "no placed entity",
        ),
        (
            "a pace that isn't positive",
            with(NORMAL, "pace = 0", BOUND),
            "`pace`",
        ),
    ];
    for (what, e, needle) in cases {
        assert!(
            e.iter()
                .any(|e| e.contains(needle) && e.contains("entry `") && e.contains("line")),
            "{what}: {e:?}"
        );
    }
}
