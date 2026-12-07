use std::sync::Arc;

use mudwright_assets::AssetId;
use mudwright_core::math::{Quat, Vec3};

use crate::character::SKIN;
use crate::{
    BodyDesc, BodyId, BodyKind, CharacterDesc, CharacterSettings, FLOAT_HEIGHT, Layer, Layers,
    MovementIntent, MovementMode, Owner, PhysicsWorld, Pose, SWIM_DEPTH, Shape, WaterDesc,
};

const TICK: f32 = 1.0 / 60.0;

fn world() -> PhysicsWorld {
    PhysicsWorld::new(Layers::new(), TICK)
}

fn scenery(item: u32) -> Owner {
    Owner::Scenery {
        area: Arc::from("test"),
        item,
        asset: AssetId::of("block.glb"),
    }
}

/// A static box of scenery from `min` to `max`, turned by `rotation` about its center.
fn block_turned(w: &mut PhysicsWorld, min: Vec3, max: Vec3, rotation: Quat) -> BodyId {
    let pose = Pose {
        position: (min + max) * 0.5,
        rotation,
    };
    let shape = Shape::Box {
        half_extents: (max - min) * 0.5,
    };
    w.add_body(BodyDesc::new(
        BodyKind::Static,
        pose,
        shape,
        Layer::WORLD,
        scenery(0),
    ))
    .unwrap()
}

fn block(w: &mut PhysicsWorld, min: Vec3, max: Vec3) -> BodyId {
    block_turned(w, min, max, Quat::IDENTITY)
}

/// A water body filling the box from `min` to `max` up to `surface`.
fn water(w: &mut PhysicsWorld, min: Vec3, max: Vec3, surface: f32) -> BodyId {
    w.add_water(WaterDesc {
        pose: Pose::at((min + max) * 0.5),
        parts: vec![(
            Pose::IDENTITY,
            Shape::Box {
                half_extents: (max - min) * 0.5,
            },
        )],
        scale: 1.0,
        surface,
        owner: Owner::Entity(99),
    })
    .unwrap()
}

fn character(w: &mut PhysicsWorld, at: Vec3) -> BodyId {
    w.add_character(CharacterDesc {
        position: at,
        settings: CharacterSettings::default(),
        owner: Owner::Entity(1),
        persistent_id: 1,
    })
}

fn intent(velocity: Vec3, vertical: f32, crouch: bool) -> MovementIntent {
    MovementIntent {
        velocity,
        vertical,
        crouch,
        ..MovementIntent::default()
    }
}

fn tick(w: &mut PhysicsWorld) {
    w.move_characters();
    w.step();
}

fn feet(w: &PhysicsWorld, c: BodyId) -> Vec3 {
    w.pose(c).unwrap().position
}

fn mode(w: &PhysicsWorld, c: BodyId) -> MovementMode {
    w.character(c).unwrap().mode
}

fn swim_depth() -> f32 {
    SWIM_DEPTH * CharacterSettings::default().height
}

/// The pool of ENG-PHYS-012: dry shore at height 0 for x < 0, then a 20° ramp down along +x
/// to a flat bottom at -4. The water fills x > 0 up to the returned surface, -0.3.
fn ramp_pool(w: &mut PhysicsWorld) -> (BodyId, f32) {
    block(w, Vec3::new(-30.0, -1.0, -5.0), Vec3::new(0.0, 0.0, 5.0));
    let a = 20f32.to_radians();
    let run = 4.0 / a.tan();
    let length = run / a.cos();
    // A slab 0.2 m thick whose top face runs from (0, 0) down to (run, -4).
    let normal = Vec3::new(a.sin(), a.cos(), 0.0);
    let middle = Vec3::new(run * 0.5, -2.0, 0.0) - normal * 0.1;
    let half = Vec3::new(length * 0.5, 0.1, 5.0);
    block_turned(w, middle - half, middle + half, Quat::from_rotation_z(-a));
    block(
        w,
        Vec3::new(run, -5.0, -5.0),
        Vec3::new(run + 20.0, -4.0, 5.0),
    );
    let surface = -0.3;
    let pool = water(
        w,
        Vec3::new(0.0, -5.0, -5.0),
        Vec3::new(run + 20.0, 1.0, 5.0),
        surface,
    );
    (pool, surface)
}

