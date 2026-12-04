//! The animation systems in a world with physics: root motion through the character
//! controller, steering, locomotion, and the run-time bone check.

use std::f32::consts::FRAC_PI_2;
use std::sync::Arc;

use mudwright_assets::AssetId;
use mudwright_core::math::{Mat4, Quat, Vec2, Vec3};
use mudwright_ecs::{Entity, Phase, Schedule, ScheduleBuilder, Transform, World};
use mudwright_physics::{
    BodyDesc, BodyKind, Layer as BodyLayer, Layers, MovementIntent, Owner, PhysicsWorld, Pose,
    Shape,
};
use mudwright_platform::{ActionRegistry, ActionValue, InputSnapshot, ValueType};
use mudwright_render::{Bone, BonePose, Skeleton, bone_globals};

use super::bind::heading;
use super::tests::humanoid;
use super::*;
use crate::physics::{
    Player, PlayerActions, TickInput, register_physics, register_player_movement,
};
use crate::stream::{Persistent, register_components};
use crate::testkit::logs;

pub(super) const TICK: f32 = 1.0 / 60.0;
/// The gap a resting capsule keeps above the ground.
pub(super) const SKIN: f32 = 0.01;

/// A static box of scenery from `min` to `max`.
pub(super) fn block(w: &mut PhysicsWorld, min: Vec3, max: Vec3) {
    let owner = Owner::Scenery {
        area: Arc::from("test"),
        item: 0,
        asset: AssetId::of("block.glb"),
    };
    let shape = Shape::Box {
        half_extents: (max - min) * 0.5,
    };
    let pose = Pose::at((min + max) * 0.5);
    let desc = BodyDesc::new(BodyKind::Static, pose, shape, BodyLayer::WORLD, owner);
    w.add_body(desc).unwrap();
}

/// A floor whose top is at height 0.
pub(super) fn floor(w: &mut PhysicsWorld) {
    block(w, Vec3::new(-30.0, -0.2, -30.0), Vec3::new(30.0, 0.0, 30.0));
}

/// A world with the world layer's components, the scenery `scene` builds, the systems `setup`
/// registers, physics, and animation with the clip set `set`.
pub(super) fn sim(
    scene: impl FnOnce(&mut PhysicsWorld),
    set: ClipSet,
    setup: impl FnOnce(&mut World, &mut ScheduleBuilder),
) -> (World, Schedule) {
    let mut world = World::new();
    let mut b = ScheduleBuilder::new();
    register_components(&mut world);
    let mut p = PhysicsWorld::new(Layers::new(), TICK);
    scene(&mut p);
    setup(&mut world, &mut b);
    register_physics(&mut world, &mut b, p);
    register_animation(&mut world, &mut b);
    world.resource_mut::<Animation>().insert_clip_set(set);
    world.end_startup();
    let schedule = b.build(&mut world);
    (world, schedule)
}

pub(super) fn tick(world: &mut World, schedule: &mut Schedule) {
    for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
        schedule.run_phase(world, phase);
    }
}

/// The player, playing `set` on `skeleton`, standing at `at`.
pub(super) fn character(world: &mut World, set: &str, skeleton: Skeleton, at: Vec3) -> Entity {
    let e = world.spawn();
    world.insert(e, Persistent(1));
    world.insert(e, Transform::from_translation(at));
    world.insert(e, Player);
    world.insert(e, Animator::new(set));
    world.insert(e, AnimatedSkeleton(skeleton));
    e
}

pub(super) fn at(world: &World, e: Entity) -> Vec3 {
    world.get::<Transform>(e).unwrap().translation
}

pub(super) fn flat(v: Vec3) -> f32 {
    Vec2::new(v.x, v.z).length()
}

pub(super) fn request(world: &World, e: Entity, request: Request) {
    world
        .get_mut::<Animator>(e)
        .unwrap()
        .request(Layer::Base, request);
}

