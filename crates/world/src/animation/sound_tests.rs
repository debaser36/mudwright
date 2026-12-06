//! Sound events bound to clip events in a clip set (ENG-AUD, Sounds from animation, surfaces,
//! and effects): each pass of the event plays one, at its socket, which the voice follows.

use std::f32::consts::TAU;
use std::sync::Arc;

use mudwright_audio::{Audio, Listener, MixConfig, SoundData, SoundSource, VoiceHandle};
use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{Phase, add_transform_propagation};
use mudwright_physics::{Layers, PhysicsWorld};
use mudwright_render::{Skeleton, Socket};

use super::system_tests::{SKIN, TICK, clip, floor};
use super::tests::humanoid;
use super::vfx_content_tests::socket_at;
use super::*;
use crate::npc::tests::Sim;
use crate::physics::register_physics;
use crate::sound_event::define_sound_events;
use crate::sounds::{SoundQueue, Sounds};
use crate::testkit::place;

/// A sword swing of 0.3 s, and a humanoid clip set whose looping 1 s attack sends `swing`
/// 0.4 s in, binding it to the swing at the right hand's socket.
const SWING: &str = r#"[[sound_event]]
id = "sword_swing"
sounds = [{ sound = "audio/swing.wav" }]
spatial = { min = 1, max = 30 }

[[clip_set]]
id = "humanoid"
mesh = "humanoid.glb"
sounds = [{ event = "swing", sound = "sword_swing", socket = "hand_r" }]
cues = { idle = { clip = "anims.glb#idle" }, attack = { clip = "anims.glb#attack", events = [{ name = "swing", time = 0.4 }] } }

"#;

/// The clip events playback sent in the last tick.
#[derive(Default)]
struct Sent(Vec<Arc<str>>);

/// The test skeleton with the right hand's socket, a little ahead of the hand.
fn handed() -> Skeleton {
    let socket = Socket {
        name: "hand_r".to_owned(),
        bone: "hand_r".to_owned(),
        translation: Vec3::new(-0.05, 0.0, 0.1),
        rotation: Quat::IDENTITY,
    };
    Skeleton {
        sockets: Arc::from([socket]),
        ..humanoid("humanoid.glb", 1.6)
    }
}

// req: ENG-AUD-026
#[test]
fn a_clip_set_binding_swing_plays_its_sound_event_once_per_swing_at_the_right_hand() {
    let content = format!(
        "{SWING}{}",
        place("yard", 0.0, "load_distance = 50\n", "", "tex/other")
    );
    let mut s = Sim::with(&content, |w, b| {
        let mut p = PhysicsWorld::new(Layers::new(), TICK);
        floor(&mut p);
        register_physics(w, b, p);
        register_animation(w, b);
        add_transform_propagation(b);
        w.insert_resource(SoundQueue::default());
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
    // The clip set as content gives it, its right arm swinging through the attack.
    let idle = clip("idle", 1.0, &["pelvis"], |_, _| (Quat::IDENTITY, None));
    let attack = clip("attack", 1.0, &["pelvis", "arm_r"], |bone, u| match bone {
        "pelvis" => (Quat::IDENTITY, Some(Vec3::new(0.0, 0.848, 0.0))),
        _ => (Quat::from_rotation_x(1.2 * (u * TAU).sin()), None),
    });
    let def = s.f.streaming.definitions().clip_set("humanoid").unwrap();
    let set = def.clip_set(&mut |path| match path {
        "anims.glb#attack" => Arc::clone(&attack),
        _ => Arc::clone(&idle),
    });
    s.f.world.resource_mut::<Animation>().insert_clip_set(set);
    let p = s.player(Vec3::new(0.0, SKIN, 0.0));
    s.f.world.insert(p, Animator::new("humanoid"));
    s.f.world.insert(p, AnimatedSkeleton(handed()));

    let (mut audio, mut mixer) = Audio::open(MixConfig::default());
    let swing = |_: &str| {
        let data = SoundData::new(48_000, 1, vec![8_000; 14_400]).unwrap();
        Some(SoundSource::from(Arc::new(data)))
    };
    define_sound_events(&mut audio, s.f.all.values(), &mut { swing });
    audio.set_listener(Listener::default());
    let mut sounds = Sounds::new();
    let mut out = vec![0.0; 1_600];
    let mut seen: Vec<VoiceHandle> = Vec::new();

    let mut swings = 0;
    for tick in 0..300 {
        s.f.world
            .get_mut::<Animator>(p)
            .unwrap()
            .request(Layer::Base, Request::cue("attack", Priority::HIGH));
        s.f.world.copy_previous_transforms();
        s.tick();
        // Step 6: the frame's queued plays, then the flush and 1/60 s of mixing.
        sounds.update(&s.f.world, 1.0, &mut audio);
        let sent = s.f.world.resource::<Sent>().0.clone();
        let swung = sent.iter().filter(|e| &***e == "swing").count();
        let new: Vec<VoiceHandle> = sounds
            .attached()
            .into_iter()
            .filter(|v| !seen.contains(v))
            .collect();
        seen.extend(&new);
        assert_eq!(new.len(), swung, "tick {tick}: events {sent:?}");
        let want = socket_at(&s.f.world, p, "hand_r");
        let origin =
            s.f.world
                .get::<mudwright_ecs::Transform>(p)
                .unwrap()
                .translation;
        for w in audio.world_sounds() {
            assert!(
                w.at.distance(want) < 0.1,
                "tick {tick}: the swing at {}, the socket at {want}",
                w.at
            );
            assert!(w.at.distance(origin) > 0.3, "tick {tick}: at the origin");
        }
        audio.flush(f64::from(TICK));
        mixer.mix(&mut out);
        swings += swung;
    }
    assert_eq!(swings, 5, "one swing per second of attacking");
    assert_eq!(seen.len(), 5);
    assert!(
        sounds.attached().len() <= 1,
        "ended swings are let go: {}",
        sounds.attached().len()
    );
}
