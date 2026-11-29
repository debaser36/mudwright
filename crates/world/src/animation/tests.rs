use std::f32::consts::TAU;
use std::sync::Arc;

use mudwright_core::math::{Mat4, Quat, Vec3};
use mudwright_render::{Bone, BonePose, Skeleton, bone_globals};

use super::*;
use crate::testkit::logs;

const DT: f32 = 1.0 / 60.0;

/// The test skeleton, `h` meters tall: a pelvis root, a spine with head and arms, and legs.
pub(super) fn humanoid(mesh: &str, h: f32) -> Skeleton {
    let bones: [(&str, Option<u16>, [f32; 3]); 14] = [
        ("pelvis", None, [0.0, 0.53, 0.0]),
        ("spine", Some(0), [0.0, 0.15, 0.0]),
        ("head", Some(1), [0.0, 0.25, 0.0]),
        ("head_end", Some(2), [0.0, 0.07, 0.0]),
        ("arm_l", Some(1), [0.12, 0.12, 0.0]),
        ("hand_l", Some(4), [0.15, 0.0, 0.0]),
        ("arm_r", Some(1), [-0.12, 0.12, 0.0]),
        ("hand_r", Some(6), [-0.15, 0.0, 0.0]),
        ("thigh_l", Some(0), [0.06, -0.02, 0.0]),
        ("shin_l", Some(8), [0.0, -0.25, 0.0]),
        ("foot_l", Some(9), [0.0, -0.25, 0.0]),
        ("thigh_r", Some(0), [-0.06, -0.02, 0.0]),
        ("shin_r", Some(11), [0.0, -0.25, 0.0]),
        ("foot_r", Some(12), [0.0, -0.25, 0.0]),
    ];
    let bones: Vec<Bone> = bones
        .iter()
        .map(|&(name, parent, t)| Bone {
            name: name.to_owned(),
            parent,
            translation: Vec3::from(t) * h,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            inverse_bind: Mat4::IDENTITY,
        })
        .collect();
    Skeleton {
        mesh: mesh.into(),
        bones: bones.into(),
        sockets: Arc::from([]),
    }
}

/// A clip on the 1.6 m test skeleton of `length` seconds: each bone's rotation at normalized
/// time `u` from `rotate`, and the pelvis bobbing and swaying with the cycle.
fn clip(name: &str, length: f32, rotate: impl Fn(&str, f32) -> Option<Quat>) -> Arc<Clip> {
    let count = (length * SAMPLE_RATE).round() as usize + 1;
    let u = |k: usize| k as f32 / (count - 1) as f32;
    let names = [
        "pelvis", "spine", "arm_l", "arm_r", "thigh_l", "shin_l", "thigh_r", "shin_r",
    ];
    let mut tracks = Vec::new();
    for bone in names {
        if rotate(bone, 0.0).is_none() {
            continue;
        }
        let rotations = (0..count)
            .map(|k| rotate(bone, u(k)).unwrap_or(Quat::IDENTITY))
            .collect();
        let translations = if bone == "pelvis" {
            (0..count)
                .map(|k| {
                    let a = TAU * u(k);
                    Vec3::new(0.0, 0.848 + 0.02 * (2.0 * a).cos(), 0.04 * a.sin())
                })
                .collect()
        } else {
            Vec::new()
        };
        tracks.push(Track {
            bone: bone.to_owned(),
            rotations,
            translations,
        });
    }
    Arc::new(Clip {
        name: format!("anims.glb#{name}").into(),
        length,
        tracks,
    })
}

/// A gait: legs swinging by `amp` degrees and arms against them.
fn gait(name: &str, length: f32, amp: f32) -> Arc<Clip> {
    clip(name, length, move |bone, u| {
        let s = (TAU * u).sin() * amp.to_radians();
        let k = (0.5 - 0.5 * (TAU * u).cos()) * amp.to_radians();
        Some(match bone {
            "pelvis" | "spine" => Quat::IDENTITY,
            "thigh_l" => Quat::from_rotation_x(s),
            "thigh_r" => Quat::from_rotation_x(-s),
            "shin_l" | "shin_r" => Quat::from_rotation_x(-k),
            "arm_l" => Quat::from_rotation_x(-0.5 * s),
            "arm_r" => Quat::from_rotation_x(0.5 * s),
            _ => return None,
        })
    })
}