/// A clip of `length` seconds with one track per bone `bones` names: each sample's rotation and
/// translation at normalized time `u` from `sample`, which gives no translation for a bone
/// whose translation the clip doesn't play.
pub(super) fn clip(
    name: &str,
    length: f32,
    bones: &[&str],
    sample: impl Fn(&str, f32) -> (Quat, Option<Vec3>),
) -> Arc<Clip> {
    let count = (length * SAMPLE_RATE).round() as usize + 1;
    let u = |k: usize| k as f32 / (count - 1) as f32;
    let tracks = bones
        .iter()
        .map(|&bone| Track {
            bone: bone.to_owned(),
            rotations: (0..count).map(|k| sample(bone, u(k)).0).collect(),
            translations: (0..count).filter_map(|k| sample(bone, u(k)).1).collect(),
        })
        .collect();
    Arc::new(Clip {
        name: format!("anims.glb#{name}").into(),
        length,
        tracks,
    })
}

fn smooth(u: f32) -> f32 {
    u * u * (3.0 - 2.0 * u)
}

/// The humanoid set: `idle`, and `lunge` and `dodge`, root-motion clips whose pelvis moves 2.0
/// and 1.5 m forward; the dodge steers at `steer` degrees per second.
pub(crate) fn humanoid_set(steer: f32) -> ClipSet {
    let idle = clip("idle", 1.0, &["pelvis"], |_, _| (Quat::IDENTITY, None));
    let forward = |metres: f32, ease: fn(f32) -> f32| {
        move |_: &str, u: f32| {
            let p = Vec3::new(0.0, 0.848, -metres * ease(u));
            (Quat::IDENTITY, Some(p))
        }
    };
    let lunge = clip("lunge", 0.8, &["pelvis"], forward(2.0, smooth));
    let dodge = clip("dodge", 1.0, &["pelvis"], forward(1.5, |u| u));
    let mut lunge = CueClip::once(lunge);
    lunge.root_motion = true;
    let mut dodge = CueClip::once(dodge);
    dodge.root_motion = true;
    dodge.steer_rate = steer;
    ClipSet::new("humanoid", "humanoid.glb")
        .with("idle", CueClip::looping(idle))
        .with("lunge", lunge)
        .with("dodge", dodge)
}

// req: ENG-ANIM-001
#[test]
fn a_root_motion_lunge_covers_its_2_m_whatever_its_crossfade_and_stops_at_a_wall() {
    for fade in [0.0, 0.2] {
        let (mut world, mut schedule) = sim(floor, humanoid_set(0.0), |_, _| {});
        let p = character(
            &mut world,
            "humanoid",
            humanoid("humanoid.glb", 1.6),
            Vec3::new(0.0, SKIN, 0.0),
        );
        // Standing still, the locomotion system plays `idle`.
        for _ in 0..30 {
            tick(&mut world, &mut schedule);
        }
        let playing = world
            .get::<Animator>(p)
            .unwrap()
            .requested(Layer::Base)
            .to_vec();
        assert_eq!(playing, [("idle".into(), 1.0)]);
        let start = at(&world, p);
        for t in 0..90 {
            let lunge = Request::cue("lunge", Priority::HIGH).with_crossfade(fade);
            request(&world, p, lunge);
            tick(&mut world, &mut schedule);
            // The pose doesn't show the movement that moves the character.
            let pose = world.get::<TickPose>(p).unwrap().0.current.clone();
            assert!(flat(pose[0].translation) < 1.0e-4, "tick {t}: {pose:?}");
        }
        let covered = flat(at(&world, p) - start);
        assert!((covered - 2.0).abs() < 0.02, "fade {fade}: {covered} m");
    }

    // A wall whose face is 1.0 m in front of the character.
    let scene = |w: &mut PhysicsWorld| {
        floor(w);
        block(w, Vec3::new(-3.0, -0.1, -2.0), Vec3::new(3.0, 3.0, -1.0));
    };
    let (mut world, mut schedule) = sim(scene, humanoid_set(0.0), |_, _| {});
    let p = character(
        &mut world,
        "humanoid",
        humanoid("humanoid.glb", 1.6),
        Vec3::new(0.0, SKIN, 0.0),
    );
    let radius = 0.3;
    for _ in 0..90 {
        request(&world, p, Request::cue("lunge", Priority::HIGH));
        tick(&mut world, &mut schedule);
        let front = -at(&world, p).z + radius;
        assert!(front <= 1.0 + 1.0e-3, "it passed into the wall: {front} m");
    }
    let front = -at(&world, p).z + radius;
    assert!(
        front > 1.0 - 0.02,
        "it stopped short of the wall: {front} m"
    );
}

