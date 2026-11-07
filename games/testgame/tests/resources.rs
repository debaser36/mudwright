//! Game-defined resources in the engine's world (ENG-CORE, Global state: resources).

use mudwright_ecs::World;

/// A resource the test game defines.
#[derive(Debug, PartialEq)]
struct QuestLog {
    entries: Vec<&'static str>,
}

/// A test-game system: reads the game's resource from the world.
fn latest_entry(world: &World) -> Option<&'static str> {
    world.resource::<QuestLog>().entries.last().copied()
}

// req: ENG-CORE-001
#[test]
fn the_game_inserts_its_own_resource_and_a_second_value_replaces_the_first() {
    let mut world = World::new();
    world.end_startup();
    world.insert_resource(QuestLog {
        entries: vec!["arrived"],
    });
    assert_eq!(latest_entry(&world), Some("arrived"));

    let replaced = world.insert_resource(QuestLog {
        entries: vec!["met the smith"],
    });
    assert_eq!(
        replaced,
        Some(QuestLog {
            entries: vec!["arrived"]
        })
    );
    assert_eq!(latest_entry(&world), Some("met the smith"));
    // Exactly one value: removing it leaves none behind.
    assert!(world.remove_resource::<QuestLog>().is_some());
    assert!(world.try_resource::<QuestLog>().is_none());
}
