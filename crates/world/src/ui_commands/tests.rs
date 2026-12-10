use std::cell::RefCell;
use std::rc::Rc;

use mudwright_content::RunValue;
use mudwright_ecs::{Schedule, ScheduleBuilder};

use super::*;
use crate::effects::{WorldVars, install_effects};

const LIST: &str = "vars.test.list";

struct Sim {
    world: World,
    schedule: Schedule,
}

impl Sim {
    fn new(add: impl FnOnce(&mut ScheduleBuilder)) -> Self {
        let mut world = World::new();
        let mut builder = ScheduleBuilder::new();
        install_effects(&mut world, &mut builder);
        world.insert_resource(WorldVars::default());
        add(&mut builder);
        world.end_startup();
        let schedule = builder.build(&mut world);
        Self { world, schedule }
    }

    fn tick(&mut self) {
        for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
            self.schedule.run_phase(&mut self.world, phase);
        }
    }
}

/// Appends `n` to the world-state list.
fn append(world: &World, n: i64) {
    let mut vars = world.resource_mut::<WorldVars>();
    let list = vars
        .0
        .entry(LIST.to_owned())
        .or_insert_with(|| RunValue::Collection(Vec::new()));
    if let RunValue::Collection(items) = list {
        items.push(RunValue::Int(n));
    }
}

fn list(world: &World) -> Vec<i64> {
    match world.resource::<WorldVars>().0.get(LIST) {
        Some(RunValue::Collection(items)) => items
            .iter()
            .filter_map(|v| match v {
                RunValue::Int(n) => Some(*n),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn appending(n: i64) -> UiCommand {
    UiCommand::new("append", move |world| {
        append(world, n);
        Ok(())
    })
}

/// An effect applied now that defers one appending `n` to the next pre-tick.
fn deferring(n: i64) -> Effect {
    Effect::new("chain", "defer", move |cx: &mut EffectCx<'_, '_>| {
        cx.queue(Effect::new(
            "chain",
            "append",
            move |cx: &mut EffectCx<'_, '_>| {
                append(cx.world, n);
            },
        ));
    })
}

// req: ENG-LOOP-013
#[test]
fn pre_tick_applies_deferred_effects_then_ui_commands_before_its_first_system() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let seen2 = seen.clone();
    let mut sim = Sim::new(|b| {
        b.add(Phase::PreTick, "reader", move |world, _| {
            seen2.borrow_mut().push(list(world));
        });
    });
    // The UI command is queued first, the effect deferred after it.
    queue_ui_commands(&mut sim.world, [appending(2)]);
    crate::effects::apply_ui(&mut sim.world, deferring(1));
    assert!(list(&sim.world).is_empty());
    sim.tick();
    assert_eq!(*seen.borrow(), [vec![1, 2]]);
    assert_eq!(ui_commands_queued(&sim.world), 0);
}

#[test]
fn commands_apply_in_order_and_a_refusal_goes_to_its_screen_until_taken() {
    let mut sim = Sim::new(|_| {});
    let refusing = UiCommand::new("refuse", |_| Err("too heavy".to_owned())).from_screen("bag");
    let commands = [
        appending(1).from_screen("bag"),
        refusing,
        appending(2).from_screen("other"),
    ];
    queue_ui_commands(&mut sim.world, commands);
    assert_eq!(ui_commands_queued(&sim.world), 3);
    apply_ui_commands(&mut sim.world);
    assert_eq!(list(&sim.world), [1, 2]);
    assert_eq!(take_refusal(&sim.world, "other"), None);
    assert_eq!(
        take_refusal(&sim.world, "bag").as_deref(),
        Some("too heavy")
    );
    assert_eq!(take_refusal(&sim.world, "bag"), None, "taken");
    // An effect chosen in the UI applies with its command; what it queues waits a tick.
    queue_ui_commands(&mut sim.world, [UiCommand::effect(deferring(3))]);
    apply_ui_commands(&mut sim.world);
    assert_eq!(list(&sim.world), [1, 2]);
    sim.tick();
    assert_eq!(list(&sim.world), [1, 2, 3]);
}

// req: ENG-LOOP-036
#[test]
fn clearing_drops_the_deferred_effects_the_commands_and_the_refusals() {
    let mut sim = Sim::new(|_| {});
    queue_ui_commands(
        &mut sim.world,
        [UiCommand::new("refuse", |_| Err("no".to_owned())).from_screen("bag")],
    );
    apply_ui_commands(&mut sim.world);
    queue_ui_commands(&mut sim.world, [appending(2)]);
    crate::effects::apply_ui(&mut sim.world, deferring(1));
    clear_queues(&sim.world);
    assert_eq!(ui_commands_queued(&sim.world), 0);
    assert_eq!(sim.world.resource::<EffectQueue>().deferred_len(), 0);
    assert_eq!(take_refusal(&sim.world, "bag"), None);
    sim.tick();
    assert!(list(&sim.world).is_empty());
}