/// An upper-body attack: the spine twists and both arms rise.
fn attack() -> Arc<Clip> {
    let upper = |bone: &str, u: f32| {
        let a = (std::f32::consts::PI * u).sin();
        Some(match bone {
            "spine" => Quat::from_rotation_y(0.6 * a),
            "arm_l" => Quat::from_rotation_z(1.2 * a + 0.2),
            "arm_r" => Quat::from_rotation_z(-1.2 * a - 0.2),
            _ => return None,
        })
    };
    let mut c = (*clip("attack", 0.8, upper)).clone();
    c.tracks.retain(|t| t.bone != "pelvis");
    Arc::new(c)
}

/// A wave of the right arm up to 120°, which doesn't loop.
fn wave() -> Arc<Clip> {
    clip("wave", 1.0, |bone, u| match bone {
        "arm_r" => Some(Quat::from_rotation_z(-(120.0 * u).to_radians())),
        "spine" => Some(Quat::from_rotation_x(0.2 * u)),
        _ => None,
    })
}

fn event(name: &str, time: f32) -> ClipEvent {
    ClipEvent {
        name: name.into(),
        time,
    }
}

/// The test clip set on the 1.6 m skeleton.
fn clip_set() -> ClipSet {
    let mut walk = CueClip::looping(gait("walk", 1.0, 25.0));
    walk.events = vec![event("foot_left", 0.25), event("foot_right", 0.75)];
    let mut run = CueClip::looping(gait("run", 0.7, 40.0));
    run.events = vec![event("foot_left", 0.175), event("foot_right", 0.525)];
    ClipSet::new("humanoid", "human.glb")
        .with("idle", CueClip::looping(gait("idle", 2.0, 2.0)))
        .with("walk", walk)
        .with("run", run)
        .with("attack", CueClip::once(attack()))
        .with("wave", CueClip::once(wave()))
        .with_mask(Layer::UpperBody, &["spine"])
}

/// An animator on a test skeleton, ticked at 60 ticks per second.
struct Rig {
    set: ClipSet,
    bound: Bound,
    animator: Animator,
    missing: MissingCues,
    events: Vec<PlaybackEvent>,
}

impl Rig {
    fn new(set: ClipSet, height: f32) -> Self {
        let reference = humanoid("human.glb", 1.6);
        let target = humanoid("target.glb", height);
        let bound = Bound::new(&set, &reference, &target).unwrap();
        let animator = Animator::new(&set.name);
        Self {
            set,
            bound,
            animator,
            missing: MissingCues::default(),
            events: Vec::new(),
        }
    }

    fn request(&mut self, layer: Layer, request: Request) {
        self.animator.request(layer, request);
    }

    /// One tick of playback; the events it sent.
    fn tick(&mut self) -> Vec<PlaybackEvent> {
        self.events.clear();
        let (set, missing, events) = (&self.set, &mut self.missing, &mut self.events);
        self.animator.playback(set, DT, missing, events);
        self.events.clone()
    }

    fn cue(&self, layer: Layer, cue: &str) -> Option<&PlayingCue> {
        self.animator
            .cues(layer)
            .iter()
            .rev()
            .find(|c| &*c.cue == cue)
    }

    /// The cues and weights the base layer plays.
    fn requested(&self) -> Vec<(&str, f32)> {
        let target = self.animator.requested(Layer::Base);
        target.iter().map(|(c, w)| (&**c, *w)).collect()
    }

    fn weight(&self, cue: &str) -> f32 {
        self.cue(Layer::Base, cue).map_or(0.0, |c| c.weight)
    }

    /// Each bone's mesh-space transform in the current pose.
    fn globals(&self) -> Vec<Mat4> {
        bone_globals(self.bound.bones(), &self.animator.pose(&self.bound))
    }

