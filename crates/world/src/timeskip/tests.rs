use mudwright_content::{Names, RunValue, Scope, compile_effect, parse_effect};
use mudwright_core::math::Vec3;
use mudwright_ecs::{Teleported, Transform};

use super::*;
use crate::effects::LogicFns;
use crate::ids::placed_id;
use crate::npc::engage;
use crate::npc::tests::Sim;
use crate::sim::tests::{GUARD, ROLES, region};
use crate::stream::EntityState;
use crate::testkit::place;

/// What a test system read from each `time_skipped` event: the time skipped, the clock,
/// and the home guard's position.
#[derive(Default)]
struct Seen(Vec<(u64, Clock, Option<Vec3>)>);

fn home_guard() -> u64 {
    placed_id("home", "g")
}

/// A simulation with a system that reads `time_skipped` events in the tick phase, before
/// the routine walk.
fn with_reader(content: &str) -> Sim {
    Sim::with(content, |w, b| {
        w.insert_resource(Seen::default());
        b.add(Phase::Tick, "read_time_skipped", |world, cx| {
            let skipped: Vec<u64> = cx
                .read_events::<TimeSkipped>(world)
                .iter()
                .map(|e| e.ms)
                .collect();
            for ms in skipped {
                let clock = *world.resource::<Clock>();
                let at =
                    world
                        .try_resource::<Streaming>()
                        .and_then(|s| match s.resolve(home_guard()) {
                            Resolved::Live(e) => world.get::<Transform>(e).map(|t| t.translation),
                            _ => None,
                        });
                world.resource_mut::<Seen>().0.push((ms, clock, at));
            }
        })
        .before("routine_walk");
    })
}

fn seen(s: &Sim) -> Vec<(u64, Clock, Option<Vec3>)> {
    s.f.world.resource::<Seen>().0.clone()
}

fn settling(s: &mut Sim) -> bool {
    s.query("time_skip_settling", Vec::new()) == RunValue::Bool(true)
}

fn skip(s: &mut Sim, hours: i64, minutes: i64) {
    s.effect(
        "advance_clock",
        vec![RunValue::Int(hours), RunValue::Int(minutes)],
    );
}

fn hm(clock: &Clock) -> (u64, u64, u64) {
    (clock.day, clock.hour(), clock.minute())
}

// req: ENG-SIM-027
#[test]
fn a_time_skip_moves_the_clock_forward_and_sends_one_event() {
    let mut s = with_reader(&region(GUARD, ROLES, ""));
    // 22:00 of day 3, with the guard at its post at work, in view.
    s.set_time(22, 0);
    s.f.world.resource_mut::<Clock>().day = 3;
    s.f.update(400.0);
    s.f.settle();
    let g = home_guard();
    s.tick();
    let before = s.at(g);
    skip(&mut s, 8, 0);
    assert!(settling(&mut s), "queued");
    s.tick();
    let clock = *s.f.world.resource::<Clock>();
    assert_eq!(hm(&clock), (4, 6, 0));
    let events = seen(&s);
    assert_eq!(events.len(), 1);
    let (ms, at_event, position) = events[0];
    assert_eq!(ms, 8 * MS_PER_HOUR);
    // The event's reader sees the new clock and the guard where it was.
    assert_eq!(hm(&at_event), (4, 6, 0));
    assert_eq!(position, Some(before));
    // 90 clock minutes.
    while settling(&mut s) {
        s.tick();
    }
    skip(&mut s, 0, 90);
    s.tick();
    assert_eq!(hm(&s.f.world.resource::<Clock>()), (4, 7, 30));
    assert_eq!(seen(&s).len(), 2);
    assert_eq!(seen(&s)[1].0, 90 * MS_PER_MINUTE);
    // No time: nothing changes beyond the tick's own advance, and no event.
    let before = *s.f.world.resource::<Clock>();
    skip(&mut s, 0, 0);
    assert!(!settling(&mut s));
    s.tick();
    let after = *s.f.world.resource::<Clock>();
    assert_eq!(
        after.ms - before.ms,
        500,
        "one tick at 30 clock seconds a second"
    );
    assert_eq!(seen(&s).len(), 2);
}

