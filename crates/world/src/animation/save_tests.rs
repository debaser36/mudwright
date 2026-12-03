//! Saved animators: a load resumes each layer's cues at their times, weights, and crossfade,
//! and an activity in its phase, so an NPC halfway through sitting down keeps sitting down; a
//! cue the clip set no longer has is dropped (ENG-ANIM, Poses and the tick update).

use std::f32::consts::TAU;
use std::sync::Arc;

use log::Level;
use mudwright_core::math::{Quat, Vec3};
use mudwright_core::serial::Serial;
use mudwright_render::bone_globals;

use super::activity_tests::{SIT, inn_world, npc, phase, playing, set};
use super::system_tests::{SKIN, TICK, clip};
use super::tests::humanoid;
use super::*;
use crate::npc::tests::Sim;
use crate::state::{capture, decode_body, encode_body, install, schema_of};
use crate::testkit::logs;

/// The crossfade into `sit_down`, so 0.4 s into the cue is halfway through it.
const SIT_FADE: f32 = 0.8;

/// The patron's set with poses that tell the cues apart: `walk` swings the left thigh,
/// `sit_down` bends both thighs and the spine as it moves the pelvis 0.4 m onto the bench
/// over its 1 s, with an 0.8 s crossfade, and `wave`, which nothing but the test requests,
/// raises the right arm.
fn posed() -> ClipSet {
    let mut out = set();
    let walk = clip("walk", 1.0, &["pelvis", "thigh_l"], |bone, u| match bone {
        "pelvis" => (Quat::IDENTITY, None),
        _ => (Quat::from_rotation_x(0.6 * (u * TAU).sin()), None),
    });
    let mut walk = CueClip::looping(walk);
    walk.speed = Some(1.4);
    let bones = ["pelvis", "spine", "thigh_l", "thigh_r"];
    let sit_down = clip("sit_down", 1.0, &bones, |bone, u| {
        let ease = u * u * (3.0 - 2.0 * u);
        match bone {
            "pelvis" => (
                Quat::IDENTITY,
                Some(Vec3::new(0.0, 0.848 - 0.4 * ease, -0.4 * ease)),
            ),
            "spine" => (Quat::from_rotation_x(0.3 * ease), None),
            _ => (Quat::from_rotation_x(-1.5 * ease), None),
        }
    });
    let mut sit_down = CueClip::once(sit_down);
    sit_down.root_motion = true;
    sit_down.crossfade = Some(SIT_FADE);
    let wave = clip("wave", 1.0, &["arm_r"], |_, u| {
        (Quat::from_rotation_z(-2.0 * (u * TAU * 0.5).sin()), None)
    });
    let mut wave = CueClip::once(wave);
    wave.crossfade = Some(0.5);
    for (name, cue) in [("walk", walk), ("sit_down", sit_down), ("wave", wave)] {
        out.cues.insert(name.into(), cue);
    }
    out
}

/// The inn with the walker `a` on its way to its bench at 12:00, the player 10 m off.
fn inn() -> Sim {
    let mut s = inn_world(SIT, posed());
    s.set_time(12, 0);
    s.f.update(0.0);
    s.f.settle();
    s.player(Vec3::new(0.0, SKIN, 10.0));
    for name in ["a", "b", "s"] {
        let e = npc(&s, name);
        s.f.world.insert(e, Animator::new("patron"));
        s.f.world
            .insert(e, AnimatedSkeleton(humanoid("humanoid.glb", 1.6)));
    }
    s
}

/// A save of `s` loaded into a new inn whose patron set is `set`: what the save holds comes
/// back, and the NPCs get their skeletons, which content would give them.
fn loaded(s: &Sim, set: ClipSet) -> Sim {
    loaded_with(s, SIT, set)
}