    /// Each bone's mesh-space transform with `cue` alone at `time`.
    fn sampled(&self, cue: &str, time: f32) -> Vec<Mat4> {
        bone_globals(self.bound.bones(), &self.sample(cue, time))
    }

    fn sample(&self, cue: &str, time: f32) -> Vec<BonePose> {
        let mut pose = self.bound.bind().to_vec();
        assert!(self.bound.sample(cue, time, false, &mut pose));
        pose
    }

    fn bone(&self, name: &str) -> usize {
        self.bound
            .bones()
            .iter()
            .position(|b| b.name == name)
            .unwrap()
    }
}

fn position(m: &Mat4) -> Vec3 {
    m.w_axis.truncate()
}

fn walk(priority: Priority) -> Request {
    Request::cue("walk", priority)
}

// req: ENG-ANIM-003
#[test]
fn a_requested_run_crossfades_from_walk_by_k_twelfths_over_0_2_s() {
    let mut rig = Rig::new(clip_set(), 1.6);
    rig.request(Layer::Base, walk(Priority::LOW).with_crossfade(0.0));
    rig.tick();
    for _ in 0..30 {
        rig.request(Layer::Base, walk(Priority::LOW));
        rig.tick();
    }
    assert_eq!(rig.weight("walk"), 1.0);
    for k in 1..=12 {
        let run = Request::cue("run", Priority::LOW).with_crossfade(0.2);
        rig.request(Layer::Base, run);
        rig.tick();
        let expected = k as f32 / 12.0;
        assert!((rig.weight("run") - expected).abs() <= 0.01, "tick {k}");
        assert!((rig.weight("walk") - (1.0 - expected)).abs() <= 0.01);
    }
    assert!(rig.cue(Layer::Base, "walk").is_none(), "faded out");
}

// req: ENG-ANIM-004
#[test]
fn a_cue_the_clip_set_lacks_keeps_idle_with_one_warning() {
    logs::start();
    let mut rig = Rig::new(clip_set(), 1.6);
    rig.request(Layer::Base, Request::cue("idle", Priority::LOW));
    rig.tick();
    for _ in 0..600 {
        rig.request(Layer::Base, Request::cue("idle", Priority::LOW));
        rig.request(Layer::Base, Request::cue("missing", Priority::HIGH));
        rig.tick();
        assert_eq!(rig.requested(), [("idle", 1.0)]);
        assert_eq!(rig.animator.cues(Layer::Base).len(), 1);
    }
    let warnings = logs::at(log::Level::Warn);
    let expected = if cfg!(debug_assertions) { 1 } else { 0 };
    assert_eq!(warnings.len(), expected, "{warnings:?}");
    if let Some(w) = warnings.first() {
        assert!(w.contains("humanoid") && w.contains("\"missing\""), "{w}");
    }
}

// req: ENG-ANIM-007
#[test]
fn one_walk_clip_keeps_each_skeleton_s_bone_lengths_and_scales_the_stride() {
    let mut strides = Vec::new();
    for height in [1.6, 2.0] {
        let mut rig = Rig::new(clip_set(), height);
        let bind = bone_globals(rig.bound.bones(), rig.bound.bind());
        let foot = rig.bone("foot_l");
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for _ in 0..120 {
            rig.request(Layer::Base, walk(Priority::LOW).with_crossfade(0.0));
            rig.tick();
            let globals = rig.globals();
            for (b, bone) in rig.bound.bones().iter().enumerate() {
                let Some(p) = bone.parent.map(usize::from) else {
                    continue;
                };
                let length = position(&globals[b]).distance(position(&globals[p]));
                let bind_length = position(&bind[b]).distance(position(&bind[p]));
                assert!((length - bind_length).abs() <= 0.001, "{}", bone.name);
            }
            let z = globals[foot].w_axis.z;
            lo = lo.min(z);
            hi = hi.max(z);
        }
        strides.push(hi - lo);
    }
    let ratio = strides[1] / strides[0];
    assert!((ratio - 1.25).abs() <= 0.02, "{strides:?}");
    // The pelvis's sway, a root translation, is part of the stride: unscaled, the ratio would
    // be lower.
    let reference = humanoid("a", 1.6);
    assert!((root_scale(&reference.bones, &humanoid("b", 2.0).bones) - 1.25).abs() < 1e-5);
}