/// The work area with markers 5 m apart and guards whose roles are given, each placed with
/// its ID.
fn work_crew(guards: &[(&str, &str)]) -> String {
    let crew: Vec<String> = guards
        .iter()
        .map(|(id, roles)| {
            format!(
                "{{ id = \"{id}\", position = [400, 0, 1], defines = \"guard\", roles = {roles} }}"
            )
        })
        .collect();
    format!(
        "{GUARD}{}",
        place(
            "work",
            400.0,
            "load_distance = 50\n",
            &format!(
                "{{ id = \"post\", position = [400, 0, 0] }}, {{ id = \"desk\", position = [400, 0, 5] }}, {}",
                crew.join(", ")
            ),
            "tex/other",
        )
    )
}

const TO_DESK: &str = "{ post = \"post\", bed = \"desk\" }";

/// The crew at work at 14:30, at their posts, their spawns' teleported marks cleared.
fn crew_at_work(guards: &[(&str, &str)], reader: bool) -> Sim {
    let content = work_crew(guards);
    let mut s = if reader {
        with_reader(&content)
    } else {
        Sim::new(&content)
    };
    s.set_time(14, 30);
    s.f.update(400.0);
    s.f.settle();
    s.player(Vec3::new(400.0, 0.0, 10.0));
    for (id, _) in guards {
        let e = s.live(placed_id("work", id));
        s.f.world.remove::<Teleported>(e);
    }
    s
}

// req: ENG-SIM-027
#[test]
fn two_skips_queued_in_one_tick_apply_one_after_the_other_settles() {
    // 30 guards: the first skip moves 25 in its first slice and the rest in the next.
    let names: Vec<String> = (0..30).map(|i| format!("w{i}")).collect();
    let guards: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), TO_DESK)).collect();
    let mut s = crew_at_work(&guards, true);
    let start = *s.f.world.resource::<Clock>();
    skip(&mut s, 1, 0);
    skip(&mut s, 1, 0);
    s.tick();
    assert_eq!(seen(&s).len(), 1);
    assert_eq!(hm(&s.f.world.resource::<Clock>()), (start.day, 15, 30));
    let teleported = |s: &Sim| {
        guards
            .iter()
            .filter(|(id, _)| s.f.world.has::<Teleported>(s.live(placed_id("work", id))))
            .count()
    };
    assert_eq!(teleported(&s), SETTLE_PER_TICK);
    s.tick();
    assert_eq!(teleported(&s), 30);
    assert_eq!(seen(&s).len(), 1, "the second waits for the first's slices");
    assert!(settling(&mut s), "the second still waits");
    s.tick();
    assert_eq!(seen(&s).len(), 2);
    assert_eq!(hm(&s.f.world.resource::<Clock>()), (start.day, 16, 30));
}

// req: ENG-SIM-027
#[test]
fn a_negative_literal_is_invalid_content_with_its_position() {
    let mut logic = mudwright_content::LogicRegistry::new();
    let mut fns = LogicFns::default();
    register_time_skip_logic(&mut logic, &mut fns);
    let compile = |text: &str| {
        compile_effect(
            &parse_effect(text).unwrap(),
            &logic,
            &Names::default(),
            &Scope::default(),
        )
    };
    let e = compile("advance_clock(8, -30)").unwrap_err();
    assert!(e.message.contains("negative"), "{}", e.message);
    assert_eq!(e.at, "advance_clock(8, ".len());
    assert!(compile("advance_clock(-1, 0)").is_err());
    assert!(compile("advance_clock(0, 90)").is_ok());
    assert!(compile("advance_clock(1 + 1, 0)").is_ok());
}

