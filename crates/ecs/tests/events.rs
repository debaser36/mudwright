//! Events and world replacement through systems (ENG-CORE, Events; Change detection, World
//! replacement). A frame is simulated by running its tick phases once per tick, then the
//! render-extract phase; a state that runs no ticks runs no tick phases.

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::{Mutex, Once};

use log::{Level, Log, Metadata, Record};
use mudwright_ecs::{
    Changed, Context, EVENT_LIMIT, Entity, Phase, Removals, Schedule, ScheduleBuilder, Seen, World,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Ping {
    tick: u32,
    n: u32,
}

#[derive(Debug, PartialEq)]
struct A(u32);
struct Unregistered;

fn world() -> World {
    let mut w = World::new();
    w.register_transient::<A>("test_a");
    w.register_event::<Ping>("test_ping");
    w.end_startup();
    w
}

/// Test state a system shares with its test.
type Shared<T> = Rc<RefCell<T>>;

fn shared<T: Default>() -> Shared<T> {
    Rc::default()
}

/// Runs one tick: the three per-tick phases.
fn tick(s: &mut Schedule, w: &mut World) {
    for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
        s.run_phase(w, phase);
    }
}

/// A tick system that reads `Ping`s while `active` says so, appending them to the result.
fn reader(
    b: &mut ScheduleBuilder,
    name: &'static str,
    now: &Shared<u32>,
    active: fn(u32) -> bool,
) -> Shared<Vec<(u32, Ping)>> {
    let got: Shared<Vec<(u32, Ping)>> = shared();
    let (now, out) = (now.clone(), got.clone());
    b.add(
        Phase::Tick,
        name,
        move |w: &mut World, ctx: &mut Context<'_>| {
            let t = *now.borrow();
            if active(t) {
                let events = ctx.read_events::<Ping>(w);
                out.borrow_mut().extend(events.iter().map(|&p| (t, p)));
            }
        },
    );
    got
}

// req: ENG-CORE-008
#[test]
fn every_reader_sees_each_event_once_in_order() {
    let mut w = world();
    let now: Shared<u32> = shared();
    let mut b = ScheduleBuilder::new();
    let early = reader(&mut b, "early_reader", &now, |_| true);
    let t = now.clone();
    b.add(
        Phase::Tick,
        "sender",
        move |w: &mut World, _: &mut Context<'_>| {
            let tick = *t.borrow();
            if tick <= 600 {
                for n in 0..3 {
                    w.send_event(Ping { tick, n });
                }
            }
        },
    );
    let late = reader(&mut b, "late_reader", &now, |_| true);
    let skipping = reader(&mut b, "skipping_reader", &now, |t| {
        !(100..=102).contains(&t)
    });
    let mut s = b.build(&mut w);
    for t in 1..=601 {
        *now.borrow_mut() = t;
        tick(&mut s, &mut w);
    }

    let sent: Vec<Ping> = (1..=600)
        .flat_map(|tick| (0..3).map(move |n| Ping { tick, n }))
        .collect();
    let pings =
        |r: &Shared<Vec<(u32, Ping)>>| r.borrow().iter().map(|&(_, p)| p).collect::<Vec<_>>();
    assert_eq!(pings(&early), sent);
    assert_eq!(pings(&late), sent);

    let skipping = skipping.borrow();
    let at_103: Vec<u32> = skipping
        .iter()
        .filter(|(t, _)| *t == 103)
        .map(|(_, p)| p.tick)
        .collect();
    assert_eq!(at_103, [102, 102, 102, 103, 103, 103]);
    assert!(skipping.iter().all(|(_, p)| p.tick != 100 && p.tick != 101));
    let received: Vec<Ping> = skipping.iter().map(|&(_, p)| p).collect();
    let expected: Vec<Ping> = sent
        .iter()
        .copied()
        .filter(|p| p.tick != 100 && p.tick != 101)
        .collect();
    assert_eq!(received, expected, "every other event once, in order");
}

// req: ENG-CORE-009
#[test]
fn an_event_lives_until_the_upkeep_of_the_next_tick() {
    let mut w = world();
    let now: Shared<u32> = shared();
    let mut b = ScheduleBuilder::new();
    let t = now.clone();
    b.add(
        Phase::Tick,
        "sender",
        move |w: &mut World, _: &mut Context<'_>| {
            if *t.borrow() == 10 {
                w.send_event(Ping { tick: 10, n: 0 });
            }
        },
    );
    let first = reader(&mut b, "reader_from_10", &now, |t| t >= 10);
    let second = reader(&mut b, "reader_from_11", &now, |t| t >= 11);
    let mut s = b.build(&mut w);
    for t in 1..=11 {
        *now.borrow_mut() = t;
        tick(&mut s, &mut w);
        if t == 10 {
            assert_eq!(w.queued_events::<Ping>(), 1);
        }
    }
    assert_eq!(first.borrow()[..], [(10, Ping { tick: 10, n: 0 })]);
    assert_eq!(second.borrow()[..], [(11, Ping { tick: 10, n: 0 })]);
    assert_eq!(
        w.queued_events::<Ping>(),
        0,
        "dropped in tick 11's post-tick upkeep"
    );
}