fn actions() -> (ActionRegistry, PlayerActions) {
    let mut r = ActionRegistry::new();
    let set = r.add_set("on_foot");
    let actions = PlayerActions {
        movement: r.add_action(set, "move", ValueType::Axis2, false),
        jump: r.add_action(set, "jump", ValueType::Button, false),
        crouch: r.add_action(set, "crouch", ValueType::Button, false),
        run: r.add_action(set, "run", ValueType::Button, false),
    };
    (r, actions)
}

// req: ENG-ANIM-044
#[test]
fn a_dodge_turns_toward_input_held_to_the_side_at_its_steer_rate() {
    for (steer, turned) in [(90.0, -45.0), (0.0, 0.0)] {
        let (r, a) = actions();
        let (mut world, mut schedule) = sim(floor, humanoid_set(steer), |_, b| {
            register_player_movement(b, a);
        });
        let p = character(
            &mut world,
            "humanoid",
            humanoid("humanoid.glb", 1.6),
            Vec3::new(0.0, SKIN, 0.0),
        );
        // Input held to the right, 90° from the character's facing, for 0.5 s of the dodge.
        let mut input = InputSnapshot::at_rest(&r);
        input.set(a.movement, ActionValue::Axis2(Vec2::new(1.0, 0.0)));
        world.insert_resource(TickInput(input));
        for _ in 0..30 {
            request(&world, p, Request::cue("dodge", Priority::HIGH));
            tick(&mut world, &mut schedule);
        }
        let rotation = world.get::<Transform>(p).unwrap().rotation;
        let yaw = heading(rotation).to_degrees();
        assert!((yaw - turned).abs() <= 2.0, "steer {steer}: turned {yaw}°");
        // Root motion replaced the input's velocity: it moved 0.75 m along its facing.
        let moved = flat(at(&world, p));
        assert!((moved - 0.75).abs() < 0.02, "steer {steer}: {moved} m");
    }
}

/// A long-legged test skeleton for foot sliding: a pelvis 3 m up, a leg that swings about X,
/// and a foot 3 m below the hip.
fn strider() -> Skeleton {
    let bone = |name: &str, parent: Option<u16>, y: f32| Bone {
        name: name.to_owned(),
        parent,
        translation: Vec3::new(0.0, y, 0.0),
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
        inverse_bind: Mat4::IDENTITY,
    };
    let bones = vec![
        bone("pelvis", None, 3.0),
        bone("leg", Some(0), 0.0),
        bone("foot", Some(1), -3.0),
    ];
    Skeleton {
        mesh: "strider.glb".into(),
        bones: bones.into(),
        sockets: Arc::from([]),
    }
}

/// A 1 s gait authored at `speed`: in the first half the foot is planted and moves back under
/// the hip at `speed`, in the second it swings forward.
fn stride(name: &str, speed: f32) -> CueClip {
    let a = speed / 4.0;
    let gait = clip(name, 1.0, &["leg"], move |_, u| {
        let z = if u <= 0.5 {
            -a + 4.0 * a * u
        } else {
            a - 4.0 * a * (u - 0.5)
        };
        (Quat::from_rotation_x((-z / 3.0).asin()), None)
    });
    let mut c = CueClip::looping(gait);
    c.speed = Some(speed);
    c
}

fn strider_set(run: bool) -> ClipSet {
    let idle = clip("idle", 1.0, &["leg"], |_, _| (Quat::IDENTITY, None));
    let set = ClipSet::new("strider", "strider.glb")
        .with("idle", CueClip::looping(idle))
        .with("walk", stride("walk", 1.4));
    if run {
        set.with("run", stride("run", 4.0))
    } else {
        set
    }
}

/// The foot's position in the world.
fn foot(world: &World, e: Entity) -> Vec3 {
    let t = *world.get::<Transform>(e).unwrap();
    let pose = world.get::<TickPose>(e).unwrap().0.current.clone();
    let globals = bone_globals(&strider().bones, &pose);
    t.translation + t.rotation * globals[2].w_axis.truncate()
}

