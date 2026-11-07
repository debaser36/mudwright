//! Change detection and removal detection through systems (ENG-CORE, Change detection and
//! Removal detection). A frame is simulated by running its tick phases once per tick, then
//! the render-extract phase.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use mudwright_ecs::{
    Changed, Context, Entity, Phase, REMOVAL_LIMIT, Removals, Schedule, ScheduleBuilder, World,
};

#[derive(Debug, PartialEq)]
struct A(u32);
struct B;

fn world() -> World {
    let mut w = World::new();
    w.register_transient::<A>("test_a");
    w.register_transient::<B>("test_b");
    w.end_startup();
    w
}

/// Spawns `n` entities with `A`.
fn spawn_with_a(w: &mut World, n: usize) -> Vec<Entity> {
    (0..n)
        .map(|i| {
            let e = w.spawn();
            w.insert(e, A(i as u32));
            e
        })
        .collect()
}

/// Test state a system shares with its test.
type Shared<T> = Rc<RefCell<T>>;

fn shared<T: Default>() -> Shared<T> {
    Rc::default()
}

/// The entities a changed-`A` query of the running system returns.
fn changed_a(w: &World) -> BTreeSet<Entity> {
    w.query::<(Entity, &A, Changed<A>)>()
        .map(|(e, ..)| e)
        .collect()
}

fn set(entities: &[Entity]) -> BTreeSet<Entity> {
    entities.iter().copied().collect()
}

/// Runs one tick: the three per-tick phases.
fn tick(s: &mut Schedule, w: &mut World) {
    for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
        s.run_phase(w, phase);
    }
}

// req: ENG-CORE-006
#[test]
fn a_changed_query_returns_exactly_what_changed_since_the_previous_run() {
    let mut w = world();
    let all = spawn_with_a(&mut w, 1_000);
    let fresh: Vec<Entity> = (0..5).map(|_| w.spawn()).collect();
    let step: Shared<u32> = shared();
    let seen: Shared<Vec<BTreeSet<Entity>>> = shared();

    let mut b = ScheduleBuilder::new();
    let (s1, targets) = (step.clone(), all.clone());
    b.add(
        Phase::Tick,
        "writer",
        move |w: &mut World, _: &mut Context<'_>| {
            if *s1.borrow() == 1 {
                for &e in &targets[..10] {
                    w.get_mut::<A>(e).unwrap().0 += 1;
                }
            }
        },
    );
    let (s2, targets) = (step.clone(), all.clone());
    b.add(
        Phase::Tick,
        "toucher",
        move |w: &mut World, _: &mut Context<'_>| {
            if *s2.borrow() == 1 {
                for &e in &targets[10..20] {
                    // Mutable access, read only.
                    let m = w.get_mut::<A>(e).unwrap();
                    assert!(m.0 < 1_000);
                }
            }
        },
    );
    let (s3, targets) = (step.clone(), fresh.clone());
    b.add(
        Phase::Tick,
        "inserter",
        move |w: &mut World, ctx: &mut Context<'_>| {
            if *s3.borrow() == 1 {
                let mut commands = ctx.commands(w);
                for &e in &targets {
                    commands.insert(e, A(7));
                }
            }
        },
    );
    let (s4, log, targets) = (step.clone(), seen.clone(), all.clone());
    b.add(
        Phase::PostTick,
        "watcher",
        move |w: &mut World, ctx: &mut Context<'_>| {
            log.borrow_mut().push(changed_a(w));
            match *s4.borrow() {
                3 => {
                    for &e in &targets[100..103] {
                        w.get_mut::<A>(e).unwrap().0 = 0;
                    }
                    log.borrow_mut().push(changed_a(w));
                }
                4 => {
                    let mut commands = ctx.commands(w);
                    for &e in &targets[200..202] {
                        commands.insert(e, A(9));
                    }
                }
                _ => {}
            }
        },
    );
    let mut s = b.build(&mut w);

    for i in 0..6 {
        *step.borrow_mut() = i;
        tick(&mut s, &mut w);
    }
    let seen = seen.borrow();
    // Step 0: the watcher's first run sees everything.
    assert_eq!(seen[0].len(), 1_000);
    // Step 1: 10 written, 10 borrowed mutably but not written, 5 inserted by a flush.
    let mut expected = set(&all[..10]);
    expected.extend(&fresh);
    assert_eq!(seen[1], expected);
    // Step 2: nothing in between.
    assert!(seen[2].is_empty());
    // Step 3: its own 3 writes show later in the same run, and not in its next run.
    assert!(seen[3].is_empty());
    assert_eq!(seen[4], set(&all[100..103]));
    assert!(seen[5].is_empty());
    // Step 5: the 2 inserts it recorded in step 4 show in its next run.
    assert_eq!(seen[6], set(&all[200..202]));
}

