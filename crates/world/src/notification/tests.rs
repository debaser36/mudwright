//! The notification queue and the `notify` effect, on a world with the effect queue.

use std::rc::Rc;

use mudwright_content::{LogicRegistry, Names, Scope, compile_effect, parse_effect};
use mudwright_ecs::World;

use super::*;
use crate::effects::{EffectQueue, apply_ui, content_effects};

const MESSAGES: [&str; 6] = ["journal", "arrows", "map", "skill", "quest", "gold"];

/// A world with the effect queue and, when `queue`, the notification queue.
fn world(queue: bool) -> World {
    let mut world = World::new();
    world.insert_resource(EffectQueue::default());
    if queue {
        install_notifications(&mut world);
    }
    world
}

/// Runs a compiled effect list, as content does.
fn run(world: &mut World, effects: &[&str]) {
    let mut logic = LogicRegistry::new();
    let mut fns = LogicFns::default();
    register_notification_logic(&mut logic, &mut fns);
    let mut names = Names::default();
    let ids = MESSAGES.iter().map(|&m| m.to_owned()).collect();
    names.entries.insert(TEXT_KIND.to_owned(), ids);
    let list: Vec<_> = effects
        .iter()
        .map(|text| {
            let effect = parse_effect(text).unwrap();
            compile_effect(&effect, &logic, &names, &Scope::default()).unwrap()
        })
        .collect();
    for effect in content_effects("quest:test", &list, &Rc::new(fns)) {
        apply_ui(world, effect);
    }
}

fn keys(world: &World) -> Vec<String> {
    let queue = world.resource::<Notifications>();
    queue.waiting().map(|n| n.key.clone()).collect()
}

// req: ENG-UI-042
#[test]
fn an_effect_list_of_6_notify_effects_posts_6_messages_in_order() {
    let mut world = world(true);
    let effects = MESSAGES.map(|m| format!("notify({m})"));
    run(&mut world, &effects.each_ref().map(String::as_str));
    let expected: Vec<String> = MESSAGES.iter().map(|m| format!("text.{m}")).collect();
    assert_eq!(keys(&world), expected);
    // The overlay takes them oldest first, as many as it has room for.
    let taken = take_notifications(&world, 4);
    let taken: Vec<String> = taken.into_iter().map(|n| n.key).collect();
    assert_eq!(taken, &expected[..4]);
    assert_eq!(keys(&world), &expected[4..]);
}

#[test]
fn notify_names_a_text_entry() {
    let mut logic = LogicRegistry::new();
    register_notification_logic(&mut logic, &mut LogicFns::default());
    let effect = parse_effect("notify(missing)").unwrap();
    let error = compile_effect(&effect, &logic, &Names::default(), &Scope::default());
    assert!(error.is_err());
}

#[test]
fn a_message_beyond_the_limit_is_dropped_with_one_warning() {
    crate::testkit::logs::start();
    let world = world(true);
    for i in 0..NOTIFICATION_LIMIT + 2 {
        notify(
            &world,
            Notice::new(&format!("text.m{i}")).value("i", Passed::Int(1)),
        );
    }
    let queue = world.resource::<Notifications>();
    assert_eq!(queue.waiting().len(), NOTIFICATION_LIMIT);
    assert_eq!(queue.waiting().last().unwrap().key, "text.m63");
    let warnings = crate::testkit::logs::at(log::Level::Warn);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("text.m64"), "{warnings:?}");
}

#[test]
fn a_world_without_the_queue_drops_a_message_with_a_warning() {
    crate::testkit::logs::start();
    let mut world = world(false);
    run(&mut world, &["notify(map)"]);
    assert!(take_notifications(&world, 4).is_empty());
    let warnings = crate::testkit::logs::at(log::Level::Warn);
    assert!(
        warnings.iter().any(|w| w.contains("text.map")),
        "{warnings:?}"
    );
}