// req: ENG-CORE-052
#[test]
fn an_event_sent_outside_a_tick_is_readable_in_the_next_two_ticks() {
    let mut w = world();
    let now: Shared<u32> = shared();
    let mut b = ScheduleBuilder::new();
    let first = reader(&mut b, "first_tick_reader", &now, |t| t == 4);
    let second = reader(&mut b, "second_tick_reader", &now, |t| t == 5);
    let mut s = b.build(&mut w);
    for t in 1..=3 {
        *now.borrow_mut() = t;
        tick(&mut s, &mut w);
    }
    // Paused: frames without ticks; one sends in step 2.
    s.run_phase(&mut w, Phase::RenderExtract);
    w.send_event(Ping { tick: 0, n: 7 });
    s.run_phase(&mut w, Phase::RenderExtract);
    // Resumed.
    for t in 4..=5 {
        *now.borrow_mut() = t;
        tick(&mut s, &mut w);
    }
    assert_eq!(first.borrow()[..], [(4, Ping { tick: 0, n: 7 })]);
    assert_eq!(second.borrow()[..], [(5, Ping { tick: 0, n: 7 })]);
    assert_eq!(w.queued_events::<Ping>(), 0);
}

fn panic_message(f: impl FnOnce()) -> String {
    let err = catch_unwind(AssertUnwindSafe(f)).expect_err("expected a panic");
    err.downcast_ref::<String>()
        .cloned()
        .or_else(|| err.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
}

// req: ENG-CORE-028
#[test]
fn a_per_frame_system_that_creates_a_reader_panics_naming_it_and_the_event() {
    let mut w = world();
    let mut b = ScheduleBuilder::new();
    b.add(
        Phase::RenderExtract,
        "extract_reader",
        |w: &mut World, ctx: &mut Context<'_>| {
            ctx.read_events::<Ping>(w);
        },
    );
    let mut s = b.build(&mut w);
    let msg = panic_message(|| s.run_phase(&mut w, Phase::RenderExtract));
    assert!(msg.contains("`extract_reader`"), "{msg}");
    assert!(msg.contains(std::any::type_name::<Ping>()), "{msg}");
}

// req: ENG-CORE-058
#[test]
fn sending_an_unregistered_event_panics_naming_the_type() {
    let w = world();
    let msg = panic_message(|| w.send_event(Unregistered));
    assert!(msg.contains(std::any::type_name::<Unregistered>()), "{msg}");
}

// req: ENG-CORE-065
#[test]
fn a_new_reader_starts_at_the_oldest_event_in_the_queue() {
    let mut w = world();
    let now: Shared<u32> = shared();
    let mut b = ScheduleBuilder::new();
    let t = now.clone();
    b.add(
        Phase::Tick,
        "sender",
        move |w: &mut World, _: &mut Context<'_>| {
            let tick = *t.borrow();
            if tick <= 2 {
                w.send_event(Ping { tick, n: 0 });
            }
        },
    );
    let got = reader(&mut b, "late_starter", &now, |t| t >= 2);
    let mut s = b.build(&mut w);
    for t in 1..=2 {
        *now.borrow_mut() = t;
        tick(&mut s, &mut w);
    }
    let ticks: Vec<u32> = got.borrow().iter().map(|(_, p)| p.tick).collect();
    assert_eq!(ticks, [1, 2]);

    // Ticks 3 sends nothing, so tick 2's event is still queued at the replacement.
    *now.borrow_mut() = 3;
    w.send_event(Ping { tick: 99, n: 0 });
    w.replace();
    tick(&mut s, &mut w);
    assert_eq!(
        got.borrow().len(),
        2,
        "no event from before the replacement"
    );
    // An event sent after the replacement reaches the old reader once.
    *now.borrow_mut() = 4;
    w.send_event(Ping { tick: 4, n: 1 });
    tick(&mut s, &mut w);
    tick(&mut s, &mut w);
    let after: Vec<Ping> = got.borrow()[2..].iter().map(|&(_, p)| p).collect();
    assert_eq!(after, [Ping { tick: 4, n: 1 }]);
}

/// A logger that keeps the warnings, for the overflow warning.
struct Warnings(Mutex<Vec<String>>);

static WARNINGS: Warnings = Warnings(Mutex::new(Vec::new()));

impl Log for Warnings {
    fn enabled(&self, m: &Metadata<'_>) -> bool {
        m.level() <= Level::Warn
    }

    fn log(&self, r: &Record<'_>) {
        if r.level() <= Level::Warn {
            self.0.lock().unwrap().push(r.args().to_string());
        }
    }

    fn flush(&self) {}
}

fn warnings() -> Vec<String> {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        log::set_logger(&WARNINGS).unwrap();
        log::set_max_level(log::LevelFilter::Warn);
    });
    WARNINGS.0.lock().unwrap().clone()
}

