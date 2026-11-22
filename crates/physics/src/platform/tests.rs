use std::sync::Arc;

use mudwright_assets::AssetId;
use mudwright_core::math::{Quat, Vec3};

use crate::character::SKIN;
use crate::{
    BlockedMode, BodyDesc, BodyId, BodyKind, CharacterDesc, CharacterSettings, Crushed, Layer,
    Layers, MAX_PUSH_OUT_SPEED, MovementMode, Owner, PhysicsWorld, Pose, Shape,
};

const TICK: f32 = 1.0 / 60.0;

fn world() -> PhysicsWorld {
    PhysicsWorld::new(Layers::new(), TICK)
}

/// A static box of scenery from `min` to `max`.
fn block(w: &mut PhysicsWorld, min: Vec3, max: Vec3) -> BodyId {
    let owner = Owner::Scenery {
        area: Arc::from("test"),
        item: 0,
        asset: AssetId::of("block.glb"),
    };
    let shape = Shape::Box {
        half_extents: (max - min) * 0.5,
    };
    let pose = Pose::at((min + max) * 0.5);
    w.add_body(BodyDesc::new(
        BodyKind::Static,
        pose,
        shape,
        Layer::WORLD,
        owner,
    ))
    .unwrap()
}

/// A floor whose top is at height 0.
fn floor(w: &mut PhysicsWorld) {
    block(w, Vec3::new(-30.0, -0.2, -30.0), Vec3::new(30.0, 0.0, 30.0));
}

/// A platform: a kinematic box of half extents `half` centered at `at`.
fn platform(w: &mut PhysicsWorld, at: Vec3, half: Vec3, mode: BlockedMode) -> BodyId {
    let shape = Shape::Box { half_extents: half };
    let desc = BodyDesc::new(
        BodyKind::Kinematic,
        Pose::at(at),
        shape,
        Layer::WORLD,
        Owner::Entity(100),
    );
    let id = w.add_body(desc).unwrap();
    w.set_blocked_mode(id, mode);
    id
}

/// A loose object: a 0.5 m cube of `mass` kg resting on the floor at (x, z).
fn crate_at(w: &mut PhysicsWorld, x: f32, z: f32, mass: f32) -> BodyId {
    let h = 0.25;
    let mut points = Vec::new();
    for px in [-h, h] {
        for py in [-h, h] {
            for pz in [-h, h] {
                points.push(Vec3::new(px, py, pz));
            }
        }
    }
    let mut desc = BodyDesc::new(
        BodyKind::Dynamic,
        Pose::at(Vec3::new(x, h, z)),
        Shape::ConvexHull { points },
        Layer::LOOSE_OBJECT,
        Owner::Entity(200),
    );
    desc.mass = mass;
    w.add_body(desc).unwrap()
}

fn character(w: &mut PhysicsWorld, at: Vec3, id: u64) -> BodyId {
    w.add_character(CharacterDesc {
        position: at,
        settings: CharacterSettings::default(),
        owner: Owner::Entity(id),
        persistent_id: id,
    })
}

/// One tick of physics: platforms (P1), characters (P3), and the solver (P4).
fn tick(w: &mut PhysicsWorld) {
    w.move_platforms();
    w.move_characters();
    w.step();
}

fn pose(w: &PhysicsWorld, id: BodyId) -> Pose {
    w.pose(id).unwrap()
}

/// The turn of `q` about the vertical axis, in degrees.
fn yaw_degrees(q: Quat) -> f32 {
    let forward = q * Vec3::X;
    (-forward.z).atan2(forward.x).to_degrees()
}

fn grounded_on(w: &PhysicsWorld, c: BodyId, platform: BodyId) -> bool {
    let state = w.character(c).unwrap();
    state.mode == MovementMode::Grounded && state.ground.as_ref().map(|g| g.body) == Some(platform)
}