// req: ENG-CORE-007
#[test]
fn a_render_extract_system_sees_changes_from_every_tick_of_its_frame() {
    let mut w = world();
    let all = spawn_with_a(&mut w, 10);
    let writes: Shared<Vec<Entity>> = shared();
    let seen: Shared<Vec<BTreeSet<Entity>>> = shared();

    let mut b = ScheduleBuilder::new();
    let todo = writes.clone();
    b.add(
        Phase::Tick,
        "mover",
        move |w: &mut World, _: &mut Context<'_>| {
            for e in todo.borrow_mut().drain(..) {
                w.get_mut::<A>(e).unwrap().0 += 1;
            }
        },
    );
    let log = seen.clone();
    b.add(
        Phase::RenderExtract,
        "extract",
        move |w: &mut World, _: &mut Context<'_>| {
            log.borrow_mut().push(changed_a(w));
        },
    );
    let mut s = b.build(&mut w);

    // A first frame without ticks consumes the first run.
    s.run_phase(&mut w, Phase::RenderExtract);
    // A frame of two ticks, each writing one component.
    writes.borrow_mut().push(all[3]);
    tick(&mut s, &mut w);
    writes.borrow_mut().push(all[7]);
    tick(&mut s, &mut w);
    s.run_phase(&mut w, Phase::RenderExtract);
    // A frame with no tick.
    s.run_phase(&mut w, Phase::RenderExtract);

    let seen = seen.borrow();
    assert_eq!(seen[0].len(), 10);
    assert_eq!(seen[1], set(&[all[3], all[7]]));
    assert!(seen[2].is_empty());
}

// req: ENG-CORE-033
#[test]
fn a_first_changed_query_returns_every_component() {
    let mut w = world();
    // 300 spawned during startup, 200 through a command buffer in a later step.
    let mut expected = set(&spawn_with_a(&mut w, 300));
    let spawned: Shared<Vec<Entity>> = shared();
    let seen: Shared<Vec<BTreeSet<Entity>>> = shared();

    let mut b = ScheduleBuilder::new();
    let out = spawned.clone();
    b.add(
        Phase::Tick,
        "loader",
        move |w: &mut World, ctx: &mut Context<'_>| {
            let mut commands = ctx.commands(w);
            for i in 0..200 {
                let e = commands.spawn();
                commands.insert(e, A(i));
                out.borrow_mut().push(e);
            }
        },
    );
    let log = seen.clone();
    b.add(
        Phase::RenderExtract,
        "extract",
        move |w: &mut World, _: &mut Context<'_>| {
            log.borrow_mut().push(changed_a(w));
        },
    );
    let mut s = b.build(&mut w);
    s.run_phase(&mut w, Phase::Tick);
    s.run_phase(&mut w, Phase::RenderExtract);

    expected.extend(spawned.borrow().iter());
    assert_eq!(expected.len(), 500);
    assert_eq!(seen.borrow()[0], expected);
}

/// The entities of a removal query, as a set; panics on an overflow.
fn entities(r: Removals) -> BTreeSet<Entity> {
    match r {
        Removals::Entities(e) => e.into_iter().collect(),
        Removals::Overflow => panic!("unexpected overflow"),
    }
}

