//! Scripted fights on a 25° slope, drawn from a camera between ticks: fencers whose combat AI
//! swings swept blades, at each other or at the player, who swings by scripted input. Run with
//! the camera near and far, or at 30 fps, 60 fps, and uncapped, they send the same hits and
//! clip events and move the same way.

use std::f32::consts::{FRAC_PI_2, PI};
use std::sync::Arc;

use mudwright_assets::AssetId;
use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{Entity, Transform, add_transform_propagation};
use mudwright_physics::{BodyDesc, BodyKind, Layer as BodyLayer, Owner, PhysicsWorld, Pose, Shape};
use mudwright_platform::InputSnapshot;
use mudwright_render::{Camera, GraphicsSettings, MeshInfo, Scene, Socket, Sphere};

use super::attack::tests::{Arena, Clips, PLAYER, Recorded, arena_drawn};
use super::behavior::tests::{face, hostility, navmesh};
use super::player::tests::{actions, button};
use super::{HitEvent, HitTarget, register_player_attack};
use crate::animation::system_tests::clip;
use crate::animation::tests::humanoid;
use crate::animation::{
    AnimatedSkeleton, Animation, Animator, ClipEvent, ClipSet, CueClip, TickPose, UpdateRate,
    rate_of,
};
use crate::extract::{Model, add_extract_systems};
use crate::physics::TickInput;

/// The slope, in degrees.
const SLOPE: f32 = 25.0;
/// Steps of 1/240 s per tick.
const TICK_STEPS: u32 = 4;
/// The ticks before anyone is hostile, in which only the camera decides how often the
/// fencers' poses are evaluated.
const CALM: usize = 60;
/// The test skeleton's pelvis height in the bind pose.
const PELVIS: f32 = 0.848;

const FENCING: &str = r#"
[[attack]]
id = "fence"
cue = "fence"
hit_mode = "swept"
range = [0.0, 0.8]
input = "primary"

[[item]]
id = "blade"
name = "Blade"
mesh = "items/blade"
slots = ["weapon"]
attacks = ["fence"]
hit_shape = { shape = "capsule", size = [0.02, 1.0], offset = [0.0, 0.9, 0.0] }

[[combat_style]]
id = "fencing"
preferred_distance = 1.5
aggression = 0.8
reaction_time = 0.5
memory_time = 10.0
search_time = 10.0

[[character]]
id = "fencer"
name = "Fencer"
body = "bodies/dummy"
combat_style = "fencing"
"#;

/// The ground's height at `x`: the slope rises toward +X through the origin.
fn ground(x: f32) -> f32 {
    x * SLOPE.to_radians().tan()
}

/// The slope, 60 m on a side, as one tilted box whose top face passes through the origin.
fn slope(w: &mut PhysicsWorld) {
    let a = SLOPE.to_radians();
    let desc = BodyDesc::new(
        BodyKind::Static,
        Pose {
            position: Vec3::new(0.0, -0.5 / a.cos(), 0.0),
            rotation: Quat::from_rotation_z(a),
        },
        Shape::Box {
            half_extents: Vec3::new(30.0, 0.5, 30.0),
        },
        BodyLayer::WORLD,
        Owner::Scenery {
            area: Arc::from("test"),
            item: 0,
            asset: AssetId::of("slope.glb"),
        },
    );
    w.add_body(desc).unwrap();
}

fn event(name: &str, time: f32) -> ClipEvent {
    ClipEvent {
        name: name.into(),
        time,
    }
}

fn smooth(u: f32) -> f32 {
    u * u * (3.0 - 2.0 * u)
}

