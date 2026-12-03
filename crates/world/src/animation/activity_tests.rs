//! Activities: NPCs that walk to their benches and sit, spawn sitting, switch simulation level
//! halfway through sitting down, and play variations of a loop, through the routine walk.

use std::sync::Arc;

use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{Entity, Phase, Transform};
use mudwright_physics::{Layers, MovementIntent, NavAgent, PhysicsWorld, TileCoord};

use super::system_tests::{SKIN, TICK, clip, floor};
use super::tests::humanoid;
use super::*;
use crate::ids::placed_id;
use crate::npc::tests::Sim;
use crate::npc::{FullySimulated, RoutineState, SimSettings};
use crate::physics::{NavTarget, Physics, register_physics};
use crate::random::SimRandom;
use crate::testkit::place;

pub(super) const SIT: &str = r#"[[activity]]
id = "sit"
enter = "sit_down"
loop = "sit_loop"
exit = "stand_up"
"#;

const ROUTINE: &str = r#"
[[activity]]
id = "stand"
loop = "idle"

[[activity]]
id = "sweep"
loop = "sweep"
variations = [{ cue = "scratch" }, { cue = "stretch" }]
variation_interval = [8, 20]

[[character]]
id = "patron"
name = "Patron"
body = "bodies/patron"

[[character.plans]]
id = "normal"
periods = [
  { at = "06:00", role = "door", activity = "stand" },
  { at = "12:00", role = "seat", activity = "sit" },
]

[[character]]
id = "sweeper"
name = "Sweeper"
body = "bodies/sweeper"

[[character.plans]]
id = "normal"
periods = [{ at = "00:00", role = "spot", activity = "sweep" }]

"#;

/// The bench at the origin faces −X: an NPC sitting down moves 0.4 m that way.
const SEATED: Vec3 = Vec3::new(-0.4, 0.0, 0.0);
/// The door the walker leaves at 12:00, 6 m from the bench.
const DOOR: Vec3 = Vec3::new(-6.0, 0.0, 0.0);

/// The inn: a door, a bench facing −X, a second bench 4 m off, and a spot to sweep; the
/// walker `a` and the patron `b` already on its bench, and a sweeper.
fn content(sit: &str) -> String {
    let entities = "{ id = \"door\", position = [-6, 0, 0] }, \
         { id = \"bench\", position = [0, 0, 0], rotation = [0, 90, 0] }, \
         { id = \"bench_b\", position = [0, 0, 4], rotation = [0, 90, 0] }, \
         { id = \"spot\", position = [5, 0, -5], rotation = [0, 180, 0] }, \
         { id = \"a\", position = [-6, 0, 0], defines = \"patron\", roles = { door = \"door\", seat = \"bench\" } }, \
         { id = \"b\", position = [0, 0, 4], defines = \"patron\", roles = { door = \"bench_b\", seat = \"bench_b\" } }, \
         { id = \"s\", position = [5, 0, -5], defines = \"sweeper\", roles = { spot = \"spot\" } }";
    format!(
        "{sit}{ROUTINE}{}",
        place("inn", 0.0, "load_distance = 50\n", entities, "tex/other")
    )
}