// req: ENG-PHYS-015
#[test]
fn a_character_rides_a_platform_that_moves_20_m_and_turns_90_degrees() {
    let mut w = world();
    // A ferry 6 m square, its top at 1.2 m, high above anything else.
    let start = Pose::at(Vec3::new(0.0, 1.0, 0.0));
    let ferry = platform(
        &mut w,
        start.position,
        Vec3::new(3.0, 0.2, 3.0),
        BlockedMode::Stop,
    );
    let c = character(&mut w, Vec3::new(1.5, 1.2 + SKIN, 0.8), 1);
    let begin = pose(&w, c);
    assert!(grounded_on(&w, c, ferry));
    let ticks = 600;
    let at = |k: usize| {
        let t = k as f32 / ticks as f32;
        Pose {
            position: start.position + Vec3::X * (20.0 * t),
            rotation: Quat::from_rotation_y(90f32.to_radians() * t),
        }
    };
    for k in 1..=ticks {
        w.set_platform_target(ferry, at(k));
        tick(&mut w);
        assert!(grounded_on(&w, c, ferry), "tick {k}: {:?}", w.character(c));
    }
    let end = at(ticks);
    let local = start.rotation.inverse() * (begin.position - start.position);
    let expected = end.position + end.rotation * local;
    let reached = pose(&w, c);
    assert!(
        (reached.position - expected).length() < 0.05,
        "{} vs {expected}",
        reached.position
    );
    let turned = yaw_degrees(reached.rotation) - yaw_degrees(begin.rotation);
    assert!((turned - 90.0).abs() <= 1.0, "turned by {turned}°");
}

// req: ENG-PHYS-015
#[test]
fn a_character_stays_grounded_on_a_lift_rising_and_descending_at_4_m_per_s() {
    let mut w = world();
    floor(&mut w);
    let lift = platform(
        &mut w,
        Vec3::new(0.0, 0.1, 0.0),
        Vec3::new(1.5, 0.1, 1.5),
        BlockedMode::Stop,
    );
    let c = character(&mut w, Vec3::new(0.3, 0.2 + SKIN, -0.2), 1);
    assert!(grounded_on(&w, c, lift));
    let step = 4.0 * TICK;
    for k in 0..240 {
        let up = if k < 120 { step } else { -step };
        let target = pose(&w, lift).position + Vec3::Y * up;
        w.set_platform_target(lift, Pose::at(target));
        tick(&mut w);
        assert!(grounded_on(&w, c, lift), "tick {k}: {:?}", w.character(c));
        let top = pose(&w, lift).position.y + 0.1;
        let gap = pose(&w, c).position.y - top;
        assert!(
            (0.0..=2.0 * SKIN).contains(&gap),
            "tick {k}: {gap} above the lift"
        );
    }
}

/// Lowers the lift at 4 m/s for `ticks` ticks, or until its center reaches `bottom`; the
/// blocked state after each tick.
fn lower(w: &mut PhysicsWorld, lift: BodyId, bottom: f32, ticks: usize) -> Vec<bool> {
    let mut blocked = Vec::new();
    for _ in 0..ticks {
        let at = pose(w, lift).position;
        let y = (at.y - 4.0 * TICK).max(bottom);
        w.set_platform_target(lift, Pose::at(Vec3::new(at.x, y, at.z)));
        tick(w);
        blocked.push(w.platform_blocked(lift).unwrap());
    }
    blocked
}

// req: ENG-PHYS-078
#[test]
fn a_lift_in_stop_mode_stops_on_a_crate_and_goes_on_once_it_is_removed() {
    let mut w = world();
    floor(&mut w);
    let crate_ = crate_at(&mut w, 0.0, 0.0, 10.0);
    for _ in 0..30 {
        tick(&mut w);
    }
    let lift = platform(
        &mut w,
        Vec3::new(0.0, 3.0, 0.0),
        Vec3::new(1.0, 0.1, 1.0),
        BlockedMode::Stop,
    );
    let mut stopped = None;
    for k in 0..120 {
        let before = pose(&w, lift).position.y;
        let blocked = lower(&mut w, lift, -1.0, 1)[0];
        let after = pose(&w, lift).position.y;
        if blocked {
            stopped = Some((k, after));
            break;
        }
        assert!((before - after - 4.0 * TICK).abs() < 1.0e-4, "tick {k}");
    }
    let (k, y) = stopped.expect("the lift never stopped");
    let gap = (y - 0.1) - (pose(&w, crate_).position.y + 0.25);
    assert!(
        (0.0..=0.02).contains(&gap),
        "tick {k}: {gap} between lift and crate"
    );
    // It stays where it touches, blocked, without pushing the crate.
    let crate_at_stop = pose(&w, crate_).position;
    assert!(lower(&mut w, lift, -1.0, 60).iter().all(|b| *b));
    assert!((pose(&w, lift).position.y - y).abs() < 1.0e-3);
    assert!((pose(&w, crate_).position - crate_at_stop).length() < 1.0e-3);

    // Removed, the crate no longer blocks it: it goes on in the next tick.
    let held = pose(&w, lift).position.y;
    w.remove_body(crate_);
    assert_eq!(lower(&mut w, lift, -1.0, 1), [false]);
    assert!((held - pose(&w, lift).position.y - 4.0 * TICK).abs() < 1.0e-4);
}