// req: ENG-ANIM-007
#[test]
fn skeletons_with_their_root_at_the_ground_scale_by_their_heights() {
    let grounded = |mesh: &str, h: f32| {
        let mut s = humanoid(mesh, h);
        let mut bones = s.bones.to_vec();
        let root = Bone {
            name: "root".into(),
            parent: None,
            translation: Vec3::ZERO,
            ..bones[0].clone()
        };
        bones.insert(0, root);
        for b in bones.iter_mut().skip(1) {
            b.parent = Some(b.parent.map_or(0, |p| p + 1));
        }
        s.bones = bones.into();
        s
    };
    let scale = root_scale(&grounded("a", 1.6).bones, &grounded("b", 2.0).bones);
    assert!((scale - 1.25).abs() < 1e-5, "{scale}");
}

// req: ENG-ANIM-013
#[test]
fn a_looping_cue_sends_its_event_once_per_pass_in_the_tick_its_time_reaches_it() {
    let mut beat = CueClip::looping(gait("beat", 1.0, 10.0));
    beat.events = vec![event("mark", 0.5)];
    let mut rig = Rig::new(clip_set().with("beat", beat), 1.6);
    let mut ticks = Vec::new();
    let mut before = 0.0;
    for tick in 1..=600 {
        rig.request(Layer::Base, Request::cue("beat", Priority::LOW));
        let events = rig.tick();
        let time = rig.cue(Layer::Base, "beat").unwrap().time;
        let marks = events
            .iter()
            .filter(|e| matches!(e, PlaybackEvent::Clip { event, .. } if &**event == "mark"))
            .count();
        // The tick whose cue time first reaches 0.5 s in its pass.
        let reaches = time + 1e-3 >= 0.5 && (before + 1e-3 < 0.5 || before > time);
        assert_eq!(
            marks,
            usize::from(reaches),
            "tick {tick}: {before} → {time}"
        );
        if marks > 0 {
            ticks.push(tick);
        }
        before = time;
    }
    assert_eq!(ticks, (0..10).map(|n| 30 + 60 * n).collect::<Vec<_>>());
}

// req: ENG-ANIM-023
#[test]
fn blended_walk_and_run_send_one_footstep_per_contact_while_their_weights_hover() {
    let mut rig = Rig::new(clip_set(), 1.6);
    // Footsteps per pass of the synced cycle, and the source of each.
    let mut passes: Vec<Vec<Arc<str>>> = vec![Vec::new()];
    let mut sources = std::collections::BTreeSet::new();
    let mut before = 0.0;
    for tick in 0..600 {
        let w = 0.5 + 0.05 * (TAU * 3.0 * tick as f32 * DT).sin();
        let blend = Request::blend(&[("walk", 1.0 - w), ("run", w)], Priority::LOW);
        rig.request(Layer::Base, blend);
        let events = rig.tick();
        let phase = rig.cue(Layer::Base, "walk").unwrap().time;
        if phase < before {
            passes.push(Vec::new());
        }
        before = phase;
        for e in events {
            if let PlaybackEvent::Clip { cue, event, .. } = e {
                sources.insert(cue);
                passes.last_mut().unwrap().push(event);
            }
        }
    }
    let last = passes.pop().unwrap();
    assert!(passes.len() >= 10, "{}", passes.len());
    for (i, pass) in passes.iter().enumerate() {
        let names: Vec<&str> = pass.iter().map(|e| &**e).collect();
        assert_eq!(names, ["foot_left", "foot_right"], "pass {i}");
    }
    assert!(last.len() <= 2);
    assert_eq!(
        sources.len(),
        2,
        "both cues sent events in some pass: {sources:?}"
    );
}