/// The patron's clip set: `idle`; `walk` at 1.4 m/s, which sends `foot_left` twice a pass;
/// `sit_down`, a 1 s root-motion clip whose pelvis moves 0.4 m forward; `sit_loop`; a 1 s
/// `stand_up`; and the sweeper's `sweep` with its variations `scratch` and `stretch`.
pub(super) fn set() -> ClipSet {
    let still =
        |name: &str, length: f32| clip(name, length, &["pelvis"], |_, _| (Quat::IDENTITY, None));
    let mut walk = CueClip::looping(still("walk", 1.0));
    walk.speed = Some(1.4);
    walk.events = [0.25, 0.75]
        .map(|time| ClipEvent {
            name: "foot_left".into(),
            time,
        })
        .to_vec();
    let sit_down = clip("sit_down", 1.0, &["pelvis"], |_, u| {
        let ease = u * u * (3.0 - 2.0 * u);
        (Quat::IDENTITY, Some(Vec3::new(0.0, 0.848, -0.4 * ease)))
    });
    let mut sit_down = CueClip::once(sit_down);
    sit_down.root_motion = true;
    ClipSet::new("patron", "humanoid.glb")
        .with("idle", CueClip::looping(still("idle", 1.0)))
        .with("walk", walk)
        .with("sit_down", sit_down)
        .with("sit_loop", CueClip::looping(still("sit_loop", 2.0)))
        .with("sit_loop_2", CueClip::looping(still("sit_loop_2", 3.0)))
        .with("stand_up", CueClip::once(still("stand_up", 1.0)))
        .with("sweep", CueClip::looping(still("sweep", 2.0)))
        .with("scratch", CueClip::once(still("scratch", 1.5)))
        .with("stretch", CueClip::once(still("stretch", 2.5)))
}

/// The clip events sent, by entity.
#[derive(Default)]
struct Sent(Vec<(Entity, Arc<str>)>);

/// The inn at 12:00 with physics over a floor, its navmesh, and animation; with `player`,
/// the player stands 10 m off, so the NPCs near it are fully simulated, and without one every
/// NPC is reduced. `time` runs before the first tick.
fn inn(sit: &str, player: bool, time: (u64, u64)) -> Sim {
    inn_with(sit, player, time, set())
}

/// As [`inn`], with the patron's clip set `set`.
pub(super) fn inn_with(sit: &str, player: bool, time: (u64, u64), set: ClipSet) -> Sim {
    let mut s = inn_world(sit, set);
    s.set_time(time.0, time.1);
    s.f.update(0.0);
    s.f.settle();
    if player {
        s.player(Vec3::new(0.0, SKIN, 10.0));
    }
    for name in ["a", "b", "s"] {
        let e = s.live(placed_id("inn", name));
        s.f.world.insert(e, Animator::new("patron"));
        s.f.world
            .insert(e, AnimatedSkeleton(humanoid("humanoid.glb", 1.6)));
    }
    s
}

/// The inn before its area spawns: physics over a floor, its navmesh, and animation with the
/// patron's clip set `set`, with the clip events recorded.
pub(super) fn inn_world(sit: &str, set: ClipSet) -> Sim {
    let s = Sim::with(&content(sit), |w, b| {
        let mut p = PhysicsWorld::new(Layers::new(), TICK);
        floor(&mut p);
        for (x, z) in [(-1, -1), (-1, 0), (0, -1), (0, 0)] {
            let input = p.tile_input(TileCoord { x, z }, NavAgent::default());
            p.insert_tile(input.build().unwrap()).unwrap();
        }
        register_physics(w, b, p);
        register_animation(w, b);
        w.insert_resource(Sent::default());
        b.add(Phase::PostTick, "record_clip_events", |world, cx| {
            let sent: Vec<(Entity, Arc<str>)> = cx
                .read_events::<ClipEventSent>(world)
                .iter()
                .map(|e| (e.entity, Arc::clone(&e.event)))
                .collect();
            world.resource_mut::<Sent>().0.extend(sent);
        });
    });
    s.f.world.resource_mut::<Animation>().insert_clip_set(set);
    s
}

pub(super) fn npc(s: &Sim, name: &str) -> Entity {
    s.live(placed_id("inn", name))
}

/// The cue the base layer's request plays, if one.
pub(super) fn playing(s: &Sim, e: Entity) -> Option<String> {
    let a = s.f.world.get::<Animator>(e).unwrap();
    a.requested(Layer::Base).first().map(|(c, _)| c.to_string())
}

pub(super) fn phase(s: &Sim, e: Entity) -> Option<ActivityPhase> {
    let state = s.f.world.get::<RoutineState>(e).unwrap();
    state.doing.as_ref().map(|d| d.phase)
}

fn flat(a: Vec3, b: Vec3) -> f32 {
    (a - b).with_y(0.0).length()
}

