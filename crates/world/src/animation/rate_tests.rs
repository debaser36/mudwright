//! The pose update rate in a world that render draws: distance from the camera and render's
//! report of what it drew, interpolated and teleported tick poses, the tick poses render
//! takes, and playback on the reduced update.

use std::f32::consts::{PI, TAU};
use std::sync::Arc;

use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{
    Entity, Phase, Schedule, ScheduleBuilder, Transform, World, add_transform_propagation,
};
use mudwright_physics::{MovementIntent, PhysicsWorld};
use mudwright_render::{
    BonePose, Camera, GraphicsSettings, MeshHandle, MeshInfo, Prepared, PreviewInstance,
    PreviewLight, PreviewView, Scene, Sphere, TickPoses, TimeOfDay,
};

use super::rate::rate_of;
use super::system_tests::{SKIN, at, block, clip, flat, humanoid_set, request, sim};
use super::tests::humanoid;
use super::*;
use crate::extract::{Extracted, Model, add_extract_systems, register_extract};
use crate::npc::{FullySimulated, Npc, SimSettings, register_simulation};
use crate::physics::Player;
use crate::stream::Persistent;

/// The left hand's bone in [`humanoid`].
const HAND: usize = 5;
const ASPECT: f32 = 16.0 / 9.0;

/// The humanoid set with `wave`: a looping 2 s clip that turns the left hand a full turn about
/// its arm at a constant rate, 3° per tick at 60 ticks per second; and the same clip as `walk`,
/// authored at 1 m/s.
fn wave_set() -> ClipSet {
    let wave = clip("wave", 2.0, &["hand_l"], |_, u| {
        (Quat::from_rotation_x(u * TAU), None)
    });
    let mut walk = CueClip::looping(Arc::clone(&wave));
    walk.speed = Some(1.0);
    humanoid_set(0.0)
        .with("wave", CueClip::looping(wave))
        .with("walk", walk)
}

/// A floor 400 m across whose top is at height 0.
fn wide_floor(w: &mut PhysicsWorld) {
    block(
        w,
        Vec3::new(-200.0, -0.2, -200.0),
        Vec3::new(200.0, 0.0, 200.0),
    );
}

/// A world with physics, animation playing `set`, render-extract, and the simulation of live
/// NPCs, whose scene a renderer draws; and the mesh its characters draw.
fn drawn_world(set: ClipSet) -> (World, Schedule, MeshHandle) {
    drawn_world_with(set, |_, _| {})
}

/// As [`drawn_world`], with the systems `setup` registers.
fn drawn_world_with(
    set: ClipSet,
    setup: impl FnOnce(&mut World, &mut ScheduleBuilder),
) -> (World, Schedule, MeshHandle) {
    let (world, schedule) = sim(wide_floor, set, |w, b: &mut ScheduleBuilder| {
        register_extract(w);
        add_transform_propagation(b);
        add_extract_systems(b);
        register_simulation(w, b, SimSettings::default());
        setup(w, b);
    });
    let mut scene = world.resource_mut::<Scene>();
    scene.rendered = true;
    let mesh = scene.add_mesh(MeshInfo {
        bounds: Sphere {
            center: Vec3::Y,
            radius: 1.0,
        },
        levels: 1,
        parts: 1,
        uv_density: 1.0,
    });
    drop(scene);
    (world, schedule, mesh)
}

/// One tick, with `during` run after the pre-tick phase.
fn tick_with(world: &mut World, schedule: &mut Schedule, during: impl FnOnce(&mut World)) {
    world.copy_previous_transforms();
    schedule.run_phase(world, Phase::PreTick);
    during(world);
    schedule.run_phase(world, Phase::Tick);
    schedule.run_phase(world, Phase::PostTick);
}

fn tick(world: &mut World, schedule: &mut Schedule) {
    tick_with(world, schedule, |_| {});
}

/// Render-extract and frame preparation, at the interpolation factor `alpha`.
fn draw(world: &mut World, schedule: &mut Schedule, alpha: f32) -> Prepared {
    world.resource_mut::<Scene>().interpolation = alpha;
    schedule.run_phase(world, Phase::RenderExtract);
    world
        .resource_mut::<Scene>()
        .prepare(ASPECT, &GraphicsSettings::default())
}

fn frame(world: &mut World, schedule: &mut Schedule) {
    tick(world, schedule);
    draw(world, schedule, 1.0);
}