/// Walks a strider at `speed` for 2 s, then for 3 s checks that its cues play at `rate` times
/// their rates within 2 %, at the weights the speed it moved at in the previous tick gives,
/// and that the foot moves less than 2 cm over the ground while it is planted. With `run` in
/// the set, `run`'s weight is the share of the way from walk's 1.4 m/s to run's 4.0 m/s;
/// returns it for the ticks after one in which the character moved at `speed` within 0.1 %.
fn walk_at(set: ClipSet, speed: f32, rate: f32) -> Vec<f32> {
    let blend = set.cue("run").is_some();
    let (mut world, mut schedule) = sim(floor, set, |_, _| {});
    let p = character(&mut world, "strider", strider(), Vec3::new(0.0, SKIN, 0.0));
    world.insert(
        p,
        MovementIntent {
            velocity: Vec3::new(0.0, 0.0, -speed),
            ..MovementIntent::default()
        },
    );
    let mut last = at(&world, p);
    for _ in 0..120 {
        last = at(&world, p);
        tick(&mut world, &mut schedule);
    }
    let times = |world: &World| -> Vec<(Arc<str>, f32, f32)> {
        let animator = world.get::<Animator>(p).unwrap();
        let playing = animator.cues(Layer::Base);
        playing
            .iter()
            .map(|c| (Arc::clone(&c.cue), c.time, c.weight))
            .collect()
    };
    let mut planted: Option<Vec3> = None;
    let mut slid = 0.0f32;
    let mut at_speed = Vec::new();
    for t in 0..180 {
        let moved = flat(at(&world, p) - last) / TICK;
        last = at(&world, p);
        let k = ((moved - 1.4) / 2.6).clamp(0.0, 1.0);
        let wanted = if blend {
            vec![("walk", 1.0 - k), ("run", k)]
        } else {
            vec![("walk", 1.0)]
        };
        let before = times(&world);
        tick(&mut world, &mut schedule);
        let after = times(&world);
        let mut names: Vec<&str> = after.iter().map(|(c, ..)| &**c).collect();
        let mut expected: Vec<&str> = wanted.iter().map(|(c, _)| *c).collect();
        names.sort_unstable();
        expected.sort_unstable();
        assert_eq!(names, expected, "tick {t}");
        for &(ref cue, to, weight) in &after {
            let from = before.iter().find(|b| b.0 == *cue).map_or(0.0, |b| b.1);
            let advanced = if to >= from {
                to - from
            } else {
                to + 1.0 - from
            };
            let played = advanced / TICK;
            assert!(
                (played - rate).abs() <= 0.02 * rate,
                "{speed} m/s, tick {t}: {cue} plays at {played}"
            );
            let w = wanted
                .iter()
                .find(|(c, _)| **c == **cue)
                .map_or(0.0, |c| c.1);
            assert!((weight - w).abs() < 0.005, "{cue} at weight {weight}");
            if &**cue == "run" && (moved - speed).abs() <= 0.001 * speed {
                at_speed.push(weight);
            }
        }
        let phase = after[0].1;
        if (0.02..0.48).contains(&phase) {
            let at = foot(&world, p);
            let anchor = *planted.get_or_insert(at);
            slid = slid.max(flat(at - anchor));
        } else {
            planted = None;
        }
    }
    assert!(slid < 0.02, "{speed} m/s: a planted foot slid {slid} m");
    at_speed
}

// req: ENG-ANIM-002
#[test]
fn walk_plays_at_the_speed_over_its_authored_speed_and_its_planted_foot_holds() {
    for (speed, rate) in [(0.7, 0.5), (1.4, 1.0), (2.1, 1.5)] {
        walk_at(strider_set(false), speed, rate);
    }
    // Halfway between walk's 1.4 m/s and run's 4.0 m/s, both play at equal weight and their
    // own rates.
    let run = walk_at(strider_set(true), 2.7, 1.0);
    assert!(run.len() > 100, "{}", run.len());
    for w in run {
        assert!((w - 0.5).abs() <= 0.01, "run at weight {w}");
    }
}