/// As [`loaded`], into an inn whose `sit` activity is `sit`.
pub(super) fn loaded_with(s: &Sim, sit: &str, set: ClipSet) -> Sim {
    let schema = schema_of(&s.f.world);
    let state = capture(&s.f.world, &s.f.streaming, "vale", 0);
    let bytes = encode_body(&state, &schema).unwrap();
    let decoded = decode_body(&bytes, &schema).unwrap();
    let mut l = inn_world(sit, set);
    let table = l.f.tables["vale"].clone();
    let warnings = install(&decoded, &mut l.f.world, &mut l.f.streaming, &table);
    assert!(warnings.is_empty(), "{warnings:?}");
    l.f.update(0.0);
    l.f.settle();
    for name in ["a", "b", "s"] {
        let e = npc(&l, name);
        l.f.world
            .insert(e, AnimatedSkeleton(humanoid("humanoid.glb", 1.6)));
    }
    l
}

/// The base layer's cue `cue` on `a`'s animator: its time and weight.
fn base_cue(s: &Sim, cue: &str) -> Option<(f32, f32)> {
    let a = s.f.world.get::<Animator>(npc(s, "a")).unwrap();
    a.cues(Layer::Base)
        .iter()
        .find(|c| &*c.cue == cue)
        .map(|c| (c.time, c.weight))
}

/// Ticks the walker to its bench until it is 0.4 s into `sit_down`, halfway through the
/// crossfade into it.
fn sit_halfway(s: &mut Sim) {
    for _ in 0..12 * 60 {
        s.tick();
        if base_cue(s, "sit_down").is_some_and(|(t, _)| t >= 0.4 - 1e-4) {
            let (time, weight) = base_cue(s, "sit_down").unwrap();
            assert!((time - 0.4).abs() < 1e-4, "{time}");
            assert!((weight - 0.5).abs() < 1e-3, "{weight}");
            assert_eq!(phase(s, npc(s, "a")), Some(ActivityPhase::Enter));
            return;
        }
    }
    panic!("the walker never sat down");
}

/// Where each of `a`'s bones is in its tick pose, in its model space.
fn bones(s: &Sim) -> Vec<Vec3> {
    let a = npc(s, "a");
    let skeleton = &s.f.world.get::<AnimatedSkeleton>(a).unwrap().0;
    let pose = s.f.world.get::<TickPose>(a).unwrap().0.current.clone();
    bone_globals(&skeleton.bones, &pose)
        .iter()
        .map(|m| m.w_axis.truncate())
        .collect()
}

/// What a run showed from its save on: `a`'s bones in the first tick, and the tick in which it
/// reached `sit_loop`. `waves` asks for `wave` before each of the first ticks.
fn after(s: &mut Sim, waves: usize) -> (Vec<Vec3>, usize) {
    let a = npc(s, "a");
    let mut first = None;
    for t in 0..5 * 60 {
        if t < waves {
            let mut animator = s.f.world.get_mut::<Animator>(a).unwrap();
            animator.request(Layer::Base, Request::cue("wave", Priority::HIGH));
        }
        s.tick();
        first.get_or_insert_with(|| bones(s));
        if playing(s, a).as_deref() == Some("sit_loop") {
            assert_eq!(phase(s, a), Some(ActivityPhase::Loop));
            return (first.unwrap(), t);
        }
    }
    panic!("the walker never reached its loop");
}

/// Asserts that two poses are within 1 mm per bone.
fn same_pose(loaded: &[Vec3], unsaved: &[Vec3]) {
    assert_eq!(loaded.len(), unsaved.len());
    for (i, (l, u)) in loaded.iter().zip(unsaved).enumerate() {
        assert!(l.distance(*u) < 0.001, "bone {i}: {l} vs {u}");
    }
}

// req: ENG-ANIM-008
#[test]
fn an_npc_saved_halfway_into_sitting_down_keeps_sitting_down_after_a_load() {
    let mut s = inn();
    sit_halfway(&mut s);
    let mut l = loaded(&s, posed());
    let a = npc(&l, "a");
    assert_eq!(
        phase(&l, a),
        Some(ActivityPhase::Enter),
        "the phase came back"
    );
    assert_eq!(
        base_cue(&l, "sit_down"),
        base_cue(&s, "sit_down"),
        "at its saved time and weight"
    );
    let (unsaved, unsaved_loop) = after(&mut s, 0);
    let (pose, reached) = after(&mut l, 0);
    same_pose(&pose, &unsaved);
    assert_eq!(
        reached, unsaved_loop,
        "it reaches the loop in the same tick"
    );
    assert!(reached > 30, "it went on sitting down: {reached}");
}

