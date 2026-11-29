//! Worn items: equipped items at their stowed and wielded sockets in every tick, the wield
//! mark through equipping, effects, saves, and loads, and attached items between ticks.

use std::f32::consts::TAU;
use std::sync::Arc;

use mudwright_content::RunValue;
use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{Entity, PreviousTransform, Transform, World, WorldTransform};
use mudwright_physics::{Layers, PhysicsWorld};
use mudwright_render::{Bone, Skeleton, Socket, bone_globals};

use super::system_tests::{SKIN, TICK, clip, floor};
use super::tests::humanoid;
use super::*;
use crate::access::lend;
use crate::effects::{Effect, apply_ui};
use crate::extract::{affine, interpolate};
use crate::items::Carrier;
use crate::npc::tests::Sim;
use crate::physics::register_physics;
use crate::state::{capture, decode_body, encode_body, install, schema_of};
use crate::stream::Resolved;
use crate::testkit::{logs, place};

const SLOTS: &str = r#"[[slot]]
id = "weapon"
name = "Weapon"
stowed_socket = "hip"
wielded_socket = "hand"

[[slot]]
id = "light"
name = "Light"
stowed_socket = "belt"
wielded_socket = "hand"

[[slot]]
id = "torso"
name = "Torso"

"#;

const ITEMS: &str = r#"[[item]]
id = "sword"
name = "Sword"
mesh = "items/sword"
slots = ["weapon"]

[[item]]
id = "torch"
name = "Torch"
mesh = "items/torch"
slots = ["light"]

[[item]]
id = "armor"
name = "Armor"
mesh = "items/armor"
slots = ["torso"]

"#;

fn content(slots: &str, items: &str) -> String {
    format!(
        "{slots}{items}{}",
        place(
            "yard",
            0.0,
            "load_distance = 50\n",
            "{ id = \"post\", position = [5, 0, 0] }",
            "tex/other",
        )
    )
}

/// The player's persistent ID.
const PLAYER: u64 = 1;

/// The sockets of the test skeleton: the hip and belt on the pelvis, the hand on the right
/// hand, each with an offset that turns.
fn sockets() -> Vec<Socket> {
    let socket = |name: &str, bone: &str, at: [f32; 3], turn: f32| Socket {
        name: name.to_owned(),
        bone: bone.to_owned(),
        translation: Vec3::from(at),
        rotation: Quat::from_rotation_z(turn),
    };
    vec![
        socket("hip", "pelvis", [0.18, -0.05, 0.05], 0.3),
        socket("belt", "pelvis", [-0.18, 0.0, 0.08], -0.2),
        socket("hand", "hand_r", [-0.08, 0.0, 0.0], 1.2),
    ]
}

fn skeleton() -> Skeleton {
    Skeleton {
        sockets: sockets().into(),
        ..humanoid("humanoid.glb", 1.6)
    }
}

/// `idle`, and `walk`: a looping 1 s cycle whose pelvis sways and bobs and whose right arm
/// swings.
fn set() -> ClipSet {
    let idle = clip("idle", 1.0, &["pelvis"], |_, _| (Quat::IDENTITY, None));
    let walk = clip("walk", 1.0, &["pelvis", "arm_r"], |bone, u| {
        let s = (u * TAU).sin();
        match bone {
            "pelvis" => (
                Quat::from_rotation_y(0.2 * s),
                Some(Vec3::new(0.0, 0.848 + 0.03 * (2.0 * u * TAU).sin(), 0.0)),
            ),
            _ => (Quat::from_rotation_x(0.6 * s), None),
        }
    });
    ClipSet::new("humanoid", "humanoid.glb")
        .with("idle", CueClip::looping(idle))
        .with("walk", CueClip::looping(walk))
}

/// A world with physics over a floor, animation, and transform propagation, its content
/// loaded, and the player at the origin: a carrier playing [`set`] on [`skeleton`].
fn world(content: &str) -> (Sim, Entity) {
    let mut s = Sim::with(content, |w, b| {
        let mut p = PhysicsWorld::new(Layers::new(), TICK);
        floor(&mut p);
        register_physics(w, b, p);
        register_animation(w, b);
        mudwright_ecs::add_transform_propagation(b);
    });
    s.f.update(0.0);
    s.f.settle();
    let p = s.player(Vec3::new(0.0, SKIN, 0.0));
    animate(&mut s.f.world, p);
    s.f.streaming.set_counter(1_000_000);
    (s, p)
}