// req: ENG-ANIM-002
#[test]
fn locomotion_plays_idle_below_the_start_speed_and_clamps_its_rate_scaling() {
    let set = strider_set(false);
    let walk = |speed: f32| {
        let r = super::systems::locomotion_request(
            &set,
            mudwright_physics::MovementMode::Grounded,
            false,
            speed,
        );
        (r.cues.first().map(|c| c.0.to_string()), r.rate)
    };
    assert_eq!(walk(0.05), (Some("idle".to_owned()), 1.0));
    assert_eq!(walk(0.3), (Some("walk".to_owned()), 0.5));
    assert_eq!(walk(5.0), (Some("walk".to_owned()), 1.5));
}

/// A quadruped skeleton that shares no bone with the humanoid one.
fn wolf() -> Skeleton {
    let bone = |name: &str, parent: Option<u16>, t: [f32; 3]| Bone {
        name: name.to_owned(),
        parent,
        translation: Vec3::from(t),
        rotation: Quat::from_rotation_x(0.1),
        scale: Vec3::ONE,
        inverse_bind: Mat4::IDENTITY,
    };
    let bones = vec![
        bone("hips", None, [0.0, 0.6, 0.3]),
        bone("chest", Some(0), [0.0, 0.0, -0.6]),
        bone("skull", Some(1), [0.0, 0.1, -0.3]),
        bone("tail", Some(0), [0.0, 0.0, 0.3]),
    ];
    Skeleton {
        mesh: "wolf.glb".into(),
        bones: bones.into(),
        sockets: Arc::from([]),
    }
}

// req: ENG-ANIM-052
#[test]
fn a_spawned_mesh_sharing_no_bones_with_its_clip_set_holds_its_bind_pose_with_one_error() {
    logs::start();
    let (mut world, mut schedule) = sim(floor, humanoid_set(0.0), |_, b| {
        // A game system spawns the wolf from code and asks it to play `idle`.
        b.add(Phase::Tick, "game_spawn", |world, _| {
            let wolves: Vec<Entity> = world
                .query::<(Entity, &Animator)>()
                .map(|(e, _)| e)
                .collect();
            if wolves.is_empty() {
                let e = world.spawn();
                world.insert(e, Transform::from_translation(Vec3::new(2.0, 0.0, 0.0)));
                world.insert(e, Animator::new("humanoid"));
                world.insert(e, AnimatedSkeleton(wolf()));
            }
            for e in wolves {
                request(world, e, Request::cue("idle", Priority::HIGH));
            }
        })
        .before(LOCOMOTION);
    });
    let reference = humanoid("humanoid.glb", 1.6);
    world.resource_mut::<Animation>().insert_skeleton(reference);
    for _ in 0..120 {
        tick(&mut world, &mut schedule);
    }
    let (wolf_entity, pose) = world
        .query::<(Entity, &TickPose)>()
        .map(|(e, p)| (e, p.0.current.clone()))
        .next()
        .unwrap();
    let bind: Vec<BonePose> = wolf().bones.iter().map(BonePose::bind).collect();
    assert_eq!(&*pose, &bind[..]);
    let playing = world
        .get::<Animator>(wolf_entity)
        .unwrap()
        .requested(Layer::Base)
        .to_vec();
    assert_eq!(playing, [("idle".into(), 1.0)]);
    let errors = logs::at(log::Level::Error);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].contains("humanoid") && errors[0].contains("wolf.glb"),
        "{}",
        errors[0]
    );
}

/// Whether the test's game system requests `attack`.
struct Attacking(bool);

/// The humanoid's clip set with `walk` at 1.4 m/s, and `attack` and `wave` looping.
fn fighting_set() -> ClipSet {
    let still = |name: &str| clip(name, 1.0, &["pelvis"], |_, _| (Quat::IDENTITY, None));
    let mut walk = CueClip::looping(still("walk"));
    walk.speed = Some(1.4);
    humanoid_set(0.0)
        .with("walk", walk)
        .with("attack", CueClip::looping(still("attack")))
        .with("wave", CueClip::looping(still("wave")))
}

/// Requests `cue` at `priority` on the base layer of every player.
fn request_players(world: &World, cue: &str, priority: Priority) {
    let players: Vec<Entity> = world.query::<(Entity, &Player)>().map(|(e, _)| e).collect();
    for e in players {
        request(world, e, Request::cue(cue, priority));
    }
}