// req: ENG-ANIM-027
#[test]
fn requesting_walk_every_tick_neither_restarts_it_nor_its_crossfade() {
    let mut rig = Rig::new(clip_set(), 1.6);
    rig.request(
        Layer::Base,
        Request::cue("idle", Priority::LOW).with_crossfade(0.0),
    );
    rig.tick();
    let mut before: Option<f32> = None;
    for tick in 1..=600 {
        rig.request(Layer::Base, walk(Priority::LOW));
        rig.tick();
        let c = rig.cue(Layer::Base, "walk").unwrap();
        if let Some(before) = before {
            let step = (c.time - before + 1.0) % 1.0;
            assert!(
                (step - DT).abs() < 1e-4,
                "tick {tick}: {before} → {}",
                c.time
            );
        }
        before = Some(c.time);
        if tick >= 12 {
            assert_eq!(c.weight, 1.0, "tick {tick}");
        } else {
            assert!((c.weight - tick as f32 / 12.0).abs() < 1e-4, "tick {tick}");
        }
    }
}

// req: ENG-ANIM-028
#[test]
fn the_highest_priority_wins_a_layer_and_the_later_system_wins_a_tie() {
    for attack_first in [false, true] {
        let mut rig = Rig::new(clip_set(), 1.6);
        for _ in 0..30 {
            rig.request(Layer::Base, walk(Priority::LOW));
            rig.tick();
        }
        for tick in 1..=60 {
            let attack = Request::cue("attack", Priority::HIGH);
            if attack_first {
                rig.request(Layer::Base, attack);
                rig.request(Layer::Base, walk(Priority::LOW));
            } else {
                rig.request(Layer::Base, walk(Priority::LOW));
                rig.request(Layer::Base, attack);
            }
            rig.tick();
            assert_eq!(rig.requested(), [("attack", 1.0)]);
            assert!(rig.weight("attack") > 0.0, "tick {tick}");
        }
        rig.request(Layer::Base, walk(Priority::LOW));
        rig.tick();
        assert_eq!(rig.requested(), [("walk", 1.0)]);
    }
    for (first, second) in [("walk", "run"), ("run", "walk")] {
        let mut rig = Rig::new(clip_set(), 1.6);
        rig.request(Layer::Base, Request::cue(first, Priority::MEDIUM));
        rig.request(Layer::Base, Request::cue(second, Priority::MEDIUM));
        rig.tick();
        assert_eq!(rig.requested(), [(second, 1.0)]);
    }
}

// req: ENG-ANIM-029
#[test]
fn a_wave_that_doesn_t_loop_finishes_once_in_tick_60_and_holds_its_last_frame() {
    let mut rig = Rig::new(clip_set(), 1.6);
    let last = rig.sampled("wave", 1.0);
    let mut finished = Vec::new();
    for tick in 1..=120 {
        if tick == 1 {
            rig.request(Layer::Base, Request::cue("wave", Priority::MEDIUM));
        }
        for e in rig.tick() {
            if matches!(&e, PlaybackEvent::CueFinished { cue, layer: Layer::Base } if &**cue == "wave")
            {
                finished.push(tick);
            }
        }
        if tick > 60 {
            for (b, (g, l)) in rig.globals().iter().zip(&last).enumerate() {
                let d = position(g).distance(position(l));
                assert!(d <= 0.001, "tick {tick}, bone {b}: {d}");
            }
        }
    }
    assert_eq!(finished, [60]);
}

// req: ENG-ANIM-045
#[test]
fn an_upper_body_attack_changes_only_the_bones_of_its_mask() {
    let mut rig = Rig::new(clip_set(), 1.6);
    let mut plain = Rig::new(clip_set(), 1.6);
    let legs: Vec<usize> = [
        "pelvis", "thigh_l", "shin_l", "foot_l", "thigh_r", "shin_r", "foot_r",
    ]
    .iter()
    .map(|b| rig.bone(b))
    .collect();
    let arms: Vec<usize> = ["arm_l", "hand_l", "arm_r", "hand_r"]
        .iter()
        .map(|b| rig.bone(b))
        .collect();
    for tick in 1..=40 {
        for r in [&mut rig, &mut plain] {
            r.request(Layer::Base, Request::cue("run", Priority::LOW));
        }
        rig.request(Layer::UpperBody, Request::cue("attack", Priority::HIGH));
        rig.tick();
        plain.tick();
        let (with, without) = (rig.globals(), plain.globals());
        for &b in &legs {
            let d = position(&with[b]).distance(position(&without[b]));
            assert!(d <= 0.0001, "tick {tick}, bone {b}: {d}");
            assert!(with[b].abs_diff_eq(without[b], 1e-4));
        }
        if tick >= 12 {
            for &b in &arms {
                let d = position(&with[b]).distance(position(&without[b]));
                assert!(d > 0.001, "tick {tick}, bone {b}: {d}");
            }
        }
    }
}