/// What one NPC's run to its bench showed.
#[derive(Debug, Default)]
struct Run {
    /// The cues its base layer played, in order, each once.
    cues: Vec<String>,
    /// The tick in which `sit_loop` started.
    seated: Option<usize>,
    /// Ticks in which `sit_down` played while it had a navigation target, a crowd agent, or a
    /// velocity in its intent.
    steered: usize,
}

/// Ticks `s` for `seconds` and records what `e` played, switching its simulation level in
/// tick `switch` if one is given.
fn run(s: &mut Sim, e: Entity, seconds: usize, switch: Option<usize>) -> Run {
    let mut out = Run::default();
    for t in 0..seconds * 60 {
        if switch == Some(t) {
            if s.f.world.has::<FullySimulated>(e) {
                // With no budget, selection keeps it reduced.
                s.f.world.resource_mut::<SimSettings>().budget = 0;
                s.f.world.remove::<FullySimulated>(e);
            } else {
                s.f.world.insert(e, FullySimulated);
            }
        }
        s.tick();
        let Some(cue) = playing(s, e) else {
            continue;
        };
        if out.cues.last() != Some(&cue) {
            if cue == "sit_loop" && out.seated.is_none() {
                out.seated = Some(t);
            }
            out.cues.push(cue.clone());
        }
        if cue == "sit_down" {
            let w = &s.f.world;
            let agent = w.resource::<Physics>().nav_state(e).is_some();
            let moving = w
                .get::<MovementIntent>(e)
                .is_some_and(|i| i.velocity != Vec3::ZERO);
            if w.has::<NavTarget>(e) || agent || moving {
                out.steered += 1;
            }
        }
    }
    out
}

// req: ENG-ANIM-011
#[test]
fn an_npc_that_walks_to_its_bench_sits_down_first_and_one_spawned_on_it_starts_seated() {
    let mut s = inn(SIT, true, (12, 0));
    let (a, b) = (npc(&s, "a"), npc(&s, "b"));
    assert!(s.at(placed_id("inn", "a")).distance(DOOR) < 0.01);
    s.tick();
    // Spawned on its bench in the period that sits, the patron is in the loop at once.
    assert_eq!(playing(&s, b).as_deref(), Some("sit_loop"));
    assert_eq!(phase(&s, b), Some(ActivityPhase::Loop));
    // The walker walks to its bench, then sits down, then sits.
    let walked = run(&mut s, a, 12, None);
    let seq: Vec<&str> = walked.cues.iter().map(String::as_str).collect();
    let down = seq.iter().position(|c| *c == "sit_down").expect("sat down");
    assert!(seq[..down].contains(&"walk"), "{seq:?}");
    assert_eq!(seq[down + 1..], ["sit_loop"], "{seq:?}");
    assert_eq!(phase(&s, a), Some(ActivityPhase::Loop));
    let state = s.f.world.get::<RoutineState>(a).unwrap().clone();
    assert!(state.at_rest);
    assert_eq!(state.activity.as_deref(), Some("sit"));
    // The one on the bench never stood up.
    assert_eq!(playing(&s, b).as_deref(), Some("sit_loop"));
}

// req: ENG-ANIM-032
#[test]
fn a_root_motion_sit_down_moves_the_npc_onto_the_bench_with_no_crowd_steering_it() {
    let mut s = inn(SIT, true, (12, 0));
    let a = npc(&s, "a");
    let walked = run(&mut s, a, 12, None);
    assert!(walked.seated.is_some(), "{walked:?}");
    assert_eq!(walked.steered, 0, "{walked:?}");
    let at = s.at(placed_id("inn", "a"));
    assert!(flat(at, SEATED) < 0.02, "at {at}");
    // It sits facing the bench's facing.
    let facing = s.f.world.get::<Transform>(a).unwrap().rotation * Vec3::NEG_Z;
    assert!(
        facing.angle_between(Vec3::NEG_X).to_degrees() < 3.0,
        "{facing}"
    );
}