/// Walks into the ramp pool along +x until 5 m past the ramp. Every tick it reports
/// swimming exactly when the surface is above the swim depth over its feet, until it swims;
/// from then on it swims in every tick. Returns the depth of the first swimming tick.
fn walk_in(w: &mut PhysicsWorld, c: BodyId, surface: f32, crouch: bool) -> f32 {
    w.set_intent(c, intent(Vec3::X * 1.4, 0.0, crouch));
    let mut first = None;
    for t in 0..(40 * 60) {
        tick(w);
        let depth = surface - feet(w, c).y;
        let swims = mode(w, c) == MovementMode::Swimming;
        match first {
            None if swims => {
                assert!(depth > swim_depth(), "tick {t}: swims at {depth} m");
                first = Some(depth);
            }
            None => assert!(
                depth <= swim_depth() && mode(w, c) == MovementMode::Grounded,
                "tick {t}: {:?} at {depth} m",
                mode(w, c)
            ),
            Some(_) => assert!(swims, "tick {t}: {:?} at {depth} m", mode(w, c)),
        }
        if feet(w, c).x > 16.0 {
            break;
        }
    }
    first.unwrap()
}

// req: ENG-PHYS-012
#[test]
fn a_character_swims_past_the_swim_depth_and_walks_only_on_shallower_ground_out() {
    let mut w = world();
    let (_, surface) = ramp_pool(&mut w);
    let c = character(&mut w, Vec3::new(-2.0, SKIN, 0.0));
    let entered = walk_in(&mut w, c, surface, false);
    // One tick of walking down the ramp sinks it by under 1 cm.
    assert!(entered < swim_depth() + 0.01, "{entered}");
    assert!(
        (feet(&w, c).y + CharacterSettings::default().height - (surface + FLOAT_HEIGHT)).abs()
            < 0.02,
        "floats at {}",
        feet(&w, c)
    );

    // Out again: swimming in every tick until its feet touch ground shallower than the swim
    // depth, then walking up the ramp onto the shore.
    w.set_intent(c, intent(-Vec3::X * 1.4, 0.0, false));
    let mut walked = None;
    for t in 0..(40 * 60) {
        tick(&mut w);
        let depth = surface - feet(&w, c).y;
        match (walked, mode(&w, c)) {
            (None, MovementMode::Swimming) => {}
            (None, m) => {
                assert_eq!(m, MovementMode::Grounded, "tick {t}");
                assert!(
                    depth <= swim_depth() && depth > swim_depth() - 0.02,
                    "tick {t}: walks at {depth} m"
                );
                walked = Some(t);
            }
            (Some(_), m) => assert_eq!(m, MovementMode::Grounded, "tick {t} at {depth} m"),
        }
        if feet(&w, c).x < -1.0 {
            break;
        }
    }
    assert!(walked.is_some() && feet(&w, c).x < -1.0, "{}", feet(&w, c));
}

// req: ENG-PHYS-012
#[test]
fn crouching_at_the_threshold_doesnt_change_where_a_character_swims() {
    let mut w = world();
    let (_, surface) = ramp_pool(&mut w);
    let c = character(&mut w, Vec3::new(-2.0, SKIN, 0.0));
    let entered = walk_in(&mut w, c, surface, true);
    assert!(entered < swim_depth() + 0.01, "{entered}");
    // A swimmer stands up.
    assert!(!w.character(c).unwrap().crouched);
}