/// A humanoid NPC with persistent ID `id` standing at `at`, drawn with `mesh`, at full or
/// reduced simulation.
fn npc(world: &mut World, mesh: MeshHandle, id: u64, at: Vec3, full: bool) -> Entity {
    let e = world.spawn();
    world.insert(e, Persistent(id));
    world.insert(e, Transform::from_translation(at));
    world.insert(e, Npc);
    if full {
        world.insert(e, FullySimulated);
    }
    world.insert(e, Animator::new("humanoid"));
    world.insert(e, AnimatedSkeleton(humanoid("humanoid.glb", 1.6)));
    world.insert(
        e,
        Model {
            skinned: true,
            ..Model::new(mesh)
        },
    );
    e
}

fn casting_no_shadow(world: &World, e: Entity) {
    world.get_mut::<Model>(e).unwrap().casts_shadows = false;
}

fn wave(world: &World, entities: &[Entity]) {
    for &e in entities {
        request(world, e, Request::cue("wave", Priority::HIGH));
    }
}

fn instance(world: &World, e: Entity) -> mudwright_render::InstanceHandle {
    world.resource::<Extracted>().instance(e).unwrap()
}

fn tick_poses(world: &World, e: Entity) -> TickPoses {
    world.get::<TickPose>(e).unwrap().0.clone()
}

/// The poses render holds for an entity's instance.
fn held(world: &World, e: Entity) -> TickPoses {
    let h = instance(world, e);
    world.resource::<Scene>().poses(h).unwrap().clone()
}

/// The pose an animator evaluates now, on the humanoid skeleton.
fn evaluated(world: &World, e: Entity) -> Vec<BonePose> {
    let anim = world.resource::<Animation>();
    let set = anim.clip_set("humanoid").unwrap();
    let skeleton = humanoid("humanoid.glb", 1.6);
    let bound = Bound::new(set, &skeleton, &skeleton).unwrap();
    world.get::<Animator>(e).unwrap().pose(&bound)
}

fn assert_poses_near(a: &[BonePose], b: &[BonePose], what: &str) {
    assert_eq!(a.len(), b.len(), "{what}");
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        let angle = x.rotation.angle_between(y.rotation);
        let d = x.translation.distance(y.translation);
        assert!(
            angle < 1.0e-3 && d < 1.0e-4,
            "{what}: bone {i}: {x:?} vs {y:?}"
        );
    }
}

/// The angles between consecutive rotations, each within `tolerance` of their mean, and the
/// mean.
fn equal_steps(rotations: &[Quat], tolerance: f32, what: &str) -> f32 {
    let steps: Vec<f32> = rotations
        .windows(2)
        .map(|w| w[0].angle_between(w[1]))
        .collect();
    let mean = steps.iter().sum::<f32>() / steps.len() as f32;
    for (k, s) in steps.iter().enumerate() {
        assert!(
            (s - mean).abs() <= tolerance * mean,
            "{what}: step {k} turns {}° against a mean of {}°",
            s.to_degrees(),
            mean.to_degrees()
        );
    }
    mean
}

// req: ENG-ANIM-030
#[test]
fn far_and_reduced_npcs_send_an_interpolated_tick_pose_in_every_tick() {
    let (mut world, mut schedule, mesh) = drawn_world(wave_set());
    let far = npc(&mut world, mesh, 2, Vec3::new(0.0, SKIN, -50.0), true);
    let reduced = npc(&mut world, mesh, 3, Vec3::new(3.0, SKIN, -50.0), false);
    // Both walk sideways at 1 m/s: the fully simulated one by its intent, the reduced one as
    // its routine moves it, which locomotion measures over its update.
    let walking = MovementIntent {
        velocity: Vec3::X,
        ..MovementIntent::default()
    };
    world.insert(far, walking);
    let mut hands: [Vec<Quat>; 2] = Default::default();
    for t in 0..150 {
        world.get_mut::<Transform>(reduced).unwrap().translation.x += 1.0 / 60.0;
        let before = [far, reduced].map(|e| world.get::<TickPose>(e).map(|p| p.0.clone()));
        frame(&mut world, &mut schedule);
        // Both are evaluated by now, the reduced NPC at least twice.
        if t < 45 {
            continue;
        }
        for (i, e) in [far, reduced].into_iter().enumerate() {
            let walk = world
                .get::<Animator>(e)
                .unwrap()
                .requested(Layer::Base)
                .to_vec();
            assert_eq!(walk, [("walk".into(), 1.0)], "tick {t}");
            let now = tick_poses(&world, e);
            assert!(!now.teleported, "tick {t}");
            let last = before[i].as_ref().unwrap();
            assert_ne!(last.current, now.current, "tick {t}: no new tick pose");
            assert_eq!(last.current, now.previous, "tick {t}");
            hands[i].push(now.current[HAND].rotation);
        }
    }
    assert_eq!(rate_of(&world, far), Some(UpdateRate::Every(4)));
    assert_eq!(rate_of(&world, reduced), Some(UpdateRate::Reduced));
    for (hand, what) in hands.iter().zip(["every 4th tick", "reduced update"]) {
        let mean = equal_steps(hand, 0.1, what);
        assert!((mean.to_degrees() - 3.0).abs() < 0.1, "{what}: {mean}");
    }
}