// req: ENG-PHYS-078
#[test]
fn a_lift_in_stop_mode_stops_above_a_standing_character() {
    let mut w = world();
    floor(&mut w);
    let npc = character(&mut w, Vec3::new(0.0, SKIN, 0.0), 2);
    let lift = platform(
        &mut w,
        Vec3::new(0.0, 3.0, 0.0),
        Vec3::new(1.0, 0.1, 1.0),
        BlockedMode::Stop,
    );
    let blocked = lower(&mut w, lift, -1.0, 120);
    assert!(blocked.last().copied().unwrap());
    let gap = (pose(&w, lift).position.y - 0.1) - (pose(&w, npc).position.y + 1.8);
    assert!((0.0..=0.02).contains(&gap), "{gap} between lift and head");
    assert!(w.take_crushed().is_empty());
    assert_eq!(pose(&w, npc).position, Vec3::new(0.0, SKIN, 0.0));
}

// req: ENG-PHYS-079
#[test]
fn a_lift_in_crush_mode_crushes_a_standing_npc_once_and_reaches_the_bottom() {
    let mut w = world();
    floor(&mut w);
    let start = Vec3::new(0.0, SKIN, 0.0);
    let npc = character(&mut w, start, 2);
    let lift = platform(
        &mut w,
        Vec3::new(0.0, 2.3, 0.0),
        Vec3::new(1.0, 0.1, 1.0),
        BlockedMode::Crush,
    );
    let bottom = 0.4;
    let mut crushed = Vec::new();
    let mut last = start;
    for k in 0..300 {
        let before = pose(&w, lift).position.y;
        assert!(!lower(&mut w, lift, bottom, 1)[0]);
        let after = pose(&w, lift).position.y;
        // It never stops before the bottom.
        let expected = (before - 4.0 * TICK).max(bottom);
        assert!((after - expected).abs() < 1.0e-4, "tick {k}: {after}");
        for event in w.take_crushed() {
            // The NPC is on the floor when it is crushed.
            assert_eq!(w.character(npc).unwrap().mode, MovementMode::Grounded);
            crushed.push(event);
        }
        // Push-out never moves it out of the lift.
        let feet = pose(&w, npc).position;
        assert!(
            (feet - last).length() <= MAX_PUSH_OUT_SPEED * TICK,
            "tick {k}"
        );
        assert!((feet - start).length() < 0.01, "tick {k}: {feet}");
        last = feet;
    }
    assert!((pose(&w, lift).position.y - bottom).abs() < 1.0e-4);
    assert_eq!(
        crushed,
        [Crushed {
            platform: lift,
            body: npc
        }]
    );

    // Once the lift rises clear the two collide again, and a second descent crushes again.
    for _ in 0..60 {
        let at = pose(&w, lift).position;
        let y = (at.y + 4.0 * TICK).min(2.3);
        w.set_platform_target(lift, Pose::at(Vec3::new(at.x, y, at.z)));
        tick(&mut w);
    }
    lower(&mut w, lift, bottom, 60);
    assert_eq!(w.take_crushed().len(), 1);
}