// req: ENG-PHYS-012
#[test]
fn lowering_the_surface_below_the_swim_depth_returns_a_swimmer_to_walking() {
    let mut w = world();
    let (pool, surface) = ramp_pool(&mut w);
    let c = character(&mut w, Vec3::new(18.0, surface + FLOAT_HEIGHT - 1.8, 0.0));
    assert_eq!(mode(&w, c), MovementMode::Swimming);
    for _ in 0..30 {
        tick(&mut w);
    }
    assert_eq!(mode(&w, c), MovementMode::Swimming);
    // Drained to 1 m over the bottom at -4.
    w.set_water_surface(pool, -3.0);
    assert_eq!(w.water_surface(pool), Some(-3.0));
    for _ in 0..(2 * 60) {
        tick(&mut w);
    }
    assert_eq!(mode(&w, c), MovementMode::Grounded);
    assert!((feet(&w, c).y + 4.0).abs() < 0.02, "{}", feet(&w, c));
    w.set_intent(c, intent(Vec3::Z * 1.4, 0.0, false));
    for t in 0..60 {
        tick(&mut w);
        assert_eq!(mode(&w, c), MovementMode::Grounded, "tick {t}");
    }
}

// req: ENG-PHYS-053
#[test]
fn wading_slows_walking_linearly_to_half_speed_at_the_swim_depth() {
    // At 100 % the surface sits 1 mm below the swim depth, where the character still walks.
    for (share, expected) in [(0.0, 1.4), (0.5, 1.05), (1.0, 0.7)] {
        let mut w = world();
        block(
            &mut w,
            Vec3::new(-30.0, -1.0, -5.0),
            Vec3::new(30.0, 0.0, 5.0),
        );
        let c = character(&mut w, Vec3::new(-10.0, SKIN, 0.0));
        let surface = feet(&w, c).y + (share * swim_depth() - 1.0e-3).max(0.0);
        water(
            &mut w,
            Vec3::new(-30.0, 0.0, -5.0),
            Vec3::new(30.0, 3.0, 5.0),
            surface,
        );
        w.set_intent(c, intent(Vec3::X * 1.4, 0.0, false));
        for _ in 0..30 {
            tick(&mut w);
        }
        let start = feet(&w, c);
        for _ in 0..60 {
            tick(&mut w);
        }
        assert_eq!(mode(&w, c), MovementMode::Grounded);
        let speed = (feet(&w, c) - start).length();
        assert!(
            (speed - expected).abs() <= expected * 0.02,
            "{speed} m/s at {share} of the swim depth, expected {expected}"
        );
    }
}

/// A pool whose bottom is at -5 and whose surface is at 0.
fn deep_pool(w: &mut PhysicsWorld) -> BodyId {
    block(
        w,
        Vec3::new(-20.0, -6.0, -20.0),
        Vec3::new(20.0, -5.0, 20.0),
    );
    water(
        w,
        Vec3::new(-20.0, -5.0, -20.0),
        Vec3::new(20.0, 0.0, 20.0),
        0.0,
    )
}

// req: ENG-PHYS-054
#[test]
fn holding_up_raises_a_swimmer_to_the_float_height_and_no_higher() {
    let mut w = world();
    deep_pool(&mut w);
    let height = CharacterSettings::default().height;
    let c = character(&mut w, Vec3::new(0.0, -3.0 - height, 0.0));
    assert_eq!(mode(&w, c), MovementMode::Swimming);
    w.set_intent(c, intent(Vec3::ZERO, 1.0, false));
    let top = |w: &PhysicsWorld| feet(w, c).y + height;
    let mut reached = None;
    for t in 1..=(5 * 60) {
        tick(&mut w);
        assert_eq!(mode(&w, c), MovementMode::Swimming, "tick {t}");
        if reached.is_none() && top(&w) >= FLOAT_HEIGHT - 0.02 {
            reached = Some(t);
        }
        if reached.is_some() {
            assert!(
                (top(&w) - FLOAT_HEIGHT).abs() <= 0.02,
                "tick {t}: {}",
                top(&w)
            );
        }
    }
    let reached = reached.unwrap() as f32 * TICK;
    assert!(reached <= 2.2, "reached the float height after {reached} s");
}