// req: ENG-ANIM-050
#[test]
fn a_reduced_npc_sits_down_on_the_clock_of_a_fully_simulated_one_and_sends_no_steps() {
    let mut full = inn(SIT, true, (12, 0));
    let mut reduced = inn(SIT, false, (12, 0));
    let (fa, ra) = (npc(&full, "a"), npc(&reduced, "a"));
    let f = run(&mut full, fa, 12, None);
    assert!(full.f.world.has::<FullySimulated>(fa));
    let r = run(&mut reduced, ra, 12, None);
    assert!(!reduced.f.world.has::<FullySimulated>(ra));
    let (fs, rs) = (f.seated.unwrap(), r.seated.unwrap());
    // Both reach the loop on one clock, within 250 ms, and on one spot, within 2 cm.
    assert!(fs.abs_diff(rs) <= 15, "full {fs}, reduced {rs}");
    let (pf, pr) = (
        full.at(placed_id("inn", "a")),
        reduced.at(placed_id("inn", "a")),
    );
    assert!(flat(pf, pr) < 0.02, "full {pf}, reduced {pr}");
    let steps = |s: &Sim, e: Entity| {
        s.f.world
            .resource::<Sent>()
            .0
            .iter()
            .filter(|(by, name)| *by == e && &**name == "foot_left")
            .count()
    };
    assert!(steps(&full, fa) > 0);
    assert_eq!(steps(&reduced, ra), 0);

    // Switched halfway through the 1 s `sit_down`, either way, each finishes it and reaches
    // the loop on the same spot.
    let halfway = fs - 30;
    for player in [true, false] {
        let mut s = inn(SIT, player, (12, 0));
        let e = npc(&s, "a");
        let r = run(&mut s, e, 12, Some(halfway));
        assert!(r.seated.is_some(), "{r:?}");
        let seq: Vec<&str> = r.cues.iter().map(String::as_str).collect();
        assert_eq!(&seq[seq.len() - 2..], ["sit_down", "sit_loop"], "{seq:?}");
        assert_eq!(s.f.world.has::<FullySimulated>(e), !player);
        let at = s.at(placed_id("inn", "a"));
        assert!(
            flat(at, pf) < 0.02,
            "switched from {player}: {at} against {pf}"
        );
    }
}

/// The cues the sweeper plays in an hour from `seed`, with the ticks they start in.
fn sweep(seed: u64) -> Vec<(usize, String)> {
    let mut s = inn(SIT, true, (12, 0));
    s.f.world.insert_resource(SimRandom::seeded(seed));
    let e = npc(&s, "s");
    let mut out = Vec::new();
    let mut last = None;
    for t in 0..3600 * 60 {
        s.tick();
        let cue = playing(&s, e);
        if cue != last {
            if let Some(c) = &cue {
                out.push((t, c.clone()));
            }
            last = cue;
        }
    }
    out
}

// req: ENG-ANIM-047
#[test]
fn variations_replace_the_loop_at_intervals_from_their_range_by_the_simulations_generator() {
    // The second run with the same seed goes beside the first.
    let second = std::thread::spawn(|| sweep(11));
    let first = sweep(11);
    assert_eq!(first[0], (0, "sweep".to_owned()));
    let mut counts = [0usize; 2];
    let mut gaps = Vec::new();
    for pair in first.windows(2) {
        let ((t0, c0), (t1, c1)) = (&pair[0], &pair[1]);
        match (c0.as_str(), c1.as_str()) {
            ("sweep", v) => {
                let i = ["scratch", "stretch"].iter().position(|n| *n == v).unwrap();
                counts[i] += 1;
                // The first gap counts from the start of the loop.
                gaps.push((t1 - t0) as f32 / 60.0);
            }
            (_, "sweep") => {}
            other => panic!("{other:?}"),
        }
    }
    let total = counts[0] + counts[1];
    assert!(total > 150, "{counts:?}");
    for g in &gaps {
        assert!((8.0..=20.0).contains(g), "a gap of {g} s");
    }
    for c in counts {
        let share = c as f32 / total as f32;
        assert!((0.4..=0.6).contains(&share), "{counts:?}");
    }
    assert_eq!(second.join().unwrap(), first);
    assert_ne!(
        sweep_start(12),
        first[..8],
        "another seed, another sequence"
    );
}