// req: ENG-CORE-066
#[test]
fn a_full_queue_drops_its_oldest_events_and_warns_once() {
    let before = warnings().len();
    let mut w = world();
    // Paused: step 2 sends 70,000.
    for n in 0..70_000 {
        w.send_event(Ping { tick: 0, n });
    }
    assert_eq!(w.queued_events::<Ping>(), EVENT_LIMIT);
    let new = warnings()[before..].to_vec();
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(new[0].contains("test_ping"), "{new:?}");
    for n in 0..10 {
        w.send_event(Ping { tick: 0, n });
    }
    assert_eq!(
        warnings().len(),
        before + 1,
        "no second warning for the type"
    );

    // The newest stay: a reader created now starts at the oldest kept.
    let mut b = ScheduleBuilder::new();
    let first: Shared<Vec<Ping>> = shared();
    let out = first.clone();
    b.add(
        Phase::Tick,
        "reader",
        move |w: &mut World, ctx: &mut Context<'_>| {
            let events = ctx.read_events::<Ping>(w);
            out.borrow_mut().extend(events.iter().take(1).copied());
        },
    );
    let mut s = b.build(&mut w);
    tick(&mut s, &mut w);
    assert_eq!(first.borrow()[0].n, 70_000 - EVENT_LIMIT as u32 + 10);

    // A tick system that sends 70,000 in one tick.
    let mut w = world();
    let mut b = ScheduleBuilder::new();
    b.add(
        Phase::Tick,
        "flood",
        |w: &mut World, _: &mut Context<'_>| {
            for n in 0..70_000 {
                w.send_event(Ping { tick: 1, n });
            }
        },
    );
    let mut s = b.build(&mut w);
    s.run_phase(&mut w, Phase::PreTick);
    s.run_phase(&mut w, Phase::Tick);
    assert_eq!(w.queued_events::<Ping>(), EVENT_LIMIT);
}

fn spawn_with_a(w: &mut World, n: u32) -> Vec<Entity> {
    (0..n)
        .map(|i| {
            let e = w.spawn();
            w.insert(e, A(i));
            e
        })
        .collect()
}

// req: ENG-CORE-049
#[test]
fn after_a_replacement_every_consumer_sees_the_world_as_on_its_first_run() {
    let mut w = world();
    let old = spawn_with_a(&mut w, 100);
    let changed: Shared<Vec<usize>> = shared();
    let last_runs: Shared<Vec<u64>> = shared();
    let removed: Shared<Vec<Removals>> = shared();
    let mut b = ScheduleBuilder::new();
    let (c, r, l) = (changed.clone(), removed.clone(), last_runs.clone());
    b.add(
        Phase::RenderExtract,
        "extract",
        move |w: &mut World, ctx: &mut Context<'_>| {
            l.borrow_mut().push(ctx.last_run());
            c.borrow_mut().push(w.query::<(&A, Changed<A>)>().count());
            r.borrow_mut().push(ctx.removed::<A>(w));
        },
    )
    .reads_removals::<A>();
    let mut s = b.build(&mut w);
    s.run_phase(&mut w, Phase::RenderExtract);
    // A consumer that isn't a system reads the world and saves what it saw.
    assert_eq!(
        w.query_since::<(&A, Changed<A>)>(Seen::default()).count(),
        100
    );
    let seen = w.seen();

    for &e in &old[..50] {
        w.despawn(e);
    }
    w.send_event(Ping { tick: 0, n: 0 });
    w.replace();
    let new = spawn_with_a(&mut w, 30);
    s.run_phase(&mut w, Phase::RenderExtract);

    assert_eq!(changed.borrow()[..], [100, 30]);
    assert_eq!(last_runs.borrow()[0], 0);
    assert_eq!(
        last_runs.borrow()[1],
        0,
        "the replacement reset its last-run epoch"
    );
    assert_eq!(removed.borrow()[1], Removals::Overflow);
    assert_eq!(w.queued_events_total(), 0);
    assert_eq!(w.entity_count(), 30);
    let got: Vec<Entity> = w
        .query_since::<(Entity, &A, Changed<A>)>(seen)
        .map(|(e, ..)| e)
        .collect();
    assert_eq!(got, new);
}

/// The slot indices a query over `A` visits after a fixed script of spawns and inserts.
fn order_after_script(w: &mut World) -> Vec<u32> {
    let es = spawn_with_a(w, 40);
    for &e in es.iter().step_by(3) {
        w.remove::<A>(e);
    }
    w.query::<(Entity, &A)>().map(|(e, _)| e.index()).collect()
}

// req: ENG-CORE-054
#[test]
fn after_a_replacement_iteration_order_ignores_what_the_world_held() {
    let mut fresh = world();
    fresh.replace();
    let fresh_order = order_after_script(&mut fresh);

    let mut used = world();
    let es = spawn_with_a(&mut used, 200);
    for &e in es.iter().rev().step_by(7) {
        used.despawn(e);
    }
    spawn_with_a(&mut used, 20);
    used.replace();
    assert_eq!(order_after_script(&mut used), fresh_order);
}