/// Gives the player its carrier component, animator, and skeleton, and the world the clip set.
fn animate(world: &mut World, p: Entity) {
    world.insert(p, Carrier {});
    world.insert(p, Animator::new("humanoid"));
    world.insert(p, AnimatedSkeleton(skeleton()));
    world.resource_mut::<Animation>().insert_clip_set(set());
}

/// Gives the player one of an item entry, with an ID from `next` up.
fn give(s: &mut Sim, item: &str, next: u64) -> u64 {
    let mut id = next;
    let mut ids = || {
        id += 1;
        id
    };
    s.f.streaming
        .give(&mut s.f.world, &mut ids, PLAYER, item, 1)
        .unwrap()[0]
}

/// One tick with the previous transforms copied first, the player walking.
fn walk(s: &mut Sim, p: Entity) {
    s.f.world
        .get_mut::<Animator>(p)
        .unwrap()
        .request(Layer::Base, Request::cue("walk", Priority::HIGH));
    s.f.world.copy_previous_transforms();
    s.tick();
}

fn live(s: &Sim, id: u64) -> Entity {
    match s.f.streaming.resolve(id) {
        Resolved::Live(e) => e,
        other => panic!("{id:#x}: {other:?}"),
    }
}

/// Where the carrier's socket `name` is in the world in its current tick pose,
/// computed from all of its skeleton's bones.
fn socket_at(world: &World, carrier: Entity, name: &str) -> Vec3 {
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

fn world_at(world: &World, e: Entity) -> Vec3 {
    world.get::<WorldTransform>(e).unwrap().get().translation
}

/// Checks over `ticks` walking ticks that `item` stays within 1 mm of socket `name`, and
/// returns how far the socket moved.
fn follows(s: &mut Sim, p: Entity, item: Entity, name: &str, ticks: usize) -> f32 {
    let mut path: f32 = 0.0;
    let mut last: Option<Vec3> = None;
    for tick in 0..ticks {
        walk(s, p);
        let want = socket_at(&s.f.world, p, name);
        let at = world_at(&s.f.world, item);
        assert!(
            at.distance(want) < 1.0e-3,
            "tick {tick}: at {at}, the {name} socket at {want}"
        );
        assert!(s.f.world.has::<Attached>(item));
        path += last.map_or(0.0, |l| l.distance(want));
        last = Some(want);
    }
    path
}

// req: ENG-ANIM-009
#[test]
fn an_equipped_sword_sits_at_the_hip_and_after_wield_in_the_hand_while_walking() {
    let (mut s, p) = world(&content(SLOTS, ITEMS));
    let sword = give(&mut s, "sword", 100);
    let e = live(&s, sword);
    walk(&mut s, p);
    assert!(
        !s.f.world.has::<Attached>(e),
        "carried, it has no world presence"
    );
    s.f.streaming
        .equip(&mut s.f.world, sword, "weapon")
        .unwrap();
    let moved = follows(&mut s, p, e, "hip", 60);
    assert!(moved > 0.1, "the walk moves the hip {moved} m");
    s.f.streaming.wield(&mut s.f.world, sword).unwrap();
    assert!(s.f.streaming.is_wielded(&s.f.world, sword));
    let moved = follows(&mut s, p, e, "hand", 60);
    assert!(moved > 0.1, "the walk moves the hand {moved} m");
    s.f.streaming.stow(&mut s.f.world, sword);
    assert!(!s.f.streaming.is_wielded(&s.f.world, sword));
    follows(&mut s, p, e, "hip", 60);
    // Unequipping clears the wield mark and the worn form.
    s.f.streaming.wield(&mut s.f.world, sword).unwrap();
    s.f.streaming.unequip(&mut s.f.world, sword);
    walk(&mut s, p);
    assert!(!s.f.streaming.is_wielded(&s.f.world, sword));
    assert!(!s.f.world.has::<Attached>(e));
}

#[test]
fn a_clip_set_socket_overrides_the_skeletons_and_a_missing_one_warns_once_at_the_root() {
    logs::start();
    let (mut s, p) = world(&content(SLOTS, ITEMS));
    let mut set = set().with_socket(Socket {
        name: "hip".to_owned(),
        bone: "spine".to_owned(),
        translation: Vec3::new(0.0, 0.1, 0.0),
        rotation: Quat::IDENTITY,
    });
    set.sockets.push(Socket {
        name: "hand".to_owned(),
        bone: "no_such_bone".to_owned(),
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
    });
    s.f.world.resource_mut::<Animation>().insert_clip_set(set);
    let sword = give(&mut s, "sword", 100);
    let e = live(&s, sword);
    s.f.streaming
        .equip(&mut s.f.world, sword, "weapon")
        .unwrap();
    walk(&mut s, p);
    let pose = s.f.world.get::<TickPose>(p).unwrap().0.current.clone();
    let globals = bone_globals(&skeleton_bones(&s.f.world, p), &pose);
    let local = s.f.world.get::<Transform>(e).unwrap().translation;
    assert!(local.distance(globals[1].transform_point3(Vec3::new(0.0, 0.1, 0.0))) < 1.0e-5);
    s.f.streaming.wield(&mut s.f.world, sword).unwrap();
    for _ in 0..3 {
        walk(&mut s, p);
        let local = s.f.world.get::<Transform>(e).unwrap().translation;
        let pose = s.f.world.get::<TickPose>(p).unwrap().0.current.clone();
        let root = bone_globals(&skeleton_bones(&s.f.world, p), &pose)[0];
        assert!(local.distance(root.transform_point3(Vec3::ZERO)) < 1.0e-5);
    }
    let warnings: Vec<String> = logs::at(log::Level::Warn)
        .into_iter()
        .filter(|w| w.contains("socket `hand`"))
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("humanoid.glb"), "{warnings:?}");
}

