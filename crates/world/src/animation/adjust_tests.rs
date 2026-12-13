//! The procedural adjustments in a world with physics: look-at's speed, easing, and limits,
//! foot placement on a slope and on stairs, and the conversation look-at system.

use std::sync::Arc;

use mudwright_assets::AssetId;
use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{Entity, Schedule, Transform, World};
use mudwright_physics::{BodyDesc, BodyKind, Layer as BodyLayer, Owner, PhysicsWorld, Pose, Shape};
use mudwright_render::bone_globals;

use super::procedural::{conversation_targets, set_conversation_targets};
use super::system_tests::{SKIN, at, block, character, clip, floor, sim, tick};
use super::tests::humanoid;
use super::*;
use crate::dialogue::{Conversation, ConversationUi, Shown};
use crate::physics::Player;
use crate::stream::register_components;

/// How far below its foot bone the test humanoid's sole is: the foot's height in its bind
/// pose, 0.01 of its 1.6 m.
const SOLE: f32 = 0.016;

/// The humanoid standing idle, with look-at turning the spine and head and foot placement on
/// both feet.
fn adjusted_set() -> ClipSet {
    let idle = clip("idle", 1.0, &["pelvis"], |_, _| (Quat::IDENTITY, None));
    ClipSet::new("humanoid", "humanoid.glb")
        .with("idle", CueClip::looping(idle))
        .with_look_at(&[("spine", 0.3), ("head", 0.7)])
        .with_feet("pelvis", &["foot_l", "foot_r"])
}

/// A bone's position and rotation in region space, in the entity's last tick pose.
fn bone(world: &World, e: Entity, name: &str) -> (Vec3, Quat) {
    let skeleton = &world.get::<AnimatedSkeleton>(e).unwrap().0;
    let pose = world.get::<TickPose>(e).unwrap().0.current.clone();
    let globals = bone_globals(&skeleton.bones, &pose);
    let i = skeleton.bones.iter().position(|b| b.name == name).unwrap();
    let (_, r, p) = globals[i].to_scale_rotation_translation();
    let t = *world.get::<Transform>(e).unwrap();
    (t.translation + t.rotation * p, t.rotation * r)
}

/// The head's yaw from the character's facing, in degrees, positive to its left: the look-at
/// chain's total yaw, since the idle pose looks ahead.
fn head_yaw(world: &World, e: Entity) -> f32 {
    let (_, r) = bone(world, e, "head");
    let facing = world.get::<Transform>(e).unwrap().rotation;
    let d = facing.inverse() * r * Vec3::NEG_Z;
    f32::atan2(-d.x, -d.z).to_degrees()
}

/// The angle between where the head points and the direction from it to `target`, in degrees.
fn head_off(world: &World, e: Entity, target: Vec3) -> f32 {
    let (p, r) = bone(world, e, "head");
    (r * Vec3::NEG_Z).angle_between(target - p).to_degrees()
}

/// The player standing idle on a floor for 0.5 s, and where its head is then.
fn looking() -> (World, Schedule, Entity, Vec3) {
    let (mut world, mut schedule) = sim(floor, adjusted_set(), |_, _| {});
    let skeleton = humanoid("humanoid.glb", 1.6);
    let p = character(&mut world, "humanoid", skeleton, Vec3::new(0.0, SKIN, 0.0));
    for _ in 0..30 {
        tick(&mut world, &mut schedule);
    }
    let head = bone(&world, p, "head").0;
    (world, schedule, p, head)
}

/// A point 2 m from `head` at its height, `yaw` degrees to the left of −Z.
fn beside(head: Vec3, yaw: f32) -> Vec3 {
    head + Quat::from_rotation_y(yaw.to_radians()) * Vec3::new(0.0, 0.0, -2.0)
}

fn look(world: &mut World, e: Entity, target: Vec3) {
    world.insert(e, LookAt::at(LookTarget::Point(target)));
}

// req: ENG-ANIM-006
#[test]
fn look_at_turns_the_chain_at_most_6_degrees_a_tick_at_60_ticks_per_second() {
    let (mut world, mut schedule, p, head) = looking();
    look(&mut world, p, beside(head, 60.0));
    let mut last = head_yaw(&world, p);
    let mut most = 0.0f32;
    for t in 0..120 {
        if t == 60 {
            look(&mut world, p, beside(head, -60.0));
        }
        tick(&mut world, &mut schedule);
        let yaw = head_yaw(&world, p);
        let change = (yaw - last).abs();
        assert!(
            change <= 6.0 + 1.0e-3,
            "tick {t}: the yaw changed by {change}°"
        );
        most = most.max(change);
        last = yaw;
    }
    // It turns at its cap in the middle of a turn of 120°.
    assert!(most > 5.9, "its fastest change was {most}° a tick");
}

