use std::sync::Arc;

use mudwright_assets::AssetId;
use mudwright_core::math::Vec3;

use crate::{
    BodyDesc, BodyId, BodyKind, Layer, Layers, MAX_AWAKE, Owner, PhysicsWorld, Pose, Shape,
};

const TICK: f32 = 1.0 / 60.0;

/// A world whose floor is a 100 m square with its top at height 0.
fn world() -> PhysicsWorld {
    let mut w = PhysicsWorld::new(Layers::new(), TICK);
    let floor = BodyDesc::new(
        BodyKind::Static,
        Pose::at(Vec3::new(0.0, -0.1, 0.0)),
        Shape::Box {
            half_extents: Vec3::new(50.0, 0.1, 50.0),
        },
        Layer::WORLD,
        Owner::Scenery {
            area: Arc::from("test"),
            item: 0,
            asset: AssetId::of("floor.glb"),
        },
    );
    w.add_body(floor).unwrap();
    w
}

/// A 20 cm test item at `at`, as a cooked convex hull.
fn item(w: &mut PhysicsWorld, at: Vec3, entity: u64) -> BodyId {
    let h = 0.1;
    let mut points = Vec::new();
    for x in [-h, h] {
        for y in [-h, h] {
            for z in [-h, h] {
                points.push(Vec3::new(x, y, z));
            }
        }
    }
    let desc = BodyDesc::new(
        BodyKind::Dynamic,
        Pose::at(at),
        Shape::ConvexHull { points },
        Layer::LOOSE_OBJECT,
        Owner::Entity(entity),
    );
    w.add_body(desc).unwrap()
}

fn at(w: &PhysicsWorld, id: BodyId) -> Vec3 {
    w.pose(id).unwrap().position
}

// req: ENG-PHYS-080
#[test]
fn spilling_1000_items_leaves_at_most_200_awake_and_the_far_ones_asleep() {
    let mut w = world();
    w.set_focus(Vec3::ZERO);
    let mut items = Vec::new();
    // Ten piles of ten beside the player, as a chest spills them.
    for pile in 0..10 {
        for level in 0..10 {
            let p = Vec3::new(1.0 + pile as f32 * 0.5, 0.15 + level as f32 * 0.25, 1.0);
            items.push(item(&mut w, p, items.len() as u64));
        }
    }
    // And 900 more scattered up to 47 m away, falling from 1 m.
    for i in 0..900 {
        let p = Vec3::new(
            -29.0 + (i % 30) as f32 * 2.0,
            1.0,
            -29.0 + (i / 30) as f32 * 2.0 + 0.5,
        );
        items.push(item(&mut w, p, items.len() as u64));
    }
    let far: Vec<(BodyId, Vec3)> = items
        .iter()
        .map(|&id| (id, at(&w, id)))
        .filter(|(_, p)| p.length() > 30.0)
        .collect();
    assert!(
        far.len() > 100,
        "{} items start more than 30 m away",
        far.len()
    );
    for tick in 1..=240 {
        w.step();
        let awake = items
            .iter()
            .filter(|&&id| !w.is_sleeping(id).unwrap())
            .count();
        assert_eq!(awake, w.awake_loose_objects(), "tick {tick}");
        assert!(awake <= MAX_AWAKE, "tick {tick}: {awake} awake");
        for (id, start) in &far {
            assert_eq!(w.is_sleeping(*id), Some(true), "tick {tick}");
            assert_eq!(at(&w, *id), *start, "it stays where it is");
        }
    }
    // The piles nearest the player came down and rest on the floor.
    let lowest = items[..100]
        .iter()
        .map(|&id| at(&w, id).y)
        .fold(f32::MAX, f32::min);
    assert!((lowest - 0.1).abs() < 0.02, "{lowest}");
}

