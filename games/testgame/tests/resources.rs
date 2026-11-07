//! Game-defined resources in the engine's world (ENG-CORE, Global state: resources).

use std::cell::RefCell;
use std::rc::Rc;

use mudwright_ecs::{Context, Phase, ScheduleBuilder, World};

/// A resource the test game defines.
#[derive(Debug, PartialEq)]
struct QuestLog {
    entries: Vec<&'static str>,
}

// req: ENG-CORE-001
#[test]
fn the_game_inserts_its_own_resource_and_a_second_value_replaces_the_first() {
    let mut world = World::new();
    // A test-game system reads the game's resource from the world.
    let read: Rc<RefCell<Vec<Option<&'static str>>>> = Rc::default();
    let out = Rc::clone(&read);
    let mut builder = ScheduleBuilder::new();
    builder.add(
        Phase::Tick,
        "testgame_latest_entry",
        move |w: &mut World, _: &mut Context<'_>| {
            let latest = w.resource::<QuestLog>().entries.last().copied();
            out.borrow_mut().push(latest);
        },
    );
    let mut schedule = builder.build(&mut world);
    world.end_startup();

    world.insert_resource(QuestLog {
        entries: vec!["arrived"],
    });
    schedule.run_phase(&mut world, Phase::Tick);
    let replaced = world.insert_resource(QuestLog {
        entries: vec!["met the smith"],
    });
    assert_eq!(
        replaced,
        Some(QuestLog {
            entries: vec!["arrived"]
        })
    );
    schedule.run_phase(&mut world, Phase::Tick);
    assert_eq!(read.borrow()[..], [Some("arrived"), Some("met the smith")]);
    // Exactly one value: removing it leaves none behind.
    assert!(world.remove_resource::<QuestLog>().is_some());
    assert!(world.try_resource::<QuestLog>().is_none());
}