#[test]
fn the_rate_falls_with_distance_and_the_player_and_near_npcs_evaluate_out_of_view() {
    let (mut world, mut schedule, mesh) = drawn_world(wave_set());
    let near = npc(&mut world, mesh, 2, Vec3::new(0.0, SKIN, 15.0), true);
    let mid = npc(&mut world, mesh, 3, Vec3::new(0.0, SKIN, -30.0), true);
    let behind = npc(&mut world, mesh, 4, Vec3::new(0.0, SKIN, 30.0), true);
    let player = npc(&mut world, mesh, 5, Vec3::new(0.0, SKIN, 80.0), true);
    world.remove::<Npc>(player);
    world.remove::<FullySimulated>(player);
    world.insert(player, Player);
    for e in [near, behind, player] {
        casting_no_shadow(&world, e);
    }
    for _ in 0..10 {
        frame(&mut world, &mut schedule);
    }
    assert_eq!(rate_of(&world, near), Some(UpdateRate::EveryTick));
    assert_eq!(rate_of(&world, mid), Some(UpdateRate::Every(2)));
    assert_eq!(rate_of(&world, behind), None, "it never sent a pose");
    assert_eq!(rate_of(&world, player), Some(UpdateRate::EveryTick));
}

// req: ENG-ANIM-031
#[test]
fn an_npc_coming_into_view_sends_its_next_pose_as_a_teleported_pose() {
    let (mut world, mut schedule, mesh) = drawn_world(wave_set());
    let far = npc(&mut world, mesh, 2, Vec3::new(0.0, SKIN, -30.0), true);
    let near = npc(&mut world, mesh, 3, Vec3::new(2.0, SKIN, -10.0), true);
    for e in [far, near] {
        casting_no_shadow(&world, e);
    }
    let npcs = [far, near];
    for _ in 0..30 {
        wave(&world, &npcs);
        frame(&mut world, &mut schedule);
    }
    // The camera turns away: the far NPC leaves the view after the next frame and tick.
    world.resource_mut::<Scene>().camera.rotation = Quat::from_rotation_y(PI);
    for _ in 0..2 {
        wave(&world, &npcs);
        frame(&mut world, &mut schedule);
    }
    let left = held(&world, far);
    let cue_time = |world: &World| world.get::<Animator>(far).unwrap().cues(Layer::Base)[0].time;
    let time_left = cue_time(&world);
    // 10 s out of view: playback goes on, and no pose is sent.
    for t in 0..600 {
        wave(&world, &npcs);
        let near_before = tick_poses(&world, near);
        frame(&mut world, &mut schedule);
        assert_eq!(held(&world, far), left, "tick {t}");
        assert_ne!(
            tick_poses(&world, near).current,
            near_before.current,
            "tick {t}"
        );
        if t == 299 {
            assert_ne!(cue_time(&world), time_left, "its playback goes on");
        }
    }
    assert_eq!(rate_of(&world, far), Some(UpdateRate::Off));

    // The first frame in view shows the far NPC's old pose, and the near one's current pose.
    world.resource_mut::<Scene>().camera.rotation = Quat::IDENTITY;
    let prepared = draw(&mut world, &mut schedule, 0.5);
    assert!(
        prepared
            .main
            .iter()
            .any(|d| d.instance == instance(&world, far))
    );
    assert_eq!(held(&world, far), left);
    let near_held = held(&world, near);
    assert_eq!(near_held, tick_poses(&world, near));
    assert_poses_near(&near_held.current, &evaluated(&world, near), "the near NPC");

    // Its next tick sends its current pose as a teleported pose: no frame blends it with the
    // pose it left view with.
    wave(&world, &npcs);
    frame(&mut world, &mut schedule);
    let now = held(&world, far);
    assert!(now.teleported);
    assert_poses_near(&now.current, &evaluated(&world, far), "the far NPC");
    for alpha in [0.0, 0.5, 1.0] {
        assert_eq!(now.blended(alpha), now.current.to_vec());
    }
    // From the next tick on, it interpolates again.
    wave(&world, &npcs);
    frame(&mut world, &mut schedule);
    assert!(!held(&world, far).teleported);
}

