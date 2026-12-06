//! Visual effects from content: clip events bound in a clip set, the looping effects an entity
//! entry lists at spawn and after a load, no effect state in saves, and hot reload restarting
//! running instances (ENG-ANIM, Visual effects; Streaming, hot reload, and failures).

use std::f32::consts::TAU;
use std::sync::Arc;

use mudwright_core::math::{Quat, Vec3, Vec4};
use mudwright_ecs::{Entity, Phase, World, WorldTransform, add_transform_propagation};
use mudwright_physics::{Layers, PhysicsWorld};
use mudwright_render::{GraphicsSettings, Prepared, Scene, Skeleton, Socket, bone_globals};

use super::system_tests::{SKIN, TICK, clip, floor};
use super::tests::humanoid;
use super::*;
use crate::extract::affine;
use crate::ids::placed_id;
use crate::inventory::Dest;
use crate::npc::tests::Sim;
use crate::physics::register_physics;
use crate::state::{capture, decode_body, encode_body, install, schema_of};
use crate::stream::Resolved;
use crate::testkit::place;

const DUST: Vec4 = Vec4::new(0.5, 0.4, 0.3, 1.0);
const FIRE: Vec4 = Vec4::new(1.0, 0.0, 0.0, 1.0);
const SPARK: Vec4 = Vec4::new(1.0, 1.0, 0.0, 1.0);
const BLUE: Vec4 = Vec4::new(0.0, 0.0, 1.0, 1.0);

/// The positions drawn this frame in a color.
fn drawn(p: &Prepared, color: Vec4) -> Vec<Vec3> {
    p.particles
        .iter()
        .flat_map(|b| &b.particles)
        .filter(|q| q.color == color)
        .map(|q| q.position)
        .collect()
}

/// One frame of a tick's length: what it submitted to render.
fn frame(s: &mut Sim) -> Prepared {
    s.frame(TICK);
    s.f.world
        .resource_mut::<Scene>()
        .prepare(1.0, &GraphicsSettings::default())
}

fn live(s: &Sim, id: u64) -> Entity {
    match s.f.streaming.resolve(id) {
        Resolved::Live(e) => e,
        other => panic!("{id:#x}: {other:?}"),
    }
}

/// A dust puff of one still particle that lasts a thousandth of a second, so each frame draws
/// only the puffs that started in it, and a humanoid clip set whose walk sends `foot_left` a
/// quarter into its cycle and `foot_right` three quarters in, binding `foot_left` to the dust
/// at the left foot's socket.
const STEPS: &str = r#"[[visual_effect]]
id = "dust"

[[visual_effect.emitters]]
burst = 1
lifetime = 0.001
color = [[0.5, 0.4, 0.3, 1]]

[[clip_set]]
id = "humanoid"
mesh = "humanoid.glb"
effects = [{ event = "foot_left", effect = "dust", socket = "foot_l" }]
cues = { idle = { clip = "anims.glb#idle" }, walk = { clip = "anims.glb#walk", events = [{ name = "foot_left", time = 0.25 }, { name = "foot_right", time = 0.75 }] } }

"#;

/// The clip events playback sent in the last tick.
#[derive(Default)]
struct Sent(Vec<Arc<str>>);

/// The test skeleton with the left foot's socket, from a node `socket_foot_l` under the
/// foot.
fn footed() -> Skeleton {
    let socket = Socket {
        name: "foot_l".to_owned(),
        bone: "foot_l".to_owned(),
        translation: Vec3::new(0.0, -0.04, 0.06),
        rotation: Quat::IDENTITY,
    };
    Skeleton {
        sockets: Arc::from([socket]),
        ..humanoid("humanoid.glb", 1.6)
    }
}

/// Where the carrier's socket `name` is in the world in its current tick pose, computed from
/// all of its skeleton's bones.
pub(super) fn socket_at(world: &World, carrier: Entity, name: &str) -> Vec3 {
    let skeleton = &world.get::<AnimatedSkeleton>(carrier).unwrap().0;
    let pose = world.get::<TickPose>(carrier).unwrap().0.current.clone();
    let socket = skeleton.sockets.iter().find(|s| s.name == name).unwrap();
    let bone = skeleton
        .bones
        .iter()
        .position(|b| b.name == socket.bone)
        .unwrap();
    let local = bone_globals(&skeleton.bones, &pose)[bone].transform_point3(socket.translation);
    let carrier = world.get::<WorldTransform>(carrier).unwrap().get();
    affine(&carrier).transform_point3(local)
}