// req: ENG-SIM-028
#[test]
fn a_settled_skip_leaves_live_npcs_at_their_derived_positions_unless_held() {
    // The engaged guard's two periods share a marker, so its own routine never moves it.
    let mut s = crew_at_work(
        &[
            ("plain", TO_DESK),
            ("suspended", TO_DESK),
            ("inert", TO_DESK),
            ("engaged", "{ post = \"post\", bed = \"post\" }"),
        ],
        false,
    );
    let id = |name: &str| placed_id("work", name);
    s.effect("suspend_routine", vec![RunValue::Entity(id("suspended"))]);
    s.effect("set_inert", vec![RunValue::Entity(id("inert"))]);
    let engaged = s.live(id("engaged"));
    engage(&mut s.f.world, engaged, "conversation");
    s.tick();
    let held = ["suspended", "inert", "engaged"];
    let before: Vec<Vec3> = held.iter().map(|n| s.at(id(n))).collect();
    skip(&mut s, 8, 0);
    let mut ticks = 0;
    while settling(&mut s) {
        s.tick();
        ticks += 1;
    }
    assert!(ticks <= 2, "{ticks} ticks");
    assert_eq!(s.at(id("plain")), Vec3::new(400.0, 0.0, 5.0), "at its desk");
    assert!(s.f.world.has::<Teleported>(s.live(id("plain"))));
    for (name, at) in held.iter().zip(before) {
        assert_eq!(s.at(id(name)), at, "{name}");
        assert!(
            !s.f.world.has::<Teleported>(s.live(id(name))),
            "{name} teleported"
        );
    }
}

// req: ENG-SIM-028
#[test]
fn a_live_npc_whose_derived_position_lies_in_an_unloaded_area_is_stored_there() {
    // At noon the guard is at its post at work; 14 hours on, it sleeps at home.
    let mut s = Sim::new(&region(GUARD, ROLES, ""));
    s.set_time(12, 0);
    s.f.update(400.0);
    s.f.settle();
    let g = home_guard();
    s.tick();
    skip(&mut s, 14, 0);
    s.tick();
    assert!(!settling(&mut s));
    match s.f.streaming.state_of(g) {
        Some(EntityState::Stored { transform, holder }) => {
            assert_eq!(holder, "home");
            assert_eq!(transform.translation, Vec3::ZERO);
        }
        other => panic!("{other:?}"),
    }
    // Home spawns it in bed.
    s.f.update(0.0);
    s.f.settle();
    assert_eq!(s.at(g), Vec3::ZERO);
}

#[test]
fn a_skip_derives_every_listed_npc_in_its_slices() {
    // 30 guards sleep on the far farm and work at the desk; at 1 clock second per real
    // second, by 11:00 they have reached it, so all arrive within the skip's slices
    // instead of 5 per tick.
    let many: Vec<String> = (0..30)
        .map(|i| {
            format!(
                "{{ id = \"f{i}\", position = [3000, 0, {i}], defines = \"guard\", roles = {{ post = \"work#desk\", bed = \"barn\" }} }}"
            )
        })
        .collect();
    let content = region(GUARD, ROLES, "").replace(
        "{ id = \"barn\", position = [3000, 0, 0] }",
        &format!(
            "{{ id = \"barn\", position = [3000, 0, 0] }}, {}",
            many.join(", ")
        ),
    );
    let mut s = Sim::new(&content);
    s.set_time(3, 0);
    crate::clock::set_clock_rate_hook(&s.f.world, 1);
    s.f.update(400.0);
    s.f.settle();
    let farm: Vec<u64> = (0..30)
        .map(|i| placed_id("farm", &format!("f{i}")))
        .collect();
    let live = |s: &Sim| {
        farm.iter()
            .filter(|id| matches!(s.f.streaming.resolve(**id), Resolved::Live(_)))
            .count()
    };
    assert_eq!(live(&s), 0);
    skip(&mut s, 8, 0);
    let mut ticks = 0;
    while settling(&mut s) {
        s.tick();
        ticks += 1;
    }
    assert!(ticks <= 3, "{ticks} ticks");
    assert_eq!(live(&s), 30);
    assert_eq!(s.at(farm[0]), Vec3::new(400.0, 0.0, 5.0));
}

#[test]
fn a_computed_amount_below_0_skips_nothing_and_a_huge_one_saturates() {
    let mut s = Sim::new(&region(GUARD, ROLES, ""));
    crate::testkit::logs::start();
    skip(&mut s, -5, 0);
    assert!(!settling(&mut s));
    let warned = crate::testkit::logs::at(log::Level::Warn);
    assert!(
        warned.iter().any(|w| w.contains("negative amount -5")),
        "{warned:?}"
    );
    let day = s.f.world.resource::<Clock>().day;
    skip(&mut s, i64::MAX, i64::MAX);
    s.tick();
    assert!(s.f.world.resource::<Clock>().day > day + 1_000_000);
}