/// The cues and weights the player's base layer plays.
fn playing(world: &World, p: Entity) -> Vec<(Arc<str>, f32)> {
    world
        .get::<Animator>(p)
        .unwrap()
        .requested(Layer::Base)
        .to_vec()
}

// req: ENG-ANIM-028
#[test]
fn a_system_s_attack_beats_walking_whichever_runs_first_and_the_later_system_wins_a_tie() {
    let cue = |name: &str| vec![(Arc::from(name), 1.0)];
    for attack_first in [true, false] {
        let (mut world, mut schedule) = sim(floor, fighting_set(), |world, b| {
            world.insert_resource(Attacking(false));
            let attack = b.add(Phase::Tick, "game_attack", |world, _| {
                if world.resource::<Attacking>().0 {
                    request_players(world, "attack", Priority::HIGH);
                }
            });
            if attack_first {
                attack.before(LOCOMOTION);
            } else {
                attack.after(LOCOMOTION).before(PLAYBACK);
            }
        });
        let skeleton = humanoid("humanoid.glb", 1.6);
        let p = character(&mut world, "humanoid", skeleton, Vec3::new(0.0, SKIN, 0.0));
        world.insert(
            p,
            MovementIntent {
                velocity: Vec3::new(0.0, 0.0, -1.4),
                ..MovementIntent::default()
            },
        );
        for _ in 0..30 {
            tick(&mut world, &mut schedule);
        }
        assert_eq!(playing(&world, p), cue("walk"), "first {attack_first}");
        world.resource_mut::<Attacking>().0 = true;
        for t in 0..60 {
            tick(&mut world, &mut schedule);
            assert_eq!(
                playing(&world, p),
                cue("attack"),
                "first {attack_first}, tick {t}"
            );
        }
        world.resource_mut::<Attacking>().0 = false;
        tick(&mut world, &mut schedule);
        assert_eq!(playing(&world, p), cue("walk"), "first {attack_first}");
    }
    // Two systems request at one priority: the later in the tick order wins, whichever was
    // registered first.
    for wave_later in [true, false] {
        let (mut world, mut schedule) = sim(floor, fighting_set(), |_, b| {
            b.add(Phase::Tick, "game_wave", |world, _| {
                request_players(world, "wave", Priority::MEDIUM);
            })
            .before(PLAYBACK);
            let attack = b
                .add(Phase::Tick, "game_attack", |world, _| {
                    request_players(world, "attack", Priority::MEDIUM);
                })
                .before(PLAYBACK);
            if wave_later {
                attack.before("game_wave");
            } else {
                attack.after("game_wave");
            }
        });
        let skeleton = humanoid("humanoid.glb", 1.6);
        let p = character(&mut world, "humanoid", skeleton, Vec3::new(0.0, SKIN, 0.0));
        for _ in 0..3 {
            tick(&mut world, &mut schedule);
            let later = if wave_later { "wave" } else { "attack" };
            assert_eq!(playing(&world, p), cue(later));
        }
    }
}

#[test]
fn a_root_motion_turn_turns_the_character_and_not_its_pose() {
    let turn = clip("turn", 1.0, &["pelvis"], |_, u| {
        let p = Vec3::new(0.0, 0.848, 0.0);
        (Quat::from_rotation_y(FRAC_PI_2 * smooth(u)), Some(p))
    });
    let mut turn = CueClip::once(turn);
    turn.root_motion = true;
    let set = humanoid_set(0.0).with("turn", turn);
    let (mut world, mut schedule) = sim(floor, set, |_, _| {});
    let p = character(
        &mut world,
        "humanoid",
        humanoid("humanoid.glb", 1.6),
        Vec3::new(0.0, SKIN, 0.0),
    );
    for _ in 0..80 {
        request(&world, p, Request::cue("turn", Priority::HIGH));
        tick(&mut world, &mut schedule);
        let pose = world.get::<TickPose>(p).unwrap().0.current.clone();
        assert!(pose[0].rotation.angle_between(Quat::IDENTITY) < 1.0e-3);
    }
    let yaw = heading(world.get::<Transform>(p).unwrap().rotation).to_degrees();
    assert!((yaw - 90.0).abs() < 1.0, "turned {yaw}°");
    assert!(flat(at(&world, p)) < 1.0e-3);
}