// req: ENG-ANIM-015
#[test]
fn each_foot_left_event_starts_one_dust_puff_at_the_left_foot_socket_in_its_first_frame() {
    let content = format!(
        "{STEPS}{}",
        place("yard", 0.0, "load_distance = 50\n", "", "tex/other")
    );
    let mut s = Sim::with(&content, |w, b| {
        let mut p = PhysicsWorld::new(Layers::new(), TICK);
        floor(&mut p);
        register_physics(w, b, p);
        register_animation(w, b);
        add_transform_propagation(b);
        register_visual_effects(w, b);
        w.insert_resource(Sent::default());
        b.add(Phase::PostTick, "record_clip_events", |world, cx| {
            let sent: Vec<Arc<str>> = cx
                .read_events::<ClipEventSent>(world)
                .iter()
                .map(|e| Arc::clone(&e.event))
                .collect();
            world.resource_mut::<Sent>().0 = sent;
        });
    });
    s.f.update(0.0);
    s.f.settle();
    // The clip set as content gives it, its left thigh swinging through the walk.
    let idle = clip("idle", 1.0, &["pelvis"], |_, _| (Quat::IDENTITY, None));
    let walk = clip("walk", 1.0, &["pelvis", "thigh_l"], |bone, u| match bone {
        "pelvis" => (Quat::IDENTITY, Some(Vec3::new(0.0, 0.848, 0.0))),
        _ => (Quat::from_rotation_x(0.6 * (u * TAU).sin()), None),
    });
    let def = s.f.streaming.definitions().clip_set("humanoid").unwrap();
    let set = def.clip_set(&mut |path| match path {
        "anims.glb#walk" => Arc::clone(&walk),
        _ => Arc::clone(&idle),
    });
    s.f.world.resource_mut::<Animation>().insert_clip_set(set);
    let p = s.player(Vec3::new(0.0, SKIN, 0.0));
    s.f.world.insert(p, Animator::new("humanoid"));
    s.f.world.insert(p, AnimatedSkeleton(footed()));
    s.f.world.resource_mut::<Scene>().interpolation = 1.0;

    let mut puffs = 0;
    for tick in 0..300 {
        s.f.world
            .get_mut::<Animator>(p)
            .unwrap()
            .request(Layer::Base, Request::cue("walk", Priority::HIGH));
        s.f.world.copy_previous_transforms();
        s.tick();
        let dust = drawn(&frame(&mut s), DUST);
        let steps = s.f.world.resource::<Sent>().0.clone();
        let left = steps.iter().filter(|e| &***e == "foot_left").count();
        assert_eq!(dust.len(), left, "tick {tick}: events {steps:?}");
        let want = socket_at(&s.f.world, p, "foot_l");
        for at in dust {
            assert!(
                at.distance(want) < 0.01,
                "tick {tick}: the puff at {at}, the socket at {want}"
            );
            let origin =
                s.f.world
                    .get::<WorldTransform>(p)
                    .unwrap()
                    .get()
                    .translation;
            assert!(
                at.distance(origin) > 0.1,
                "tick {tick}: at the entity's origin"
            );
        }
        puffs += left;
    }
    assert!(puffs >= 4, "{puffs} puffs in 5 s of walking");
}

/// A torch item whose entry lists a looping fire, which bursts 5 particles at its start, and a
/// one-shot burst of sparks that live for 30 s.
const TORCH: &str = r#"[[visual_effect]]
id = "torch_fire"
looping = true

[[visual_effect.emitters]]
burst = 5
rate = 30
lifetime = 1
speed = 0.5
color = [[1, 0, 0, 1]]

[[visual_effect]]
id = "sparks"

[[visual_effect.emitters]]
burst = 4
lifetime = 30
speed = 2
spread = 40
color = [[1, 1, 0, 1]]

[[item]]
id = "torch"
name = "Torch"
mesh = "items/torch"
visual_effects = [{ effect = "torch_fire" }]

"#;

