use mudwright_content::{LogicRegistry, RunValue};
use mudwright_ecs::{Phase, Schedule, ScheduleBuilder, World};

use super::*;
use crate::state::{capture, decode_body, encode_body, install, schema_of};
use crate::testkit::*;

fn sim(settings: ClockSettings) -> (World, Schedule) {
    let mut world = World::new();
    let mut b = ScheduleBuilder::new();
    register_clock(&mut world, &mut b, settings);
    world.end_startup();
    let schedule = b.build(&mut world);
    (world, schedule)
}

fn tick(world: &mut World, schedule: &mut Schedule) {
    for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
        schedule.run_phase(world, phase);
    }
}

fn query(world: &World, name: &str) -> i64 {
    let mut logic = LogicRegistry::new();
    let mut fns = LogicFns::default();
    register_clock_logic(&mut logic, &mut fns);
    let index = (0..)
        .find(|i| logic.query_sig(*i).is_none_or(|q| q.name == name))
        .unwrap();
    match (fns.queries[index])(world, &[]) {
        RunValue::Int(n) => n,
        other => panic!("{other:?}"),
    }
}

// req: ENG-SIM-001
#[test]
fn the_clock_advances_by_the_clock_rate_once_per_tick() {
    let (mut world, mut schedule) = sim(ClockSettings::default());
    let start = *world.resource::<Clock>();
    assert_eq!((start.day, start.hour(), start.minute()), (1, 8, 0));
    for _ in 0..3600 {
        tick(&mut world, &mut schedule);
    }
    let now = *world.resource::<Clock>();
    assert_eq!(
        now.ms - start.ms,
        30 * MS_PER_MINUTE,
        "exactly 30 clock minutes"
    );
    assert_eq!(now.carry, 0);
    assert_eq!((query(&world, "hour"), query(&world, "minute")), (8, 30));
}

// req: ENG-SIM-003
#[test]
fn a_game_sets_the_day_length_and_a_zero_rate_panics() {
    let settings = ClockSettings {
        hours: 30,
        rate: 3600,
        ..ClockSettings::default()
    };
    let (mut world, mut schedule) = sim(settings);
    let mut hours = std::collections::BTreeSet::new();
    // One clock hour per second: two days of 30 hours.
    for _ in 0..(60 * 60) {
        tick(&mut world, &mut schedule);
        hours.insert(query(&world, "hour"));
    }
    assert_eq!(hours.iter().max(), Some(&29));
    assert_eq!(query(&world, "day"), 3);
    let message = std::panic::catch_unwind(|| {
        sim(ClockSettings {
            rate: 0,
            ..ClockSettings::default()
        })
    })
    .err()
    .and_then(|e| {
        e.downcast_ref::<String>()
            .cloned()
            .or_else(|| e.downcast_ref::<&str>().map(|s| (*s).to_owned()))
    })
    .unwrap();
    assert!(message.contains("clock rate is 0"), "{message}");
}

// req: ENG-SIM-004
#[test]
fn only_the_test_hook_changes_the_clock_rate() {
    let (mut world, mut schedule) = sim(ClockSettings::default());
    set_clock_rate_hook(&world, 2880);
    let start = *world.resource::<Clock>();
    // 30 s of real time at the fixed 60 ticks per second.
    for _ in 0..(30 * 60) {
        tick(&mut world, &mut schedule);
    }
    let now = *world.resource::<Clock>();
    assert_eq!(
        (now.day, now.ms),
        (start.day + 1, start.ms),
        "one day of default length"
    );
    // No effect type or query function changes the rate: the clock registers no effect,
    // and its queries take no argument.
    let mut logic = LogicRegistry::new();
    let mut fns = LogicFns::default();
    register_clock_logic(&mut logic, &mut fns);
    assert!(logic.effect_sig(0).is_none());
    assert!((0..3).all(|i| logic.query_sig(i).unwrap().params.is_empty()));
    assert_eq!(world.resource::<ClockSettings>().rate, 2880);
}

// req: ENG-SIM-005
#[test]
fn the_clock_is_saved_and_loaded_exactly() {
    // A rate that leaves a remainder each tick, so the carry is saved too.
    let settings = ClockSettings {
        rate: 31,
        ..ClockSettings::default()
    };
    let fixture = |schedule: &mut Option<Schedule>| {
        let mut b = ScheduleBuilder::new();
        let mut f = Fixture::new_with(
            &place(
                "yard",
                0.0,
                "",
                "{ id = \"rock\", position = [0, 0, 0] }",
                "tex/other",
            ),
            |w| register_clock(w, &mut b, settings),
        );
        *schedule = Some(b.build(&mut f.world));
        f
    };
    let mut schedule = None;
    let mut f = fixture(&mut schedule);
    let mut schedule = schedule.unwrap();
    for ticks in [1, 59, 100_000] {
        for _ in 0..ticks {
            tick(&mut f.world, &mut schedule);
        }
        let saved = *f.world.resource::<Clock>();
        let schema = schema_of(&f.world);
        let state = capture(&f.world, &f.streaming, "vale", 0);
        let decoded = decode_body(&encode_body(&state, &schema).unwrap(), &schema).unwrap();
        let mut other = None;
        let mut g = fixture(&mut other);
        let table = g.tables["vale"].clone();
        assert!(install(&decoded, &mut g.world, &mut g.streaming, &table).is_empty());
        let loaded = *g.world.resource::<Clock>();
        assert_eq!(loaded, saved, "equal internal values after {ticks} ticks");
        assert_eq!(
            (
                query(&g.world, "day"),
                query(&g.world, "hour"),
                query(&g.world, "minute")
            ),
            (
                query(&f.world, "day"),
                query(&f.world, "hour"),
                query(&f.world, "minute")
            )
        );
    }
    assert_ne!(f.world.resource::<Clock>().carry, 0);
}