/// The fencers' clip set on the 1.6 m test skeleton: `idle`; `walk` at 1.4 m/s with a foot
/// event each step; and `fence`, 0.5 s, in which the spine turns from 0.9 rad to the left to
/// 0.9 rad to the right while root motion lunges 0.3 m forward, its hit window from 0.1 to
/// 0.35 s. The blade lies along the hand socket's +Y, which points forward, so its tip passes
/// 1.4 m in front of the spine; foot placement and look-at adjust the pose.
fn fencing() -> ClipSet {
    let still =
        |name: &str, length: f32| clip(name, length, &["pelvis"], |_, _| (Quat::IDENTITY, None));
    let mut walk = CueClip::looping(still("walk", 1.0));
    walk.speed = Some(1.4);
    walk.events = vec![event("foot_left", 0.25), event("foot_right", 0.75)];
    let swing = clip("fence", 0.5, &["pelvis", "spine"], |bone, u| match bone {
        "spine" => (Quat::from_rotation_y(0.9 - 1.8 * smooth(u)), None),
        _ => (
            Quat::IDENTITY,
            Some(Vec3::new(0.0, PELVIS, -0.3 * smooth(u))),
        ),
    });
    let mut fence = CueClip::once(swing);
    fence.root_motion = true;
    fence.events = vec![event("hit_start", 0.1), event("hit_end", 0.35)];
    let socket = |name: &str, bone: &str, rotation: Quat| Socket {
        name: name.to_owned(),
        bone: bone.to_owned(),
        translation: Vec3::ZERO,
        rotation,
    };
    ClipSet::new("fencer", "humanoid.glb")
        .with("idle", CueClip::looping(still("idle", 1.0)))
        .with("walk", walk)
        .with("fence", fence)
        .with_feet("pelvis", &["foot_l", "foot_r"])
        .with_look_at(&[("spine", 0.3), ("head", 0.7)])
        .with_socket(socket("hand", "hand_r", Quat::from_rotation_x(-FRAC_PI_2)))
        .with_socket(socket("hip", "pelvis", Quat::IDENTITY))
}