// req: ENG-ANIM-038
#[test]
fn a_hot_reloaded_activity_keeps_the_npc_in_its_loop_with_the_new_cue() {
    let mut s = inn(SIT, true, (12, 0));
    let a = npc(&s, "a");
    let walked = run(&mut s, a, 12, None);
    assert!(walked.seated.is_some());
    s.reload(&content(&SIT.replace("\"sit_loop\"", "\"sit_loop_2\"")));
    let after = run(&mut s, a, 2, None);
    assert_eq!(after.cues, ["sit_loop_2"], "{after:?}");
    assert_eq!(phase(&s, a), Some(ActivityPhase::Loop));
}

#[test]
fn a_detained_npc_keeps_sitting_until_asked_to_stand_and_the_period_end_stands_it_up() {
    let mut s = inn(SIT, true, (12, 0));
    let a = npc(&s, "a");
    run(&mut s, a, 12, None);
    s.f.world.insert(a, crate::npc::Detained);
    let held = run(&mut s, a, 2, None);
    assert_eq!(held.cues, ["sit_loop"], "{held:?}");
    assert_eq!(playing(&s, a).as_deref(), Some("sit_loop"));
    end_activity(&s.f.world, a);
    let stood = run(&mut s, a, 3, None);
    assert_eq!(stood.cues.first().map(String::as_str), Some("stand_up"));
    assert_eq!(phase(&s, a), None);
    // Released, it sits down again; at 06:00 its period ends, and it stands and walks off.
    s.f.world.remove::<crate::npc::Detained>(a);
    let again = run(&mut s, a, 4, None);
    assert!(again.cues.contains(&"sit_down".to_owned()), "{again:?}");
    s.set_time(6, 0);
    let left = run(&mut s, a, 4, None);
    assert_eq!(
        left.cues.first().map(String::as_str),
        Some("stand_up"),
        "{left:?}"
    );
    assert!(s.f.world.get::<NavTarget>(a).is_some());
    assert!(flat(s.at(placed_id("inn", "a")), SEATED) > 0.5);
}

/// The first 8 cues of a sweep from `seed`, within 3 minutes.
fn sweep_start(seed: u64) -> Vec<(usize, String)> {
    let mut s = inn(SIT, true, (12, 0));
    s.f.world.insert_resource(SimRandom::seeded(seed));
    let e = npc(&s, "s");
    let mut out = Vec::new();
    let mut last = None;
    for t in 0..180 * 60 {
        s.tick();
        let cue = playing(&s, e);
        if cue != last {
            out.extend(cue.clone().map(|c| (t, c)));
            last = cue;
        }
    }
    out.truncate(8);
    out
}

// req: ENG-ANIM-019
#[test]
fn an_npc_whose_sit_down_clip_is_corrupt_reaches_its_loop_within_1_s_and_a_tick() {
    // `sit_down`'s clip is an invalid glTF animation, which loads as the placeholder.
    let (_assets, _handles, corrupt) = super::clip_asset_tests::failed_walk();
    let mut sit_down = CueClip::once(corrupt);
    sit_down.root_motion = true;
    let mut s = inn_with(SIT, true, (12, 0), set().with("sit_down", sit_down));
    let a = npc(&s, "a");
    let (mut started, mut seated) = (None, None);
    for t in 0..12 * 60 {
        s.tick();
        match playing(&s, a).as_deref() {
            Some("sit_down") if started.is_none() => started = Some(t),
            Some("sit_loop") => {
                seated = Some(t);
                break;
            }
            _ => {}
        }
    }
    let started = started.expect("it never sat down");
    let seated = seated.expect("it never reached the loop");
    // The placeholder is 1 s long: it plays it out, then the loop starts.
    assert!(
        (59..=61).contains(&(seated - started)),
        "the loop started {} ticks after sit_down",
        seated - started
    );
    assert_eq!(phase(&s, a), Some(ActivityPhase::Loop));
}