// req: ENG-ANIM-046
#[test]
fn walk_and_run_at_half_weight_share_their_normalized_time_and_blend_evenly() {
    let mut rig = Rig::new(clip_set(), 1.6);
    for tick in 1..=600 {
        let blend = Request::blend(&[("walk", 0.5), ("run", 0.5)], Priority::LOW);
        rig.request(Layer::Base, blend);
        rig.tick();
        let walk = rig.cue(Layer::Base, "walk").unwrap().time / 1.0;
        let run = rig.cue(Layer::Base, "run").unwrap().time / 0.7;
        assert!((walk - run).abs() <= 0.001, "tick {tick}: {walk} {run}");
        let (a, b) = (rig.sample("walk", walk), rig.sample("run", walk * 0.7));
        let half: Vec<BonePose> = a
            .iter()
            .zip(&b)
            .map(|(a, b)| BonePose::blend(a, b, 0.5))
            .collect();
        let expected = bone_globals(rig.bound.bones(), &half);
        for (bone, (g, e)) in rig.globals().iter().zip(&expected).enumerate() {
            let d = position(g).distance(position(e));
            assert!(d <= 0.001, "tick {tick}, bone {bone}: {d}");
        }
    }
}

#[test]
fn a_request_that_would_make_a_fifth_cue_drops_the_lightest() {
    let mut rig = Rig::new(clip_set(), 1.6);
    for (i, cue) in ["idle", "walk", "run", "wave", "attack"].iter().enumerate() {
        rig.request(
            Layer::Base,
            Request::cue(cue, Priority::LOW).with_crossfade(1.0),
        );
        for _ in 0..=i {
            rig.tick();
        }
    }
    let cues: Vec<&str> = rig
        .animator
        .cues(Layer::Base)
        .iter()
        .map(|c| &*c.cue)
        .collect();
    assert_eq!(cues.len(), MAX_CUES, "{cues:?}");
    assert!(!cues.contains(&"idle"), "{cues:?}");
}

#[test]
fn a_clip_set_sharing_no_bones_with_a_skeleton_fails_to_bind() {
    let set = clip_set();
    let mut other = humanoid("bird.glb", 0.5);
    let bones: Vec<Bone> = other
        .bones
        .iter()
        .map(|b| Bone {
            name: format!("wing_{}", b.name),
            ..b.clone()
        })
        .collect();
    other.bones = bones.into();
    let err = Bound::new(&set, &humanoid("human.glb", 1.6), &other).unwrap_err();
    assert!(err.to_string().contains("humanoid") && err.to_string().contains("bird.glb"));
}

// req: ENG-ANIM-013
#[test]
fn an_event_at_time_0_is_sent_when_the_cue_starts_and_once_at_each_pass() {
    let mut tap = CueClip::looping(gait("tap", 0.5, 10.0));
    tap.events = vec![event("start", 0.0)];
    let mut rig = Rig::new(clip_set().with("tap", tap), 1.6);
    let mut ticks = Vec::new();
    for tick in 1..=120 {
        rig.request(Layer::Base, Request::cue("tap", Priority::LOW));
        let sent = rig
            .tick()
            .iter()
            .filter(|e| matches!(e, PlaybackEvent::Clip { .. }))
            .count();
        ticks.extend(std::iter::repeat_n(tick, sent));
    }
    assert_eq!(ticks, [1, 30, 60, 90, 120]);
}
