use std::sync::Arc;

use mudwright_assets::AssetId;
use mudwright_core::math::Vec3;

use super::SKIN;
use crate::{
    BodyDesc, BodyId, BodyKind, CharacterDesc, CharacterSettings, DEFAULT_PUSH_LIMIT, Layer,
    Layers, MovementIntent, Owner, PhysicsWorld, Pose, Shape,
};

const TICK: f32 = 1.0 / 60.0;

/// Half the size of the test objects: 0.6 m cubes, as tall as a capsule's lower half.
const HALF: f32 = 0.3;

/// A world with a floor whose top is at height 0.
fn world() -> PhysicsWorld {
    let mut w = PhysicsWorld::new(Layers::new(), TICK);
    let owner = Owner::Scenery {
        area: Arc::from("test"),
        item: 0,
        asset: AssetId::of("floor.glb"),
    };
    let shape = Shape::Box {
        half_extents: Vec3::new(50.0, 0.1, 50.0),
    };
    let floor = BodyDesc::new(
        BodyKind::Static,
        Pose::at(Vec3::new(0.0, -0.1, 0.0)),
        shape,
        Layer::WORLD,
        owner,
    );
    w.add_body(floor).unwrap();
    w
}

/// A loose object of `mass` kg: a cube resting on the floor, centered at x.
fn object(w: &mut PhysicsWorld, x: f32, mass: f32) -> BodyId {
    let mut points = Vec::new();
    for px in [-HALF, HALF] {
        for py in [-HALF, HALF] {
            for pz in [-HALF, HALF] {
                points.push(Vec3::new(px, py, pz));
            }
        }
    }
    let mut desc = BodyDesc::new(
        BodyKind::Dynamic,
        Pose::at(Vec3::new(x, HALF, 0.0)),
        Shape::ConvexHull { points },
        Layer::LOOSE_OBJECT,
        Owner::Entity(200),
    );
    desc.mass = mass;
    w.add_body(desc).unwrap()
}

/// The player, standing just behind the object at `x` and walking into it at 5 m/s.
fn player_behind(w: &mut PhysicsWorld, x: f32) -> BodyId {
    let settings = CharacterSettings::default();
    let player = w.add_character(CharacterDesc {
        position: Vec3::new(x - HALF - settings.radius - SKIN, SKIN, 0.0),
        settings,
        owner: Owner::Entity(1),
        persistent_id: 1,
    });
    w.set_intent(
        player,
        MovementIntent {
            velocity: Vec3::X * 5.0,
            ..MovementIntent::default()
        },
    );
    player
}

fn tick(w: &mut PhysicsWorld) {
    w.move_characters();
    w.step();
}

// req: ENG-PHYS-014
#[test]
fn a_walking_player_pushes_objects_below_the_push_limit_at_its_speed_never_faster() {
    for mass in [0.1, 1.0, 79.0] {
        let mut w = world();
        let o = object(&mut w, 2.0, mass);
        let player = player_behind(&mut w, 2.0);
        let mut fastest_early = 0.0f32;
        for k in 0..120 {
            tick(&mut w);
            // Straight ahead, the contact normal is the walking direction.
            let v = w.linear_velocity(o).unwrap();
            assert!(v.x <= 5.0 + 1.0e-3, "{mass} kg, tick {k}: {v}");
            if k < 30 {
                fastest_early = fastest_early.max(v.x);
            }
        }
        assert!(fastest_early >= 4.5, "{mass} kg: only {fastest_early} m/s");
        // The player kept up with it, behind it.
        let feet = w.pose(player).unwrap().position;
        let back = w.pose(o).unwrap().position.x - HALF;
        assert!(
            feet.x + 0.3 <= back + 1.0e-3 && feet.x > 8.0,
            "{mass} kg: {feet}"
        );
    }
}

// req: ENG-PHYS-069
#[test]
fn an_object_at_the_push_limit_blocks_a_walking_player() {
    let mut w = world();
    let o = object(&mut w, 2.0, 81.0);
    for _ in 0..30 {
        tick(&mut w);
    }
    let rest = w.pose(o).unwrap().position;
    let player = player_behind(&mut w, 2.0);
    for k in 0..180 {
        tick(&mut w);
        let moved = (w.pose(o).unwrap().position - rest).length();
        assert!(moved < 0.01, "tick {k}: moved {moved}");
        let feet = w.pose(player).unwrap().position;
        assert!(feet.x + 0.3 <= rest.x - HALF + 1.0e-3, "tick {k}: {feet}");
        assert!(feet.y < 0.05, "tick {k}: climbed to {feet}");
    }

    // A game that raises the push limit lets the player push it.
    assert_eq!(w.push_limit(), DEFAULT_PUSH_LIMIT);
    w.set_push_limit(100.0);
    for _ in 0..30 {
        tick(&mut w);
    }
    assert!(w.pose(o).unwrap().position.x > rest.x + 1.0);
}