// req: ENG-PHYS-074
#[test]
fn a_held_intent_gives_the_swimming_speed() {
    let mut w = world();
    deep_pool(&mut w);
    let c = character(&mut w, Vec3::new(-10.0, FLOAT_HEIGHT - 1.8, 0.0));
    let direction = Vec3::new(3.0, 0.0, 4.0) / 5.0;
    let s = CharacterSettings::default();
    w.set_intent(c, intent(direction * s.running_speed, 0.0, false));
    for _ in 0..30 {
        tick(&mut w);
    }
    let start = feet(&w, c);
    for _ in 0..60 {
        tick(&mut w);
    }
    assert_eq!(mode(&w, c), MovementMode::Swimming);
    let speed = (feet(&w, c) - start).length();
    assert!((speed - 1.5).abs() <= 1.5 * 0.01, "{speed} m/s");
}

// req: ENG-PHYS-083
#[test]
fn a_swimmer_on_a_floor_deeper_than_the_swim_depth_swims_until_shallower_ground() {
    let mut w = world();
    // Deep water for x < 0, then a floor 1.36 m deep, then one 1.16 m deep from x = 10.
    block(
        &mut w,
        Vec3::new(-20.0, -6.0, -10.0),
        Vec3::new(0.0, -5.0, 10.0),
    );
    block(
        &mut w,
        Vec3::new(0.0, -6.0, -10.0),
        Vec3::new(10.0, -1.36, 10.0),
    );
    block(
        &mut w,
        Vec3::new(10.0, -6.0, -10.0),
        Vec3::new(30.0, -1.16, 10.0),
    );
    water(
        &mut w,
        Vec3::new(-20.0, -5.0, -10.0),
        Vec3::new(30.0, 0.0, 10.0),
        0.0,
    );
    let c = character(&mut w, Vec3::new(-3.0, FLOAT_HEIGHT - 1.8, -5.0));
    w.set_intent(c, intent(Vec3::X * 1.0, 0.0, false));
    for t in 0..(5 * 60) {
        tick(&mut w);
        assert_eq!(mode(&w, c), MovementMode::Swimming, "tick {t}");
    }
    assert!(
        (feet(&w, c).y - (-1.36 + SKIN)).abs() < 0.02,
        "its feet rest on the floor: {}",
        feet(&w, c)
    );
    // 600 ticks there, swimming to and fro along the floor.
    for t in 0..600 {
        let along = if t < 300 { Vec3::Z } else { -Vec3::Z };
        w.set_intent(c, intent(along * 1.0, 0.0, false));
        tick(&mut w);
        assert_eq!(mode(&w, c), MovementMode::Swimming, "tick {t}");
        assert!(feet(&w, c).y < -1.34, "tick {t}: {}", feet(&w, c));
    }
    // On to the floor 1.16 m deep: it swims until its feet touch ground shallower than the
    // swim depth, climbing the step's edge, then walks, at the latest one tick after its feet
    // reach the floor 1.16 m deep, and never swims again.
    w.set_intent(c, intent(Vec3::X * 1.0, 0.0, false));
    let (mut walking, mut reached) = (None, None);
    for t in 0..(10 * 60) {
        tick(&mut w);
        let depth = -feet(&w, c).y;
        match (walking, mode(&w, c)) {
            (None, MovementMode::Swimming) => {}
            (None, MovementMode::Grounded) => walking = Some(t),
            (Some(_), MovementMode::Grounded) => {}
            (_, m) => panic!("tick {t}: {m:?}, walking since {walking:?}"),
        }
        if walking.is_some() {
            assert!(depth <= swim_depth(), "tick {t}: walks at {depth} m");
        }
        if reached.is_none() && depth <= 1.16 {
            reached = Some(t);
        }
    }
    let (walking, reached) = (walking.unwrap(), reached.unwrap());
    assert!(
        walking <= reached + 1,
        "walks at {walking}, reached at {reached}"
    );
}