// req: ENG-ANIM-008
#[test]
fn a_save_just_after_a_third_cue_interrupted_the_crossfade_resumes_all_three() {
    let mut s = inn();
    sit_halfway(&mut s);
    let a = npc(&s, "a");
    s.f.world
        .get_mut::<Animator>(a)
        .unwrap()
        .request(Layer::Base, Request::cue("wave", Priority::HIGH));
    s.tick();
    let held: Vec<Arc<str>> = {
        let animator = s.f.world.get::<Animator>(a).unwrap();
        animator
            .cues(Layer::Base)
            .iter()
            .map(|c| Arc::clone(&c.cue))
            .collect()
    };
    // What it walked in fades out beside the two.
    assert!(held.len() >= 3, "{held:?}");
    assert!(
        held.ends_with(&["sit_down".into(), "wave".into()]),
        "{held:?}"
    );
    let mut l = loaded(&s, posed());
    let saved: Vec<(Arc<str>, f32, f32)> = {
        let animator = l.f.world.get::<Animator>(npc(&l, "a")).unwrap();
        animator
            .cues(Layer::Base)
            .iter()
            .map(|c| (Arc::clone(&c.cue), c.time, c.weight))
            .collect()
    };
    let before: Vec<(Arc<str>, f32, f32)> = {
        let animator = s.f.world.get::<Animator>(a).unwrap();
        animator
            .cues(Layer::Base)
            .iter()
            .map(|c| (Arc::clone(&c.cue), c.time, c.weight))
            .collect()
    };
    assert_eq!(saved, before);
    // The wave goes on for 0.2 s in both runs, after which the NPC sits down from where it
    // was in `sit_down`.
    let (unsaved, unsaved_loop) = after(&mut s, 11);
    let (pose, reached) = after(&mut l, 11);
    same_pose(&pose, &unsaved);
    assert_eq!(reached, unsaved_loop);
}

// req: ENG-ANIM-008
#[test]
fn a_saved_cue_the_clip_set_no_longer_has_is_dropped_with_one_warning() {
    let set = posed();
    let mut animator = Animator::new("patron");
    let mut events = Vec::new();
    let mut missing = MissingCues::default();
    animator.request(Layer::Base, Request::cue("walk", Priority::LOW));
    animator.playback(&set, TICK, &mut missing, &mut events);
    for _ in 0..6 {
        animator.request(Layer::Base, Request::cue("sit_down", Priority::MEDIUM));
        animator.playback(&set, TICK, &mut missing, &mut events);
    }
    // The animator round-trips through its saved form whole.
    let restored = Animator::from_value(&animator.to_value()).unwrap();
    assert_eq!(restored.cues(Layer::Base), animator.cues(Layer::Base));
    assert_eq!(
        restored.requested(Layer::Base),
        animator.requested(Layer::Base)
    );

    // Loaded with a set that no longer has `sit_down`, the layer keeps `walk` and drops the
    // rest, warning once, and plays what is requested next.
    logs::start();
    let mut without = posed();
    without.cues.remove("sit_down");
    let mut a = Animator::from_value(&animator.to_value()).unwrap();
    let mut b = Animator::from_value(&animator.to_value()).unwrap();
    a.playback(&without, TICK, &mut missing, &mut events);
    b.playback(&without, TICK, &mut missing, &mut events);
    for x in [&a, &b] {
        let cues: Vec<&str> = x.cues(Layer::Base).iter().map(|c| &*c.cue).collect();
        assert_eq!(cues, ["walk"]);
        assert!(
            x.requested(Layer::Base).is_empty(),
            "it waits for a request"
        );
    }
    let warned = logs::at(Level::Warn);
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(warned[0].contains("sit_down"), "{warned:?}");
    a.request(Layer::Base, Request::cue("idle", Priority::LOW));
    a.playback(&without, TICK, &mut missing, &mut events);
    assert_eq!(a.requested(Layer::Base)[0].0.as_ref(), "idle");
}