/// A system that declares `A` removals and records each query's result.
fn removal_watcher(
    b: &mut ScheduleBuilder,
    phase: Phase,
    name: &'static str,
) -> Shared<Vec<Removals>> {
    let seen: Shared<Vec<Removals>> = shared();
    let log = seen.clone();
    b.add(phase, name, move |w: &mut World, ctx: &mut Context<'_>| {
        log.borrow_mut().push(ctx.removed::<A>(w));
    })
    .reads_removals::<A>();
    seen
}

// req: ENG-CORE-027
#[test]
fn a_removal_query_returns_exactly_the_removed_since_the_last_run() {
    // A per-tick system, with 5 removals and 3 despawns before its run.
    let mut w = world();
    let all = spawn_with_a(&mut w, 100);
    let mut b = ScheduleBuilder::new();
    let ticked = removal_watcher(&mut b, Phase::Tick, "tick_watcher");
    let mut s = b.build(&mut w);
    for &e in &all[..5] {
        w.remove::<A>(e);
    }
    for &e in &all[5..8] {
        w.despawn(e);
    }
    w.remove::<B>(all[50]); // Another type, and one the entity lacks.
    tick(&mut s, &mut w);
    tick(&mut s, &mut w);
    let runs = std::mem::take(&mut *ticked.borrow_mut());
    let mut runs = runs.into_iter();
    assert_eq!(entities(runs.next().unwrap()), set(&all[..8]));
    assert!(entities(runs.next().unwrap()).is_empty());

    // A render-extract system, with the removals spread over a frame's two ticks.
    let mut w = world();
    let all = spawn_with_a(&mut w, 100);
    let step: Shared<usize> = shared();
    let mut b = ScheduleBuilder::new();
    let (at, targets) = (step.clone(), all.clone());
    b.add(
        Phase::Tick,
        "remover",
        move |w: &mut World, _: &mut Context<'_>| match *at.borrow() {
            0 => {
                for &e in &targets[..3] {
                    w.remove::<A>(e);
                }
                w.despawn(targets[5]);
            }
            1 => {
                for &e in &targets[3..5] {
                    w.remove::<A>(e);
                }
                w.despawn(targets[6]);
                w.despawn(targets[7]);
            }
            _ => {}
        },
    );
    let extracted = removal_watcher(&mut b, Phase::RenderExtract, "extract_watcher");
    let mut s = b.build(&mut w);
    for i in 0..2 {
        *step.borrow_mut() = i;
        tick(&mut s, &mut w);
    }
    *step.borrow_mut() = 2;
    s.run_phase(&mut w, Phase::RenderExtract);
    s.run_phase(&mut w, Phase::RenderExtract);
    let runs = std::mem::take(&mut *extracted.borrow_mut());
    let mut runs = runs.into_iter();
    assert_eq!(entities(runs.next().unwrap()), set(&all[..8]));
    assert!(entities(runs.next().unwrap()).is_empty());

    // A second query in the same run returns only the removals made since the first.
    let mut w = world();
    let all = spawn_with_a(&mut w, 10);
    let seen: Shared<Vec<Removals>> = shared();
    let mut b = ScheduleBuilder::new();
    let (log, targets) = (seen.clone(), all.clone());
    b.add(
        Phase::Tick,
        "self_remover",
        move |w: &mut World, ctx: &mut Context<'_>| {
            log.borrow_mut().push(ctx.removed::<A>(w));
            for &e in &targets[..2] {
                w.remove::<A>(e);
            }
            log.borrow_mut().push(ctx.removed::<A>(w));
        },
    )
    .reads_removals::<A>();
    let mut s = b.build(&mut w);
    w.remove::<A>(all[9]);
    s.run_phase(&mut w, Phase::Tick);
    let runs = std::mem::take(&mut *seen.borrow_mut());
    assert_eq!(runs[0], Removals::Entities(vec![all[9]]));
    assert_eq!(runs[1], Removals::Entities(all[..2].to_vec()));
}