fn torch_content() -> String {
    format!(
        "{TORCH}{}",
        place(
            "yard",
            0.0,
            "load_distance = 50\n",
            "{ id = \"torch\", position = [2, 1, 0], defines = \"torch\" }",
            "tex/other",
        )
    )
}

/// A world with visual effects and its content's areas loaded.
fn effects_world(content: &str) -> Sim {
    let mut s = Sim::with(content, |w, b| {
        add_transform_propagation(b);
        register_visual_effects(w, b);
    });
    s.f.update(0.0);
    s.f.settle();
    s
}

/// A save of `s` read back into a new world of `content`, its area loaded.
fn loaded(s: &Sim, content: &str) -> (Sim, Vec<u8>) {
    let schema = schema_of(&s.f.world);
    let state = capture(&s.f.world, &s.f.streaming, "vale", 0);
    let bytes = encode_body(&state, &schema).unwrap();
    let decoded = decode_body(&bytes, &schema).unwrap();
    let mut l = Sim::with(content, |w, b| {
        add_transform_propagation(b);
        register_visual_effects(w, b);
    });
    let table = l.f.tables["vale"].clone();
    let warnings = install(&decoded, &mut l.f.world, &mut l.f.streaming, &table);
    assert!(warnings.is_empty(), "{warnings:?}");
    l.f.update(0.0);
    l.f.settle();
    (l, bytes)
}

// req: ENG-ANIM-024
#[test]
fn a_torch_shows_its_fire_in_the_first_frame_after_its_area_spawns_and_after_a_load() {
    let content = torch_content();
    let mut s = effects_world(&content);
    let torch = live(&s, placed_id("yard", "torch"));
    let fire = drawn(&frame(&mut s), FIRE);
    assert_eq!(fire.len(), 5, "{fire:?}");
    assert!(
        fire.iter()
            .all(|p| p.distance(Vec3::new(2.0, 1.0, 0.0)) < 0.1)
    );
    assert_eq!(
        s.f.world.resource::<VisualEffects>().playing_on(torch),
        ["torch_fire"]
    );
    // More frames and a second content pass over the entity don't start it again.
    for _ in 0..30 {
        frame(&mut s);
    }
    s.f.update(0.0);
    s.f.settle();
    frame(&mut s);
    assert_eq!(
        s.f.world.resource::<VisualEffects>().playing_on(torch),
        ["torch_fire"]
    );

    let (mut l, _) = loaded(&s, &content);
    let torch = live(&l, placed_id("yard", "torch"));
    let fire = drawn(&frame(&mut l), FIRE);
    assert_eq!(fire.len(), 5, "{fire:?}");
    assert_eq!(
        l.f.world.resource::<VisualEffects>().playing_on(torch),
        ["torch_fire"]
    );
}

// req: ENG-ANIM-024
#[test]
fn a_carried_torch_burns_only_once_it_lies_in_the_world_again() {
    let content = torch_content();
    let mut s = effects_world(&content);
    let player = s.player(Vec3::new(10.0, 0.0, 0.0));
    s.f.world.insert(player, crate::items::Carrier {});
    let mut next = 1_000_000;
    let mut ids = || {
        next += 1;
        next
    };
    let given =
        s.f.streaming
            .give(&mut s.f.world, &mut ids, 1, "torch", 1)
            .unwrap()[0];
    let carried = live(&s, given);
    let placed = live(&s, placed_id("yard", "torch"));
    let p = frame(&mut s);
    let fx = s.f.world.resource::<VisualEffects>();
    assert_eq!(fx.playing_on(carried), ["torch_fire"]);
    assert_eq!(fx.playing_on(placed), ["torch_fire"]);
    drop(fx);
    // Only the placed torch's fire: none at the player, who carries the other.
    let fire = drawn(&p, FIRE);
    assert_eq!(fire.len(), 5, "{fire:?}");
    assert!(
        fire.iter()
            .all(|f| f.distance(Vec3::new(2.0, 1.0, 0.0)) < 0.1)
    );
    // Dropped in front of the player, it burns there.
    let dropped =
        s.f.streaming
            .transfer(&mut s.f.world, &mut ids, given, Dest::Drop, 1)
            .unwrap()
            .unwrap();
    let e = live(&s, dropped);
    frame(&mut s);
    let at =
        s.f.world
            .get::<WorldTransform>(e)
            .unwrap()
            .get()
            .translation;
    let fire = drawn(&frame(&mut s), FIRE);
    assert!(
        fire.iter().any(|f| f.distance(at) < 0.1),
        "no fire at {at}: {fire:?}"
    );
    assert!(
        fire.iter()
            .all(|f| f.distance(Vec3::new(10.0, 0.0, 0.0)) > 0.1)
    );
}