// req: ENG-ANIM-051
#[test]
fn npcs_drawn_only_in_a_shadow_cascade_or_a_preview_view_send_a_tick_pose_every_tick() {
    let (mut world, mut schedule, mesh) = drawn_world(wave_set());
    // At noon, beside the view's frustum, so only a cascade draws it; and two behind the camera
    // that cast no shadow, one of them on a preview view.
    world.resource_mut::<Scene>().time = TimeOfDay {
        day: 0,
        fraction: 0.5,
    };
    let shadowed = npc(&mut world, mesh, 2, Vec3::new(70.0, SKIN, -40.0), true);
    let shown = npc(&mut world, mesh, 3, Vec3::new(0.0, SKIN, 50.0), true);
    let unseen = npc(&mut world, mesh, 4, Vec3::new(4.0, SKIN, 50.0), true);
    for e in [shown, unseen] {
        casting_no_shadow(&world, e);
    }
    let npcs = [shadowed, shown, unseen];
    let preview = |world: &World, e: Entity| PreviewView {
        camera: Camera::default(),
        light: PreviewLight {
            direction: Vec3::NEG_Y,
            color: Vec3::ONE,
            ambient: Vec3::splat(0.1),
        },
        instances: vec![PreviewInstance {
            shows: world.resource::<Extracted>().instance(e),
            ..PreviewInstance::new(mesh, Default::default(), Arc::from([]))
        }],
        size: [256, 256],
    };
    for t in 0..80 {
        wave(&world, &npcs);
        let before = npcs.map(|e| world.get::<TickPose>(e).map(|p| p.0.current.clone()));
        tick(&mut world, &mut schedule);
        if t >= 20 {
            for (i, e) in [shadowed, shown].into_iter().enumerate() {
                let now = tick_poses(&world, e).current;
                assert_ne!(before[i].as_ref(), Some(&now), "tick {t}: no new tick pose");
            }
            assert_eq!(before[2], None, "tick {t}: never in view, it sends no pose");
        }
        let view = preview(&world, shown);
        world.resource_mut::<Scene>().request_preview(view).unwrap();
        let prepared = draw(&mut world, &mut schedule, 1.0);
        let h = instance(&world, shadowed);
        assert!(!prepared.main.iter().any(|d| d.instance == h));
        assert!(
            prepared
                .cascades
                .iter()
                .any(|c| c.draws.iter().any(|d| d.instance == h))
        );
    }
    assert_eq!(rate_of(&world, shadowed), Some(UpdateRate::Every(4)));
    assert_eq!(rate_of(&world, shown), Some(UpdateRate::Every(4)));
    assert_eq!(rate_of(&world, unseen), None, "it never sent a pose");
}

// req: ENG-REN-059
#[test]
fn render_blends_the_played_tick_poses_by_equal_angles_at_144_fps_and_shows_a_teleport_at_once() {
    let (mut world, mut schedule, mesh) = drawn_world(wave_set());
    let p = npc(&mut world, mesh, 2, Vec3::new(0.0, SKIN, -5.0), true);
    world.remove::<Npc>(p);
    world.remove::<FullySimulated>(p);
    world.insert(p, Player);
    let mut ticks = 0u64;
    let mut hands = Vec::new();
    for k in 0..432u32 {
        let ticks_at = f64::from(k) / 144.0 * 60.0;
        while (ticks as f64) < ticks_at.floor() {
            wave(&world, &[p]);
            tick(&mut world, &mut schedule);
            ticks += 1;
        }
        let alpha = (ticks_at - ticks_at.floor()) as f32;
        draw(&mut world, &mut schedule, alpha);
        if k >= 144 {
            hands.push(held(&world, p).blended(alpha)[HAND].rotation);
        }
    }
    let mean = equal_steps(&hands, 0.05, "144 fps");
    assert!((mean.to_degrees() - 1.25).abs() < 0.05, "{mean}");

    // A teleport shows the current pose in the next frame, whatever its factor.
    wave(&world, &[p]);
    tick_with(&mut world, &mut schedule, |w| {
        w.teleport(p, Transform::from_translation(Vec3::new(20.0, SKIN, -5.0)));
    });
    draw(&mut world, &mut schedule, 0.3);
    let now = held(&world, p);
    assert!(now.teleported);
    assert_eq!(now.blended(0.3), now.current.to_vec());
}