// req: ENG-ANIM-043
#[test]
fn look_at_faces_a_new_target_within_half_a_second_and_rests_beyond_its_limits() {
    let (mut world, mut schedule, p, head) = looking();
    let run = |world: &mut World, schedule: &mut Schedule, ticks: usize| {
        for _ in 0..ticks {
            tick(world, schedule);
        }
    };
    let (left, right) = (beside(head, 60.0), beside(head, -60.0));
    look(&mut world, p, left);
    run(&mut world, &mut schedule, 60);
    let off = head_off(&world, p, left);
    assert!(off <= 2.0, "{off}° from the target on the left");
    look(&mut world, p, right);
    run(&mut world, &mut schedule, 30);
    let off = head_off(&world, p, right);
    assert!(off <= 2.0, "{off}° from the target 0.5 s after it moved");

    // Behind the character, beyond the limits: the head is back at rest within 0.5 s.
    look(&mut world, p, beside(head, 180.0));
    run(&mut world, &mut schedule, 30);
    let yaw = head_yaw(&world, p);
    assert!(yaw.abs() <= 0.5, "the head is {yaw}° from rest");

    // 100° to the side, from rest and from looking 60° to that side.
    for from in [None, Some(60.0)] {
        if let Some(yaw) = from {
            look(&mut world, p, beside(head, yaw));
            run(&mut world, &mut schedule, 60);
        }
        look(&mut world, p, beside(head, 100.0));
        for t in 0..60 {
            tick(&mut world, &mut schedule);
            let yaw = head_yaw(&world, p);
            assert!(
                yaw.abs() <= 70.0,
                "from {from:?}, tick {t}: the yaw is {yaw}°"
            );
        }
        let yaw = head_yaw(&world, p);
        assert!(
            yaw.abs() <= 0.5,
            "from {from:?}: the head is {yaw}° from rest"
        );
    }
}

/// A static slope rising at `angle` along +X, whose ground height at `x` is `x · tan(angle)`.
fn slope(w: &mut PhysicsWorld, angle: f32) {
    let owner = Owner::Scenery {
        area: Arc::from("test"),
        item: 1,
        asset: AssetId::of("slope.glb"),
    };
    let shape = Shape::Box {
        half_extents: Vec3::new(10.0, 0.5, 10.0),
    };
    let pose = Pose {
        position: Vec3::new(0.0, -0.5 / angle.cos(), 0.0),
        rotation: Quat::from_rotation_z(angle),
    };
    let desc = BodyDesc::new(BodyKind::Static, pose, shape, BodyLayer::WORLD, owner);
    w.add_body(desc).unwrap();
}

/// Points of a foot's sole in region space: its middle, the depth of the sole below the foot
/// bone, and its heel, toe, and sides.
fn sole(world: &World, e: Entity, foot: &str) -> Vec<Vec3> {
    let (p, r) = bone(world, e, foot);
    let middle = p + r * Vec3::new(0.0, -SOLE, 0.0);
    [
        Vec3::ZERO,
        Vec3::new(0.0, 0.0, 0.08),
        Vec3::new(0.0, 0.0, -0.12),
        Vec3::new(0.04, 0.0, 0.0),
        Vec3::new(-0.04, 0.0, 0.0),
    ]
    .iter()
    .map(|&o| middle + r * o)
    .collect()
}

/// Asserts that every point of both soles is within 2 cm of the ground below it, as `ground`
/// gives its height, and not in it.
fn on_the_ground(world: &World, e: Entity, ground: impl Fn(Vec3) -> f32, case: &str) {
    for foot in ["foot_l", "foot_r"] {
        for s in sole(world, e, foot) {
            let above = s.y - ground(s);
            assert!(
                above.abs() <= 0.02,
                "{case}, {foot}: the sole at {s} is {above} m above the ground"
            );
            assert!(
                above >= -1.0e-3,
                "{case}, {foot}: the sole at {s} is {} m in the ground",
                -above
            );
        }
    }
}

// req: ENG-ANIM-005
#[test]
fn foot_placement_stands_each_foot_on_a_25_degree_slope_and_on_018_m_stairs() {
    let angle = 25f32.to_radians();
    // Across the slope, so one foot stands 9 cm above the other, and facing down it.
    for facing in [0.0f32, 90.0] {
        let (mut world, mut schedule) = sim(|w| slope(w, angle), adjusted_set(), |_, _| {});
        let skeleton = humanoid("humanoid.glb", 1.6);
        let p = character(&mut world, "humanoid", skeleton, Vec3::new(0.0, 0.1, 0.0));
        world.get_mut::<Transform>(p).unwrap().rotation =
            Quat::from_rotation_y(facing.to_radians());
        for _ in 0..90 {
            tick(&mut world, &mut schedule);
        }
        let still = at(&world, p);
        tick(&mut world, &mut schedule);
        let moved = (at(&world, p) - still).length();
        assert!(
            moved < 1.0e-3,
            "facing {facing}°: it moved {moved} m in a tick"
        );
        let case = format!("the slope, facing {facing}°");
        on_the_ground(&world, p, |s| s.x * angle.tan(), &case);
    }

    // Stairs of 0.18 m rising along +X, the character standing across the first step's edge.
    let stairs = |w: &mut PhysicsWorld| {
        floor(w);
        block(w, Vec3::new(0.0, -0.2, -5.0), Vec3::new(0.6, 0.18, 5.0));
        block(w, Vec3::new(0.6, -0.2, -5.0), Vec3::new(5.0, 0.36, 5.0));
    };
    let ground = |s: Vec3| -> f32 {
        if s.x >= 0.6 {
            0.36
        } else if s.x >= 0.0 {
            0.18
        } else {
            0.0
        }
    };
    let (mut world, mut schedule) = sim(stairs, adjusted_set(), |_, _| {});
    let skeleton = humanoid("humanoid.glb", 1.6);
    let p = character(&mut world, "humanoid", skeleton, Vec3::new(0.05, 0.25, 0.0));
    for _ in 0..90 {
        tick(&mut world, &mut schedule);
    }
    let (l, r) = (sole(&world, p, "foot_l")[0], sole(&world, p, "foot_r")[0]);
    let step = (ground(l) - ground(r)).abs();
    assert!(step > 0.17, "the feet stand on one step: {l} and {r}");
    on_the_ground(&world, p, ground, "the stairs");
}