/// A crate of 0.5 m sides and `density` in g/cm³, its lowest point 0.5 m above the surface of
/// the deep pool: a box, or a convex hull of one.
fn drop_crate(w: &mut PhysicsWorld, density: f32, hull: bool) -> BodyId {
    let h = 0.25;
    let shape = if hull {
        let mut points = Vec::new();
        for x in [-h, h] {
            for y in [-h, h] {
                for z in [-h, h] {
                    points.push(Vec3::new(x, y, z));
                }
            }
        }
        Shape::ConvexHull { points }
    } else {
        Shape::Box {
            half_extents: Vec3::splat(h),
        }
    };
    let mut desc = BodyDesc::new(
        BodyKind::Dynamic,
        Pose::at(Vec3::new(0.0, 0.5 + h, 0.0)),
        shape,
        Layer::LOOSE_OBJECT,
        Owner::Entity(7),
    );
    desc.mass = density * 1000.0 * (2.0 * h).powi(3);
    w.add_body(desc).unwrap()
}

// req: ENG-PHYS-055
#[test]
fn a_crate_lighter_than_water_floats_and_a_heavier_one_sinks() {
    for (density, hull, rest) in [(0.5, false, 0.0), (2.0, true, -5.0 + 0.25)] {
        let mut w = world();
        deep_pool(&mut w);
        let body = drop_crate(&mut w, density, hull);
        for _ in 0..(5 * 60) {
            w.step();
        }
        let y = w.pose(body).unwrap().position.y;
        let speed = w.linear_velocity(body).unwrap().length();
        // Half of a crate of 0.5 g/cm³ is under water.
        assert!(
            (y - rest).abs() < 0.02 && speed < 0.02,
            "{density} g/cm³: at {y} m, {speed} m/s"
        );
    }
}

#[test]
fn a_floating_crate_follows_a_falling_surface() {
    let mut w = world();
    let pool = deep_pool(&mut w);
    let body = drop_crate(&mut w, 0.5, false);
    for _ in 0..(10 * 60) {
        w.step();
    }
    w.set_water_surface(pool, -2.0);
    for _ in 0..(5 * 60) {
        w.step();
    }
    let y = w.pose(body).unwrap().position.y;
    assert!((y + 2.0).abs() < 0.02, "at {y}");
}

// req: ENG-PHYS-084
#[test]
fn a_kinematic_body_in_water_doesnt_float() {
    let mut w = world();
    deep_pool(&mut w);
    let door = w
        .add_body(BodyDesc::new(
            BodyKind::Kinematic,
            Pose::at(Vec3::new(0.0, -1.0, 0.0)),
            Shape::Box {
                half_extents: Vec3::new(1.0, 1.0, 0.05),
            },
            Layer::WORLD,
            Owner::Entity(20),
        ))
        .unwrap();
    for _ in 0..60 {
        w.step();
    }
    assert_eq!(w.pose(door).unwrap().position, Vec3::new(0.0, -1.0, 0.0));
}

// req: ENG-AUD-049
#[test]
fn a_point_lies_in_water_below_the_surface_of_a_body_that_holds_it_and_not_above_it() {
    let mut w = world();
    // A box 2 m high whose water fills it only up to 0.3 m.
    water(
        &mut w,
        Vec3::new(0.0, -1.0, 0.0),
        Vec3::new(4.0, 1.0, 4.0),
        0.3,
    );
    assert_eq!(w.water_over(Vec3::new(2.0, 0.0, 2.0)), Some(0.3));
    assert_eq!(w.water_over(Vec3::new(2.0, 0.5, 2.0)), None);
    assert_eq!(w.water_over(Vec3::new(6.0, 0.0, 2.0)), None);
}