fn skeleton_bones(world: &World, e: Entity) -> Arc<[Bone]> {
    Arc::clone(&world.get::<AnimatedSkeleton>(e).unwrap().0.bones)
}

#[test]
fn an_item_in_a_slot_without_its_socket_isnt_shown() {
    let (mut s, p) = world(&content(SLOTS, ITEMS));
    let armor = give(&mut s, "armor", 100);
    s.f.streaming.equip(&mut s.f.world, armor, "torso").unwrap();
    walk(&mut s, p);
    assert!(!s.f.world.has::<Attached>(live(&s, armor)));
}

// req: ENG-ANIM-035
#[test]
fn wield_on_an_unequipped_sword_or_a_slot_without_a_wielded_socket_only_warns() {
    let (mut s, _) = world(&content(SLOTS, ITEMS));
    let sword = give(&mut s, "sword", 100);
    let armor = give(&mut s, "armor", 200);
    s.f.streaming.equip(&mut s.f.world, armor, "torso").unwrap();
    let index = s.effect_index("wield");
    let fns = s.fns();
    for stack in [sword, armor] {
        logs::start();
        let fns = fns.clone();
        lend(&mut s.f.world, &mut s.f.streaming, |world| {
            // A `do` line of the dialogue `smith`, whose effects come from that entry.
            apply_ui(
                world,
                Effect::new("dialogue:smith", "effect", move |cx| {
                    (fns.effects[index])(&[RunValue::Entity(stack)], cx)
                }),
            );
        });
        assert!(!s.f.streaming.is_wielded(&s.f.world, stack));
        assert_eq!(
            s.query("is_wielded", vec![RunValue::Entity(stack)]),
            RunValue::Bool(false)
        );
        let warnings = logs::at(log::Level::Warn);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        let name = s.f.streaming.item_entry(stack).unwrap();
        assert!(
            warnings[0].contains(&format!("`{name}`")) && warnings[0].contains("dialogue:smith"),
            "{warnings:?}"
        );
    }
    // The effects and the query on an equipped sword.
    s.f.streaming
        .equip(&mut s.f.world, sword, "weapon")
        .unwrap();
    s.effect("wield", vec![RunValue::Entity(sword)]);
    assert_eq!(
        s.query("is_wielded", vec![RunValue::Entity(sword)]),
        RunValue::Bool(true)
    );
    s.effect("stow", vec![RunValue::Entity(sword)]);
    assert_eq!(
        s.query("is_wielded", vec![RunValue::Entity(sword)]),
        RunValue::Bool(false)
    );
}

// req: ENG-ANIM-036
#[test]
fn wielding_a_sword_into_the_hand_that_holds_a_torch_stows_the_torch_in_the_same_tick() {
    let (mut s, p) = world(&content(SLOTS, ITEMS));
    let torch = give(&mut s, "torch", 100);
    let sword = give(&mut s, "sword", 200);
    s.f.streaming.equip(&mut s.f.world, torch, "light").unwrap();
    s.f.streaming
        .equip(&mut s.f.world, sword, "weapon")
        .unwrap();
    s.f.streaming.wield(&mut s.f.world, torch).unwrap();
    walk(&mut s, p);
    let (t, w) = (live(&s, torch), live(&s, sword));
    assert!(world_at(&s.f.world, t).distance(socket_at(&s.f.world, p, "hand")) < 1.0e-3);
    // The effect, between ticks; the transforms are set before the next tick runs.
    s.effect("wield", vec![RunValue::Entity(sword)]);
    assert!(!s.f.streaming.is_wielded(&s.f.world, torch));
    assert!(s.f.streaming.is_wielded(&s.f.world, sword));
    let pose = s.f.world.get::<TickPose>(p).unwrap().0.current.clone();
    let bones = skeleton_bones(&s.f.world, p);
    let globals = bone_globals(&bones, &pose);
    let local = |e: Entity| s.f.world.get::<Transform>(e).unwrap().translation;
    let belt = &sockets()[1];
    let hand = &sockets()[2];
    assert!(local(t).distance(globals[0].transform_point3(belt.translation)) < 1.0e-5);
    assert!(local(w).distance(globals[7].transform_point3(hand.translation)) < 1.0e-5);
    follows(&mut s, p, t, "belt", 10);
    follows(&mut s, p, w, "hand", 10);
}