#[test]
fn foot_placement_fades_out_while_the_character_falls_and_back_in_once_it_stands() {
    let (mut world, mut schedule) = sim(floor, adjusted_set(), |_, _| {});
    let skeleton = humanoid("humanoid.glb", 1.6);
    let p = character(&mut world, "humanoid", skeleton, Vec3::new(0.0, 0.45, 0.0));
    // How far foot placement lowered the pelvis from its bind height.
    let lowered =
        |world: &World| 0.848 - world.get::<TickPose>(p).unwrap().0.current[0].translation.y;
    let mut faded = 0;
    for _ in 0..15 {
        tick(&mut world, &mut schedule);
        let height = at(&world, p).y;
        // Its rays reach the floor, but it is in the air.
        if height > 0.05 && lowered(&world).abs() < 1.0e-5 {
            faded += 1;
        }
    }
    assert!(faded >= 2, "foot placement didn't fade out in the air");
    for _ in 0..60 {
        tick(&mut world, &mut schedule);
    }
    // Standing, its feet reach the floor 1 cm below the capsule.
    let drop = lowered(&world);
    assert!((drop - SKIN).abs() < 1.0e-3, "the pelvis is {drop} m lower");
}

#[test]
fn conversation_participants_look_at_each_other_and_code_takes_precedence() {
    let mut world = World::new();
    register_components(&mut world);
    world.insert_resource(Conversation {
        active: true,
        owner: 7,
        speakers: vec![8],
        ..Conversation::default()
    });
    world.end_startup();
    let player = world.spawn();
    world.insert(player, Player);
    let (owner, speaker, other) = (world.spawn(), world.spawn(), world.spawn());
    let ids = [(7, owner), (8, speaker), (9, other)];
    let live = |id: u64| ids.iter().find(|(i, _)| *i == id).map(|(_, e)| *e);
    let step = |world: &mut World| {
        let targets = conversation_targets(world, &live);
        set_conversation_targets(world, targets);
    };
    let current = |world: &World, e: Entity| world.get::<LookAt>(e).and_then(|l| l.current());
    step(&mut world);
    assert_eq!(current(&world, owner), Some(LookTarget::Entity(player)));
    assert_eq!(current(&world, speaker), Some(LookTarget::Entity(player)));
    assert_eq!(current(&world, player), Some(LookTarget::Entity(owner)));
    assert_eq!(current(&world, other), None);

    // While a line by the second NPC shows, the player looks at that speaker, and back at the
    // owner once nothing is shown.
    let line = |by| Shown::Line {
        label: "smith".into(),
        by,
        text: "Mind the forge.".into(),
        tag: None,
        globals: Default::default(),
    };
    world.insert_resource(ConversationUi::default());
    world.resource_mut::<ConversationUi>().shown = line(Some(8));
    step(&mut world);
    assert_eq!(current(&world, player), Some(LookTarget::Entity(speaker)));
    assert_eq!(current(&world, owner), Some(LookTarget::Entity(player)));
    // A line by someone who isn't in the conversation leaves the player facing the owner.
    world.resource_mut::<ConversationUi>().shown = line(Some(9));
    step(&mut world);
    assert_eq!(current(&world, player), Some(LookTarget::Entity(owner)));
    world.resource_mut::<ConversationUi>().shown = line(Some(8));
    step(&mut world);
    world.resource_mut::<ConversationUi>().shown = Shown::Nothing;
    step(&mut world);
    assert_eq!(current(&world, player), Some(LookTarget::Entity(owner)));

    // A target game code sets takes precedence, and survives the conversation's end.
    let point = LookTarget::Point(Vec3::new(1.0, 2.0, 3.0));
    world.get_mut::<LookAt>(owner).unwrap().target = Some(point);
    step(&mut world);
    assert_eq!(current(&world, owner), Some(point));
    world.resource_mut::<Conversation>().active = false;
    step(&mut world);
    assert_eq!(current(&world, owner), Some(point));
    assert_eq!(current(&world, speaker), None);
    assert_eq!(current(&world, player), None);
}