#[test]
fn an_item_the_cap_put_to_sleep_wakes_when_something_hits_it() {
    let mut w = world();
    w.set_focus(Vec3::ZERO);
    // 200 items resting near the player, and one farther away, in the air.
    for i in 0..MAX_AWAKE {
        let p = Vec3::new((i % 20) as f32 * 0.5, 0.1, (i / 20) as f32 * 0.5);
        item(&mut w, p, i as u64);
    }
    let hanging = item(&mut w, Vec3::new(20.0, 1.0, 0.0), 500);
    for _ in 0..300 {
        w.step();
    }
    assert_eq!(w.is_sleeping(hanging), Some(true));
    assert_eq!(at(&w, hanging), Vec3::new(20.0, 1.0, 0.0));
    // A thrown item hits it, and it falls to the floor.
    let thrown = item(&mut w, Vec3::new(19.5, 1.0, 0.0), 501);
    w.set_velocity(thrown, Vec3::new(10.0, 0.0, 0.0), Vec3::ZERO);
    for _ in 0..120 {
        w.step();
    }
    let p = at(&w, hanging);
    assert!((p.y - 0.1).abs() < 0.02, "it fell to the floor: {p}");
}

#[test]
fn a_held_item_stays_put_as_a_static_body_and_goes_on_with_its_velocity_once_released() {
    let mut w = world();
    let held = item(&mut w, Vec3::new(0.0, 2.0, 0.0), 1);
    w.step();
    let start = at(&w, held);
    let falling = w.linear_velocity(held).unwrap();
    assert!(falling.y < 0.0);
    w.set_held(held, true);
    assert_eq!(w.is_held(held), Some(true));
    // Another item lands on it and rests there.
    let above = item(&mut w, start + Vec3::new(0.05, 1.0, 0.0), 2);
    for _ in 0..120 {
        w.step();
    }
    assert_eq!(at(&w, held), start, "held in place");
    assert_eq!(w.is_sleeping(held), Some(false));
    assert!((at(&w, above).y - (start.y + 0.2)).abs() < 0.02);
    assert_eq!(
        w.awake_loose_objects(),
        usize::from(!w.is_sleeping(above).unwrap())
    );
    // Released, it goes on falling at the speed it had.
    w.set_held(held, false);
    assert_eq!(w.is_held(held), Some(false));
    assert_eq!(w.linear_velocity(held), Some(falling));
    for _ in 0..120 {
        w.step();
    }
    assert!((at(&w, held).y - 0.1).abs() < 0.02, "{}", at(&w, held));
    // A velocity set while held is the one it goes on with.
    w.set_held(held, true);
    w.set_velocity(held, Vec3::new(1.0, 0.0, 0.0), Vec3::ZERO);
    w.step();
    w.set_held(held, false);
    assert_eq!(w.linear_velocity(held), Some(Vec3::new(1.0, 0.0, 0.0)));
}

#[test]
fn an_item_the_cap_put_to_sleep_on_a_moving_platform_goes_with_it() {
    let mut w = world();
    w.set_focus(Vec3::ZERO);
    for i in 0..MAX_AWAKE {
        let p = Vec3::new((i % 20) as f32 * 0.5, 0.1, (i / 20) as f32 * 0.5);
        item(&mut w, p, i as u64);
    }
    let start = Vec3::new(20.0, 0.1, 0.0);
    let raft = BodyDesc::new(
        BodyKind::Kinematic,
        Pose::at(start),
        Shape::Box {
            half_extents: Vec3::new(1.0, 0.1, 1.0),
        },
        Layer::WORLD,
        Owner::Entity(600),
    );
    let raft = w.add_body(raft).unwrap();
    let rider = item(&mut w, start + Vec3::Y * 0.2, 601);
    for _ in 0..300 {
        w.step();
    }
    assert_eq!(w.is_sleeping(rider), Some(true));
    for k in 1..=60 {
        let to = start + Vec3::X * (0.02 * k as f32);
        w.set_platform_target(raft, Pose::at(to));
        w.move_platforms();
        w.step();
    }
    let p = at(&w, rider);
    assert!(p.x > 20.9 && (p.y - 0.3).abs() < 0.02, "carried: {p}");
}