// req: ENG-PHYS-079
#[test]
fn a_platform_in_crush_mode_pushes_an_npc_until_a_wall_pins_it() {
    let mut w = world();
    floor(&mut w);
    block(&mut w, Vec3::new(3.0, 0.0, -3.0), Vec3::new(4.0, 3.0, 3.0));
    let npc = character(&mut w, Vec3::new(0.0, SKIN, 0.0), 2);
    // A wall of a platform just behind the NPC, sliding toward the wall at 4 m/s.
    let x0 = -0.3 - SKIN - 0.2;
    let pusher = platform(
        &mut w,
        Vec3::new(x0, 1.2, 0.0),
        Vec3::new(0.2, 1.0, 1.0),
        BlockedMode::Crush,
    );
    let pinned_at = 3.0 - 0.3 - SKIN;
    let mut crushed_at = None;
    for k in 0..60 {
        let x = pose(&w, pusher).position.x + 4.0 * TICK;
        w.set_platform_target(pusher, Pose::at(Vec3::new(x.min(2.5), 1.2, 0.0)));
        tick(&mut w);
        let feet = pose(&w, npc).position;
        let crushed = w.take_crushed();
        if crushed_at.is_none() {
            if crushed.is_empty() {
                // Moved with the pusher, its front SKIN ahead of the NPC's back.
                let back = feet.x - 0.3;
                let face = pose(&w, pusher).position.x + 0.2;
                assert!(
                    (back - face - SKIN).abs() < 2.0e-3,
                    "tick {k}: {back} vs {face}"
                );
                assert_eq!(w.character(npc).unwrap().mode, MovementMode::Grounded);
            } else {
                assert_eq!(
                    crushed,
                    [Crushed {
                        platform: pusher,
                        body: npc
                    }]
                );
                crushed_at = Some(feet);
            }
        } else {
            assert!(crushed.is_empty(), "tick {k}");
        }
    }
    let feet = crushed_at.expect("never crushed");
    assert!((feet.x - pinned_at).abs() < 0.01, "crushed at {feet}");
    // The NPC stays at the wall, never pushed into it.
    assert!(pose(&w, npc).position.x <= pinned_at + 1.0e-3);
}

// req: ENG-PHYS-079
#[test]
fn a_lift_in_crush_mode_crushes_a_crate_on_the_floor_without_launching_it() {
    let mut w = world();
    floor(&mut w);
    let crate_ = crate_at(&mut w, 0.0, 0.0, 10.0);
    for _ in 0..30 {
        tick(&mut w);
    }
    let rest = pose(&w, crate_).position;
    let lift = platform(
        &mut w,
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(1.0, 0.1, 1.0),
        BlockedMode::Crush,
    );
    let mut crushed = Vec::new();
    for _ in 0..60 {
        lower(&mut w, lift, 0.2, 1);
        crushed.extend(w.take_crushed());
        let v = w.linear_velocity(crate_).unwrap();
        assert!(v.length() < 0.5, "{v}");
    }
    assert!((pose(&w, lift).position.y - 0.2).abs() < 1.0e-4);
    assert_eq!(
        crushed,
        [Crushed {
            platform: lift,
            body: crate_
        }]
    );
    assert!((pose(&w, crate_).position - rest).length() < 0.05);
}

#[test]
fn a_lift_carries_a_crate_up() {
    let mut w = world();
    floor(&mut w);
    let lift = platform(
        &mut w,
        Vec3::new(0.0, -0.1, 0.0),
        Vec3::new(1.0, 0.1, 1.0),
        BlockedMode::Stop,
    );
    let crate_ = crate_at(&mut w, 0.0, 0.0, 10.0);
    for _ in 0..30 {
        tick(&mut w);
    }
    for _ in 0..60 {
        let target = pose(&w, lift).position + Vec3::Y * (2.0 * TICK);
        w.set_platform_target(lift, Pose::at(target));
        tick(&mut w);
        assert!(!w.platform_blocked(lift).unwrap());
    }
    // 2 m up, and the crate with it.
    assert!((pose(&w, lift).position.y - 1.9).abs() < 1.0e-3);
    assert!((pose(&w, crate_).position.y - 2.25).abs() < 0.02);
}