/// The humanoid set whose lunge sends `foot_left` at 0.2 and 0.6 s.
fn stepping_set() -> ClipSet {
    let set = humanoid_set(0.0);
    let mut lunge = set.cue("lunge").unwrap().clone();
    lunge.events = [0.2, 0.6]
        .map(|time| ClipEvent {
            name: "foot_left".into(),
            time,
        })
        .to_vec();
    set.with("lunge", lunge)
}

/// The clip events and cue-finished events sent, with their ticks.
#[derive(Default)]
struct Sent {
    clip: Vec<(Entity, u64)>,
    finished: Vec<(Entity, u64)>,
}

// req: ENG-ANIM-050
#[test]
fn npcs_on_the_reduced_update_play_back_with_it_moved_by_root_motion_without_clip_events() {
    let (mut world, mut schedule) = sim(wide_floor, stepping_set(), |w, b| {
        register_simulation(w, b, SimSettings::default());
        w.insert_resource(Sent::default());
        b.add(Phase::PostTick, "record", |world, cx| {
            let tick = world.tick();
            let clip: Vec<Entity> = cx
                .read_events::<ClipEventSent>(world)
                .iter()
                .map(|e| e.entity)
                .collect();
            let finished: Vec<Entity> = cx
                .read_events::<CueFinished>(world)
                .iter()
                .filter(|e| &*e.cue == "lunge")
                .map(|e| e.entity)
                .collect();
            let mut sent = world.resource_mut::<Sent>();
            sent.clip.extend(clip.into_iter().map(|e| (e, tick)));
            sent.finished
                .extend(finished.into_iter().map(|e| (e, tick)));
        });
    });
    let spawn = |world: &mut World, id: u64, x: f32, full: bool| {
        let e = world.spawn();
        world.insert(e, Persistent(id));
        world.insert(e, Transform::from_translation(Vec3::new(x, SKIN, 0.0)));
        world.insert(e, Npc);
        if full {
            world.insert(e, FullySimulated);
        }
        world.insert(e, Animator::new("humanoid"));
        world.insert(e, AnimatedSkeleton(humanoid("humanoid.glb", 1.6)));
        e
    };
    // The lunge is requested in tick 30, an update tick of the reduced NPCs: one whose ID
    // plus 30 is a multiple of the 15-tick interval.
    let full = spawn(&mut world, 1, 0.0, true);
    let reduced = spawn(&mut world, 120, 3.0, false);
    // Switched halfway through the lunge, in tick 54, an update tick of the first.
    let to_reduced = spawn(&mut world, 6, 6.0, true);
    let to_full = spawn(&mut world, 135, 9.0, false);
    let all = [full, reduced, to_reduced, to_full];
    for _ in 0..30 {
        tick(&mut world, &mut schedule);
    }
    let start = all.map(|e| at(&world, e));
    let first = world.tick();
    for t in 30..120 {
        if t == 54 {
            world.remove::<FullySimulated>(to_reduced);
            world.insert(to_full, FullySimulated);
        }
        for e in all {
            request(&world, e, Request::cue("lunge", Priority::HIGH));
        }
        tick(&mut world, &mut schedule);
    }
    let sent = world.resource::<Sent>();
    let finished = |e: Entity| {
        let ticks: Vec<u64> = sent
            .finished
            .iter()
            .filter(|(f, _)| *f == e)
            .map(|(_, t)| *t - first)
            .collect();
        assert_eq!(ticks.len(), 1, "{ticks:?}");
        ticks[0]
    };
    // 0.8 s, and the reduced NPC's fourth update, 0.75 s after its first.
    assert_eq!(finished(full), 47);
    assert_eq!(finished(reduced), 45);
    let clip_events = |e: Entity| sent.clip.iter().filter(|(c, _)| *c == e).count();
    assert_eq!(clip_events(full), 2);
    assert_eq!(clip_events(reduced), 0);
    for e in [to_reduced, to_full] {
        let ticks = finished(e);
        assert!((ticks as i64 - 47).abs() <= 15, "{ticks}");
    }
    let covered = |i: usize| flat(at(&world, all[i]) - start[i]);
    for i in 1..4 {
        let (c, reference) = (covered(i), covered(0));
        assert!(
            (c - reference).abs() < 0.02,
            "{i}: {c} m against {reference} m"
        );
    }
    assert!((covered(0) - 2.0).abs() < 0.02, "{}", covered(0));
}