/// A fencer of the yard: its ID, where it stands on the slope as (x, z), and its facing in
/// radians from -Z, counterclockwise seen from above.
type Spot = (&'static str, f32, f32, f32);

/// A scripted fight.
struct Script {
    /// The fencers who fight: each other in a duel, otherwise the player.
    fencers: &'static [Spot],
    duel: bool,
    /// Fencers who stand by, hostile to no one.
    bystanders: &'static [Spot],
    camera: Camera,
    /// Frames of so many steps of 1/240 s, in turn; each frame runs the ticks its time adds up
    /// to, then render-extract and the frame's preparation, which reports what it drew.
    frames: &'static [u32],
    ticks: usize,
}

/// What a scripted fight showed, with ticks counted from its start.
struct Fought {
    /// The hit events, with their ticks.
    hits: Vec<(u64, HitEvent)>,
    /// The fencers' clip events, with their ticks and the fencer's index.
    clips: Vec<(u64, usize, Arc<str>)>,
    /// Each fencer's position in every tick.
    paths: Vec<Vec<Vec3>>,
    /// The fencers' pose update rates in the calm ticks; `None` before an animator's first
    /// pose.
    calm: Vec<Option<UpdateRate>>,
    /// The bystanders' pose update rates in the last tick.
    standing_by: Vec<Option<UpdateRate>>,
    /// The lowest the fencers' pelvises sat after the calm ticks, from their tick poses.
    lowest_pelvis: f32,
}

/// A camera at `position` looking along `yaw` radians from -Z.
fn camera(position: Vec3, yaw: f32) -> Camera {
    Camera {
        position,
        rotation: Quat::from_rotation_y(yaw),
        ..Camera::default()
    }
}

/// Places a character of the yard on the slope at `x`, `z`, facing `yaw`, and gives it the
/// fencers' animator, skeleton, and drawn model, which casts no shadow, so a camera turned
/// away from it draws it in no view.
fn dress(
    a: &mut Arena,
    e: Entity,
    (x, z, yaw): (f32, f32, f32),
    mesh: mudwright_render::MeshHandle,
) {
    *a.s.f.world.get_mut::<Transform>(e).unwrap() =
        Transform::from_translation(Vec3::new(x, ground(x), z));
    face(a, e, yaw);
    let w = &mut a.s.f.world;
    w.insert(e, Animator::new("fencer"));
    w.insert(e, AnimatedSkeleton(humanoid("humanoid.glb", 1.6)));
    w.insert(
        e,
        Model {
            skinned: true,
            casts_shadows: false,
            ..Model::new(mesh)
        },
    );
}

/// Runs `script`: the yard on the slope, the player at the origin wielding a blade, each fencer
/// with one equipped; after the calm ticks, the fencers become hostile, and outside a duel the
/// player presses attack every 75 ticks.
fn fight(script: &Script) -> Fought {
    let (registry, attack_actions) = actions();
    let entities: Vec<String> = script
        .fencers
        .iter()
        .chain(script.bystanders)
        .map(|&(id, x, z, _)| {
            format!(
                "{{ id = \"{id}\", position = [{x}, {}, {z}], defines = \"fencer\" }}",
                ground(x)
            )
        })
        .collect();
    let mut a = arena_drawn(FENCING, &entities, slope, move |_, b| {
        add_transform_propagation(b);
        add_extract_systems(b);
        register_player_attack(b, attack_actions);
    });
    navmesh(&mut a);
    a.s.f
        .world
        .resource_mut::<Animation>()
        .insert_clip_set(fencing());
    let mesh = {
        let mut scene = a.s.f.world.resource_mut::<Scene>();
        scene.rendered = true;
        scene.camera = script.camera;
        scene.add_mesh(MeshInfo {
            bounds: Sphere {
                center: Vec3::Y,
                radius: 1.0,
            },
            levels: 1,
            parts: 1,
            uv_density: 1.0,
        })
    };
    let player = a.player;
    dress(&mut a, player, (0.0, 0.0, 0.0), mesh);
    a.wield("blade");
    let mut fencers = Vec::new();
    for &(id, x, z, yaw) in script.fencers.iter().chain(script.bystanders) {
        let e = a.dummy(id);
        dress(&mut a, e, (x, z, yaw), mesh);
        a.equip_on(a.id(e), "blade", "weapon");
        fencers.push(e);
    }
    let bystanders = fencers.split_off(script.fencers.len());
    let ids: Vec<u64> = fencers.iter().map(|&e| a.id(e)).collect();
    let duel = script.duel;
    let rest = InputSnapshot::at_rest(&registry);
    a.s.f.world.resource_mut::<Recorded>().0.clear();
    a.s.f.world.resource_mut::<Clips>().0.clear();
    let base = a.s.f.world.tick();
    let mut fought = Fought {
        hits: Vec::new(),
        clips: Vec::new(),
        paths: vec![Vec::new(); fencers.len()],
        calm: Vec::new(),
        standing_by: Vec::new(),
        lowest_pelvis: f32::INFINITY,
    };
    let (mut t, mut carry) = (0, 0);
    for k in 0.. {
        let steps = script.frames[k % script.frames.len()];
        carry += steps;
        while carry >= TICK_STEPS && t < script.ticks {
            carry -= TICK_STEPS;
            if t == CALM {
                let ids = ids.clone();
                hostility(&mut a, move |from, to| {
                    ids.contains(&from)
                        && if duel {
                            ids.contains(&to)
                        } else {
                            to == PLAYER
                        }
                });
            }
            let press = !duel && t >= CALM && (t - CALM) % 75 == 30;
            let mut input = rest.clone();
            input.set(attack_actions.attack, button(press, false));
            a.s.f.world.insert_resource(TickInput(input));
            a.s.tick();
            for (i, &e) in fencers.iter().enumerate() {
                fought.paths[i].push(a.feet(e));
                if t < CALM {
                    fought.calm.push(rate_of(&a.s.f.world, e));
                } else if let Some(pose) = a.s.f.world.get::<TickPose>(e) {
                    let pelvis = pose.0.current[0].translation.y;
                    fought.lowest_pelvis = fought.lowest_pelvis.min(pelvis);
                }
            }
            t += 1;
        }
        if t == script.ticks {
            break;
        }
        let mut scene = a.s.f.world.resource_mut::<Scene>();
        scene.interpolation = carry as f32 / TICK_STEPS as f32;
        drop(scene);
        a.s.frame(steps as f32 / 240.0);
        a.s.f
            .world
            .resource_mut::<Scene>()
            .prepare(16.0 / 9.0, &GraphicsSettings::default());
    }
    let world = &a.s.f.world;
    fought.hits = world
        .resource::<Recorded>()
        .0
        .iter()
        .map(|(tick, h)| (tick - base, h.clone()))
        .collect();
    fought.clips = world
        .resource::<Clips>()
        .0
        .iter()
        .filter_map(|(tick, c)| {
            let i = fencers.iter().position(|&e| e == c.entity)?;
            Some((tick - base, i, Arc::clone(&c.event)))
        })
        .collect();
    fought.standing_by = bystanders.iter().map(|&e| rate_of(world, e)).collect();
    fought
}

/// The hits on entities, as (attacker, target).
fn pairs(hits: &[(u64, HitEvent)]) -> Vec<(u64, u64)> {
    hits.iter()
        .filter_map(|(_, h)| match h.target {
            HitTarget::Entity(id) => Some((h.attacker, id)),
            _ => None,
        })
        .collect()
}

/// Two fencers facing each other along the slope, so each stands with one foot downhill.
const DUELISTS: &[Spot] = &[("a", 0.0, -6.7, PI), ("b", 0.0, -5.3, 0.0)];

// req: ENG-CMB-007
#[test]
fn a_duel_of_swept_blades_on_a_25_degree_slope_hits_the_same_with_the_camera_5_m_or_60_m_off() {
    // The camera looks uphill at the duel, 5 m or 60 m from it.
    let run = |distance: f32| {
        fight(&Script {
            fencers: DUELISTS,
            duel: true,
            bystanders: &[],
            camera: camera(Vec3::new(-distance, 0.5, -6.0), -FRAC_PI_2),
            frames: &[TICK_STEPS],
            ticks: 600,
        })
    };
    let near = run(5.0);
    let far = run(60.0);
    // Before the duel, the camera decides their poses: evaluated every tick with foot
    // placement 5 m off, and every 4th tick without it 60 m off, after a first tick or few
    // with no pose yet.
    assert_eq!(near.calm.len(), 2 * CALM);
    assert!(near.calm.iter().all(|&r| r == Some(UpdateRate::EveryTick)));
    let evaluated = far.calm.iter().skip_while(|r| r.is_none());
    assert!(evaluated.clone().count() > CALM, "{:?}", far.calm);
    assert!(evaluated.clone().all(|&r| r == Some(UpdateRate::Every(4))));
    // In the duel, foot placement lowers their pelvises on the slope, and so their blades.
    assert!(near.lowest_pelvis < PELVIS - 0.03, "{}", near.lowest_pelvis);
    let hit = pairs(&near.hits);
    assert!(hit.len() >= 4, "{:?}", near.hits);
    for attacker in [hit[0].0, hit[0].1] {
        assert!(hit.iter().any(|&(from, _)| from == attacker), "{hit:?}");
    }
    assert_eq!(near.hits.len(), far.hits.len());
    for ((tn, n), (tf, f)) in near.hits.iter().zip(&far.hits) {
        assert_eq!(tn, tf, "{n:?} against {f:?}");
        assert_eq!(
            (n.attacker, &n.target, &n.attack, n.weapon, &n.body_part),
            (f.attacker, &f.target, &f.attack, f.weapon, &f.body_part)
        );
        assert!(
            n.point.distance(f.point) < 1.0e-3,
            "tick {tn}: {} against {}",
            n.point,
            f.point
        );
    }
}

/// A fencer 1.5 m in front of the player, facing it.
const OPPONENT: &[Spot] = &[("f", 0.0, -1.5, PI)];

/// The persistent ID of the yard's entity `id`.
fn yard_id(id: &str) -> u64 {
    crate::ids::placed_id("yard", id)
}

// req: ENG-ANIM-014
#[test]
fn a_600_tick_fight_with_the_player_sends_the_same_clip_events_and_moves_the_same_3_m_or_60_m_off()
{
    // The camera looks at the fencer from 3 m, or stands 60 m off, turned away from it.
    let run = |camera: Camera| {
        fight(&Script {
            fencers: OPPONENT,
            duel: false,
            bystanders: &[],
            camera,
            frames: &[TICK_STEPS],
            ticks: 600,
        })
    };
    let near = run(camera(Vec3::new(-3.0, 0.5, -1.5), -FRAC_PI_2));
    let far = run(camera(Vec3::new(-60.0, 0.5, -1.5), FRAC_PI_2));
    // Before the fight, its pose is evaluated every tick 3 m off, and not at all 60 m off,
    // where it has sent no pose yet.
    assert_eq!(far.calm.len(), CALM);
    assert!(near.calm.iter().all(|&r| r == Some(UpdateRate::EveryTick)));
    assert!(far.calm.iter().all(Option::is_none), "{:?}", far.calm);
    // It swings at the player, and the player's scripted swings hit it.
    let swings = near.clips.iter().filter(|(.., e)| &**e == "hit_start");
    assert!(swings.count() >= 3, "{:?}", near.clips);
    let hit = pairs(&near.hits);
    let f = yard_id("f");
    assert!(
        hit.contains(&(f, PLAYER)) && hit.contains(&(PLAYER, f)),
        "{hit:?}"
    );
    assert_eq!(near.clips, far.clips);
    for (t, (n, f)) in near.paths[0].iter().zip(&far.paths[0]).enumerate() {
        assert!(n.distance(*f) < 1.0e-4, "tick {t}: {n} against {f}");
    }
    // Its lunges moved it by root motion.
    let start = near.paths[0][0];
    let farthest = near.paths[0]
        .iter()
        .map(|p| p.distance(start))
        .fold(0.0, f32::max);
    assert!(farthest > 0.1, "{farthest}");
}

/// Four fencers around the player, each facing it.
const RING: &[Spot] = &[
    ("n", 0.0, -1.5, PI),
    ("s", 0.0, 1.5, 0.0),
    ("e", 1.5, 0.0, FRAC_PI_2),
    ("w", -1.5, 0.0, -FRAC_PI_2),
];

// req: ENG-CMB-069
#[test]
fn a_fight_sends_identical_hit_events_in_the_same_ticks_at_30_fps_60_fps_and_uncapped() {
    // The camera looks uphill at the fight from 8 m, and at a bystander 27 m off, whose pose
    // is evaluated every 2nd tick by what the frames report.
    let run = |frames: &'static [u32]| {
        fight(&Script {
            fencers: RING,
            duel: false,
            bystanders: &[("by", 18.0, 6.0, 0.0)],
            camera: camera(Vec3::new(-8.0, 1.0, 0.0), -FRAC_PI_2),
            frames,
            ticks: 3600,
        })
    };
    // 30 fps: two ticks a frame. 60 fps: one. Uncapped: frames of 240, 120, and 80 fps.
    let capped_30 = run(&[8]);
    let capped_60 = run(&[TICK_STEPS]);
    let uncapped = run(&[1, 2, 1, 3, 1, 1, 2]);
    let hit = pairs(&capped_60.hits);
    assert!(hit.len() >= 30, "{}", hit.len());
    for id in ["n", "s", "e", "w"] {
        assert!(hit.contains(&(yard_id(id), PLAYER)), "{id}: {hit:?}");
    }
    assert!(hit.iter().any(|&(from, _)| from == PLAYER));
    for (run, what) in [
        (&capped_30, "30 fps"),
        (&capped_60, "60 fps"),
        (&uncapped, "uncapped"),
    ] {
        assert_eq!(run.standing_by, [Some(UpdateRate::Every(2))], "{what}");
    }
    assert!(capped_30.hits == capped_60.hits, "30 fps");
    assert!(uncapped.hits == capped_60.hits, "uncapped");
}