/// A save of `s` read back into a new world of `content`, with the install's warnings, its
/// area loaded, and the player animated again.
fn reloaded(s: &Sim, content: &str) -> (Sim, Entity, Vec<String>) {
    let schema = schema_of(&s.f.world);
    let state = capture(&s.f.world, &s.f.streaming, "vale", 0);
    let decoded = decode_body(&encode_body(&state, &schema).unwrap(), &schema).unwrap();
    let mut loaded = Sim::with(content, |w, b| {
        let mut p = PhysicsWorld::new(Layers::new(), TICK);
        floor(&mut p);
        register_physics(w, b, p);
        register_animation(w, b);
        mudwright_ecs::add_transform_propagation(b);
    });
    let table = loaded.f.tables["vale"].clone();
    let warnings = install(
        &decoded,
        &mut loaded.f.world,
        &mut loaded.f.streaming,
        &table,
    );
    loaded.f.update(0.0);
    loaded.f.settle();
    let p = match loaded.f.streaming.resolve(PLAYER) {
        Resolved::Live(e) => e,
        other => panic!("the player: {other:?}"),
    };
    animate(&mut loaded.f.world, p);
    (loaded, p, warnings)
}

// req: ENG-ANIM-022
#[test]
fn a_wielded_sword_is_in_the_hand_in_the_first_tick_after_a_load() {
    let text = content(SLOTS, ITEMS);
    let (mut s, p) = world(&text);
    let sword = give(&mut s, "sword", 100);
    s.f.streaming
        .equip(&mut s.f.world, sword, "weapon")
        .unwrap();
    s.f.streaming.wield(&mut s.f.world, sword).unwrap();
    walk(&mut s, p);
    let (mut loaded, p, warnings) = reloaded(&s, &text);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(loaded.f.streaming.is_wielded(&loaded.f.world, sword));
    walk(&mut loaded, p);
    let e = live(&loaded, sword);
    let want = socket_at(&loaded.f.world, p, "hand");
    assert!(world_at(&loaded.f.world, e).distance(want) < 1.0e-3);
}

// req: ENG-ANIM-055
#[test]
fn a_wielded_sword_whose_slot_is_gone_loads_unequipped_and_not_wielded_with_one_warning() {
    let (mut s, p) = world(&content(SLOTS, ITEMS));
    let sword = give(&mut s, "sword", 100);
    s.f.streaming
        .equip(&mut s.f.world, sword, "weapon")
        .unwrap();
    s.f.streaming.wield(&mut s.f.world, sword).unwrap();
    walk(&mut s, p);
    // The mod that added the weapon slot, and the sword's place in it, is disabled.
    let slots = SLOTS.replace(
        "[[slot]]\nid = \"weapon\"\nname = \"Weapon\"\nstowed_socket = \"hip\"\nwielded_socket = \"hand\"\n\n",
        "",
    );
    let items = ITEMS.replace("slots = [\"weapon\"]\n", "");
    let (mut loaded, p, warnings) = reloaded(&s, &content(&slots, &items));
    assert_eq!(
        loaded.f.streaming.equipped_slot(&loaded.f.world, sword),
        None
    );
    assert!(!loaded.f.streaming.is_wielded(&loaded.f.world, sword));
    let wield: Vec<&String> = warnings.iter().filter(|w| w.contains("wielded")).collect();
    assert_eq!(wield.len(), 1, "{warnings:?}");
    assert!(wield[0].contains("`sword`"), "{warnings:?}");
    walk(&mut loaded, p);
    assert!(!loaded.f.world.has::<Attached>(live(&loaded, sword)));
}