/// The stepping set whose lunge also sends `hit` at 0.4 s, with `walk` authored at 1 m/s.
fn fight_set() -> ClipSet {
    let set = stepping_set();
    let mut lunge = set.cue("lunge").unwrap().clone();
    lunge.events.push(ClipEvent {
        name: "hit".into(),
        time: 0.4,
    });
    let walk = wave_set().cue("walk").unwrap().clone();
    set.with("lunge", lunge).with("walk", walk)
}

/// The clip events sent, by entity, with their ticks.
#[derive(Default)]
struct Events(Vec<(Entity, u64, Arc<str>)>);

/// What a scripted fight showed: the clip events the test NPC sent, with their ticks counted
/// from the fight's start; its position in every tick; and its update rate at the end.
struct Fight {
    events: Vec<(u64, Arc<str>)>,
    path: Vec<Vec3>,
    rate: Option<UpdateRate>,
}

/// A 600-tick fight between the player and a test NPC, scripted by tick number and drawn from
/// `camera` after every tick: four rounds of a root-motion lunge at the player, which sends
/// `hit` and two steps, and a walk back.
fn scripted_fight(camera: Camera) -> Fight {
    let (mut world, mut schedule, mesh) = drawn_world_with(fight_set(), |w, b| {
        w.insert_resource(Events::default());
        b.add(Phase::PostTick, "record_clip_events", |world, cx| {
            let tick = world.tick();
            let sent: Vec<(Entity, u64, Arc<str>)> = cx
                .read_events::<ClipEventSent>(world)
                .iter()
                .map(|e| (e.entity, tick, Arc::clone(&e.event)))
                .collect();
            world.resource_mut::<Events>().0.extend(sent);
        });
    });
    let foe = npc(&mut world, mesh, 2, Vec3::new(0.0, SKIN, -40.0), true);
    let player = npc(&mut world, mesh, 5, Vec3::new(0.0, SKIN, -45.0), true);
    world.remove::<Npc>(player);
    world.remove::<FullySimulated>(player);
    world.insert(player, Player);
    world.resource_mut::<Scene>().camera = camera;
    let start = world.tick();
    let mut path = Vec::new();
    for t in 0..600 {
        let round = t % 150;
        let back = if (60..140).contains(&round) {
            Vec3::Z * 1.5
        } else {
            Vec3::ZERO
        };
        tick_with(&mut world, &mut schedule, |w| {
            if round < 48 {
                request(w, foe, Request::cue("lunge", Priority::HIGH));
            }
            w.insert(
                foe,
                MovementIntent {
                    velocity: back,
                    ..MovementIntent::default()
                },
            );
        });
        draw(&mut world, &mut schedule, 1.0);
        path.push(at(&world, foe));
    }
    let events = world
        .resource::<Events>()
        .0
        .iter()
        .filter(|(e, ..)| *e == foe)
        .map(|(_, tick, name)| (tick - start, Arc::clone(name)))
        .collect();
    let rate = rate_of(&world, foe);
    Fight { events, path, rate }
}

// req: ENG-ANIM-014
#[test]
fn clip_events_and_root_motion_are_the_same_with_the_camera_3_m_off_or_60_m_off_turned_away() {
    // The camera looks along -Z: 3 m in front of the test NPC, or 60 m from it facing away.
    let near = scripted_fight(Camera {
        position: Vec3::new(0.0, 1.6, -37.0),
        ..Camera::default()
    });
    let far = scripted_fight(Camera {
        position: Vec3::new(0.0, 1.6, 20.0),
        rotation: Quat::from_rotation_y(PI),
        ..Camera::default()
    });
    // Its pose is evaluated every tick in the first run and not at all in the second.
    assert_eq!(near.rate, Some(UpdateRate::EveryTick));
    assert_ne!(far.rate, Some(UpdateRate::EveryTick));
    assert_ne!(far.rate, near.rate);
    let hits = near.events.iter().filter(|(_, n)| &**n == "hit").count();
    assert_eq!(hits, 4, "{:?}", near.events);
    assert_eq!(near.events.len(), 12, "{:?}", near.events);
    assert_eq!(near.events, far.events);
    for (t, (a, b)) in near.path.iter().zip(&far.path).enumerate() {
        assert!(a.distance(*b) < 1.0e-4, "tick {t}: {a} against {b}");
    }
    // Each lunge covered its 2 m.
    let lunged = flat(near.path[47] - near.path[0]);
    assert!(lunged > 1.9, "{lunged}");
}