// req: ENG-ANIM-016
#[test]
fn a_save_with_a_burning_torch_and_30_sparks_in_flight_holds_no_effect_state() {
    let content = torch_content();
    let mut s = effects_world(&content);
    let sparks =
        s.f.streaming
            .definitions()
            .visual_effect("sparks")
            .cloned()
            .unwrap();
    for k in 0..30 {
        let place = EffectPlace::Point {
            position: Vec3::new(2.0, 1.0, k as f32 * 0.1),
            rotation: Quat::IDENTITY,
        };
        s.f.world
            .resource_mut::<VisualEffects>()
            .play("sparks", Arc::clone(&sparks), place);
    }
    for _ in 0..19 {
        frame(&mut s);
    }
    assert_eq!(drawn(&frame(&mut s), SPARK).len(), 120);
    assert_eq!(s.f.world.resource::<VisualEffects>().playing(), 31);

    let schema = schema_of(&s.f.world);
    assert!(
        schema
            .iter()
            .all(|e| !e.name.contains("visual") && e.name != "entity_effects"),
        "{:?}",
        schema.iter().map(|e| &e.name).collect::<Vec<_>>()
    );
    let (mut l, bytes) = loaded(&s, &content);
    for name in [&b"sparks"[..], b"torch_fire", b"particle"] {
        assert!(
            !bytes.windows(name.len()).any(|w| w == name),
            "the save names `{}`",
            String::from_utf8_lossy(name)
        );
    }
    // After the load: the torch's fire again, and no sparks.
    let p = frame(&mut l);
    let torch = live(&l, placed_id("yard", "torch"));
    let fx = l.f.world.resource::<VisualEffects>();
    assert_eq!(fx.playing(), 1);
    assert_eq!(fx.playing_on(torch), ["torch_fire"]);
    drop(fx);
    assert!(drawn(&p, SPARK).is_empty());
    assert_eq!(drawn(&p, FIRE).len(), 5);
}

/// A campfire item whose looping fire bursts 20 particles and spawns 30 a second, in `color`.
fn campfire(color: &str) -> String {
    format!(
        "[[visual_effect]]\nid = \"campfire\"\nlooping = true\n\n[[visual_effect.emitters]]\nburst = 20\nrate = 30\nlifetime = 2\nspeed = 0.3\ncolor = [{color}]\n\n[[item]]\nid = \"fire\"\nname = \"Campfire\"\nmesh = \"items/campfire\"\nvisual_effects = [{{ effect = \"campfire\" }}]\n\n{}",
        place(
            "yard",
            0.0,
            "load_distance = 50\n",
            "{ id = \"fire\", position = [3, 0, 0], defines = \"fire\" }",
            "tex/other",
        )
    )
}

// req: ENG-ANIM-039
#[test]
fn a_changed_campfire_restarts_its_instance_from_no_particles_in_the_new_color() {
    let red = campfire("[1, 0, 0, 1]");
    let mut s = effects_world(&red);
    let fire = live(&s, placed_id("yard", "fire"));
    let count = |s: &mut Sim, frames: usize| {
        let mut p = frame(s);
        for _ in 1..frames {
            p = frame(s);
        }
        (drawn(&p, FIRE).len(), drawn(&p, BLUE).len())
    };
    let (before, _) = count(&mut s, 60);
    assert!(before > 20, "{before}");

    // The hot-reloaded definitions apply between frames, as the reload job delivers them.
    s.reload(&campfire("[0, 0, 1, 1]"));
    assert_eq!(count(&mut s, 1), (0, 20), "the burst again, and no red");
    assert_eq!(count(&mut s, 59), (0, before), "counted again from zero");
    assert_eq!(
        s.f.world.resource::<VisualEffects>().playing_on(fire),
        ["campfire"]
    );
}