/// A test character's right arm, 0.6 m to the hand, swinging about the shoulder at 10 rad/s,
/// so the hand moves at 6 m/s; the grip socket sits 5 cm past the hand.
fn swinger() -> (Skeleton, ClipSet) {
    let bone = |name: &str, parent: Option<u16>, at: Vec3| Bone {
        name: name.to_owned(),
        parent,
        translation: at,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
        inverse_bind: mudwright_core::math::Mat4::IDENTITY,
    };
    let bones = vec![
        bone("root", None, Vec3::ZERO),
        bone("shoulder", Some(0), Vec3::new(0.0, 1.4, 0.0)),
        bone("hand", Some(1), Vec3::new(0.6, 0.0, 0.0)),
    ];
    let skeleton = Skeleton {
        mesh: "swinger.glb".into(),
        bones: bones.into(),
        sockets: vec![Socket {
            name: "hand".to_owned(),
            bone: "hand".to_owned(),
            translation: Vec3::new(0.05, 0.0, 0.0),
            rotation: Quat::IDENTITY,
        }]
        .into(),
    };
    // A full turn every 2π / 10 s.
    let swing = clip("swing", TAU / 10.0, &["shoulder"], |_, u| {
        (Quat::from_rotation_z(u * TAU), None)
    });
    let idle = clip("idle", 1.0, &["root"], |_, _| (Quat::IDENTITY, None));
    let set = ClipSet::new("swinger", "swinger.glb")
        .with("idle", CueClip::looping(idle))
        .with("swing", CueClip::looping(swing));
    (skeleton, set)
}

// req: ENG-ANIM-042
#[test]
fn a_wielded_sword_stays_within_5_mm_of_the_skinned_hand_in_every_frame_of_a_swing() {
    let (mut s, p) = world(&content(SLOTS, ITEMS));
    let (skeleton, set) = swinger();
    s.f.world.insert(p, Animator::new("swinger"));
    s.f.world.insert(p, AnimatedSkeleton(skeleton.clone()));
    s.f.world.resource_mut::<Animation>().insert_clip_set(set);
    let sword = give(&mut s, "sword", 100);
    s.f.streaming
        .equip(&mut s.f.world, sword, "weapon")
        .unwrap();
    s.f.streaming.wield(&mut s.f.world, sword).unwrap();
    let e = live(&s, sword);
    let swing = |s: &mut Sim| {
        s.f.world
            .get_mut::<Animator>(p)
            .unwrap()
            .request(Layer::Base, Request::cue("swing", Priority::HIGH));
        s.f.world.copy_previous_transforms();
        s.tick();
    };
    // Into the swing, past its crossfade.
    for _ in 0..30 {
        swing(&mut s);
    }
    let mut ticks = 0;
    let mut worst: f32 = 0.0;
    let mut speeds = Vec::new();
    // 2 s of frames at 144 fps: each frame shows the last two ticks at its factor.
    for frame in 1..=288 {
        let time = frame as f32 / 144.0;
        while (ticks as f32) * TICK <= time {
            let before = socket_at(&s.f.world, p, "hand");
            swing(&mut s);
            ticks += 1;
            speeds.push(socket_at(&s.f.world, p, "hand").distance(before) / TICK);
        }
        let alpha = ((time - (ticks - 1) as f32 * TICK) / TICK).clamp(0.0, 1.0);
        let world = &s.f.world;
        // The sword as render-extract draws it.
        let previous = world.get::<PreviousTransform>(e).unwrap().get();
        let current = world.get::<WorldTransform>(e).unwrap().get();
        let drawn = interpolate(&previous, &current, alpha).translation;
        // The hand's socket on the carrier as skinning draws it: the blended tick poses.
        let pose = world.get::<TickPose>(p).unwrap().0.blended(alpha);
        let carrier_prev = world.get::<PreviousTransform>(p).unwrap().get();
        let carrier = world.get::<WorldTransform>(p).unwrap().get();
        let carrier = interpolate(&carrier_prev, &carrier, alpha);
        let local =
            bone_globals(&skeleton.bones, &pose)[2].transform_point3(Vec3::new(0.05, 0.0, 0.0));
        let skinned = affine(&carrier).transform_point3(local);
        worst = worst.max(drawn.distance(skinned));
    }
    // The grip, 0.65 m out, moves at 6.5 m/s once the hand moves at 6.
    let mean = speeds.iter().sum::<f32>() / speeds.len() as f32;
    assert!((mean - 6.5).abs() < 0.2, "the grip moves at {mean} m/s");
    assert!(worst < 5.0e-3, "the sword strays {worst} m from the hand");
    assert!(
        worst > 1.0e-3,
        "the chord of one tick's arc shows: {worst} m"
    );
}