// req: ENG-CORE-038
#[test]
fn removals_while_a_system_does_not_run_wait_for_its_next_run() {
    let mut w = world();
    let area = spawn_with_a(&mut w, 2_000);
    let mut b = ScheduleBuilder::new();
    let seen = removal_watcher(&mut b, Phase::Tick, "held_watcher");
    let mut s = b.build(&mut w);
    // Hold: no ticks run while the area unloads.
    for &e in &area {
        w.despawn(e);
    }
    assert_eq!(w.removal_log_len::<A>(), 2_000);
    tick(&mut s, &mut w);
    let first = seen.borrow_mut().remove(0);
    assert_eq!(entities(first), set(&area));
    assert_eq!(w.removal_log_len::<A>(), 0);
}

// req: ENG-CORE-039
#[test]
fn a_removal_query_of_an_undeclared_type_panics_naming_the_system_and_type() {
    let mut w = world();
    let mut b = ScheduleBuilder::new();
    b.add(
        Phase::Tick,
        "undeclared_reader",
        |w: &mut World, ctx: &mut Context<'_>| {
            ctx.removed::<A>(w);
        },
    );
    let mut s = b.build(&mut w);
    let err = catch_unwind(AssertUnwindSafe(|| s.run_phase(&mut w, Phase::Tick)))
        .expect_err("expected a panic");
    let msg = err.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(
        msg.contains("`undeclared_reader`") && msg.contains("`test_a`"),
        "{msg}"
    );
}

const MANY: usize = 70_000;

// req: ENG-CORE-050
#[test]
fn unread_removals_at_the_limit_overflow_per_consumer() {
    assert_eq!(REMOVAL_LIMIT, 65_536);

    // A tick system that doesn't run in Edit.
    let mut w = world();
    let all = spawn_with_a(&mut w, MANY);
    let mut b = ScheduleBuilder::new();
    let held = removal_watcher(&mut b, Phase::Tick, "held_watcher");
    let mut s = b.build(&mut w);
    for &e in &all {
        w.remove::<A>(e);
    }
    tick(&mut s, &mut w);
    assert_eq!(held.borrow()[0], Removals::Overflow);
    assert_eq!(w.removal_log_len::<A>(), 0);

    // One tick removes 70,000 while two declaring systems run every tick.
    let mut w = world();
    let all = spawn_with_a(&mut w, MANY);
    let go: Shared<bool> = shared();
    let mut b = ScheduleBuilder::new();
    let first = removal_watcher(&mut b, Phase::Tick, "first_watcher");
    let (now, targets) = (go.clone(), all.clone());
    b.add(
        Phase::Tick,
        "mass_remover",
        move |w: &mut World, _: &mut Context<'_>| {
            if *now.borrow() {
                for &e in &targets {
                    w.remove::<A>(e);
                }
            }
        },
    );
    let second = removal_watcher(&mut b, Phase::Tick, "second_watcher");
    let mut s = b.build(&mut w);
    tick(&mut s, &mut w);
    *go.borrow_mut() = true;
    tick(&mut s, &mut w);
    *go.borrow_mut() = false;
    tick(&mut s, &mut w);
    // The second watcher runs after the removals in the same tick; the first in the next.
    assert_eq!(second.borrow()[1], Removals::Overflow);
    assert_eq!(first.borrow()[2], Removals::Overflow);
    assert_eq!(w.removal_log_len::<A>(), 0);

    // In Edit, 10,000 removals per frame: only the held tick system overflows.
    let mut w = world();
    let all = spawn_with_a(&mut w, MANY);
    let mut b = ScheduleBuilder::new();
    let held = removal_watcher(&mut b, Phase::Tick, "held_watcher");
    let extract = removal_watcher(&mut b, Phase::RenderExtract, "extract_watcher");
    let mut s = b.build(&mut w);
    for chunk in all.chunks(10_000) {
        for &e in chunk {
            w.remove::<A>(e);
        }
        s.run_phase(&mut w, Phase::RenderExtract);
    }
    let received: BTreeSet<Entity> = extract.borrow_mut().drain(..).flat_map(entities).collect();
    assert_eq!(received, set(&all));
    tick(&mut s, &mut w);
    assert_eq!(held.borrow()[0], Removals::Overflow);
    assert_eq!(w.removal_log_len::<A>(), 0);
}
