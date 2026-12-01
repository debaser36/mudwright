//! Clip sets from content: entities whose entries name a clip set animate, their sets reach the
//! animation resource once the clips have loaded, and a hot-reloaded set or base set plays its
//! new clips from the next tick with every animator's cues kept by name (ENG-ANIM, Animation
//! logic; Streaming, hot reload, and failures).

use std::time::{Duration, Instant};

use mudwright_assets::CookedAsset;
use mudwright_core::math::{Quat, Vec3};
use mudwright_core::serial::EntryRef;
use mudwright_ecs::{Entity, Transform};
use mudwright_physics::{Layers, NavAgent, PhysicsWorld, TileCoord};

use super::activity_tests::{phase, playing};
use super::clip_asset::cooked;
use super::system_tests::{SKIN, TICK, clip, floor};
use super::tests::humanoid;
use super::*;
use crate::ids::placed_id;
use crate::npc::tests::Sim;
use crate::physics::register_physics;
use crate::testkit::{place, within_budget};

/// The spine's index in the test skeleton.
const SPINE: usize = 1;

/// A clip `path` of `length` seconds that bends the spine about X by `angle` of the clip's
/// normalized time, cooked.
fn bent(path: &str, length: f32, angle: impl Fn(f32) -> f32) -> CookedAsset {
    let c = clip(path, length, &["spine"], |_, u| {
        (Quat::from_rotation_x(angle(u)), None)
    });
    cooked(path, &c)
}

/// The spine's bend about X in `e`'s last tick pose.
fn spine(s: &Sim, e: Entity) -> f32 {
    let pose = s.f.world.get::<TickPose>(e).unwrap();
    let q = pose.0.current[SPINE].rotation;
    2.0 * q.x.atan2(q.w)
}

/// The time and weight of `cue` on `e`'s layer, if it plays there.
fn cue(s: &Sim, e: Entity, layer: Layer, cue: &str) -> Option<(f32, f32)> {
    let a = s.f.world.get::<Animator>(e).unwrap();
    a.cues(layer)
        .iter()
        .find(|c| &*c.cue == cue)
        .map(|c| (c.time, c.weight))
}

/// The clip the animation resource's set `set` plays for `cue`.
fn clip_of(s: &Sim, set: &str, cue: &str) -> String {
    let anim = s.f.world.resource::<Animation>();
    anim.clip_set(set)
        .unwrap()
        .cue(cue)
        .unwrap()
        .clip
        .name
        .to_string()
}

/// One step 2 of the clip loads: what animators need is requested, loaded, and given.
fn load(s: &mut Sim, loads: &mut ClipLoads) {
    loads.step(&mut s.f.world, &mut s.f.assets, &s.f.streaming);
    s.f.settle();
    loads.step(&mut s.f.world, &mut s.f.assets, &s.f.streaming);
}

/// A world of `content` with physics over a floor and its navmesh, and animation, whose
/// package holds `clips`; its areas loaded and the player 6 m from the inn's bench.
fn world(content: &str, clips: Vec<CookedAsset>) -> Sim {
    let mut s = Sim::packaged(
        content,
        |w, b| {
            let mut p = PhysicsWorld::new(Layers::new(), TICK);
            floor(&mut p);
            for (x, z) in [(-1, -1), (-1, 0), (0, -1), (0, 0)] {
                let input = p.tile_input(TileCoord { x, z }, NavAgent::default());
                p.insert_tile(input.build().unwrap()).unwrap();
            }
            register_physics(w, b, p);
            register_animation(w, b);
        },
        clips,
        false,
    );
    s.f.update(0.0);
    s.f.settle();
    s.player(Vec3::new(0.0, SKIN, 10.0));
    s
}

/// The inn: a patron seated on its bench from midnight, whose clip set plays `seated` as its
/// seated loop.
fn inn(seated: &str) -> String {
    let entities = "{ id = \"bench\", position = [0, 0, 4], rotation = [0, 90, 0] }, \
         { id = \"b\", position = [0, 0, 4], defines = \"patron\", roles = { seat = \"bench\" } }";
    format!(
        r#"{}
[[clip_set]]
id = "patron"
mesh = "bodies/patron"
cues = {{ idle = {{ clip = "anims/patron#idle" }}, sit_down = {{ clip = "anims/patron#sit_down", loop = false }}, sit_loop = {{ clip = "{seated}" }}, stand_up = {{ clip = "anims/patron#stand_up", loop = false }} }}

[[character]]
id = "patron"
name = "Patron"
body = "bodies/patron"
clip_set = "patron"

[[character.plans]]
id = "normal"
periods = [{{ at = "00:00", role = "seat", activity = "sit" }}]

{}"#,
        super::activity_tests::SIT,
        place("inn", 0.0, "load_distance = 50\n", entities, "tex/other")
    )
}

/// The inn's clips: the seated loop holds the spine bent by 0.2 rad, and the swapped one bends
/// it from 0.4 to 0.8 rad over its 2 s.
fn inn_clips() -> Vec<CookedAsset> {
    vec![
        bent("anims/patron#idle", 1.0, |_| 0.0),
        bent("anims/patron#sit_down", 1.0, |_| 0.1),
        bent("anims/patron#sit_loop", 2.0, |_| 0.2),
        bent("anims/patron#sit_loop_b", 2.0, |u| 0.4 + 0.4 * u),
        bent("anims/patron#stand_up", 1.0, |_| 0.1),
    ]
}

// req: ENG-ANIM-020
#[test]
fn a_seated_npc_plays_its_swapped_seated_clip_at_the_same_cue_time_without_standing_up() {
    let mut s = world(&inn("anims/patron#sit_loop"), inn_clips());
    let mut loads = ClipLoads::new();
    load(&mut s, &mut loads);
    let b = s.live(placed_id("inn", "b"));
    assert_eq!(
        &*s.f.world.get::<Animator>(b).unwrap().clip_set,
        "patron",
        "its animator comes from its entry"
    );
    s.f.world
        .insert(b, AnimatedSkeleton(humanoid("bodies/patron", 1.6)));
    s.ticks(90);
    assert_eq!(phase(&s, b), Some(ActivityPhase::Loop));
    assert_eq!(playing(&s, b).as_deref(), Some("sit_loop"));
    assert!((spine(&s, b) - 0.2).abs() < 1e-3, "{}", spine(&s, b));
    let (before, _) = cue(&s, b, Layer::Base, "sit_loop").unwrap();
    assert!(before > 1.0, "{before}");

    // The seated clip swapped in the clip set's source: the reload job validates the edited
    // content, step 2 applies it and loads the new clip, and the next tick plays it.
    let start = Instant::now();
    s.reload(&inn("anims/patron#sit_loop_b"));
    load(&mut s, &mut loads);
    s.tick();
    within_budget(
        "the swapped seated clip playing",
        start.elapsed(),
        Duration::from_secs(2),
    );
    assert_eq!(clip_of(&s, "patron", "sit_loop"), "anims/patron#sit_loop_b");
    let (time, weight) = cue(&s, b, Layer::Base, "sit_loop").unwrap();
    assert!(
        (time - (before + TICK)).abs() < 1e-4,
        "{before} then {time}"
    );
    assert_eq!(weight, 1.0);
    let want = 0.4 + 0.4 * time / 2.0;
    assert!(
        (spine(&s, b) - want).abs() < 2e-3,
        "{} for {want}",
        spine(&s, b)
    );
    // It stays seated.
    for _ in 0..30 {
        s.tick();
        assert_eq!(phase(&s, b), Some(ActivityPhase::Loop));
        assert_eq!(playing(&s, b).as_deref(), Some("sit_loop"));
        let (time, _) = cue(&s, b, Layer::Base, "sit_loop").unwrap();
        let want = 0.4 + 0.4 * time / 2.0;
        assert!(
            (spine(&s, b) - want).abs() < 2e-3,
            "{} for {want}",
            spine(&s, b)
        );
    }
}

/// A walker's clip set: `walk` and `wave` from `walk` and `wave`, and `breathe` on the additive
/// layer.
fn walker(walk: &str, wave: bool) -> String {
    let wave = if wave {
        ", wave = { clip = \"anims/walker#wave\" }"
    } else {
        ""
    };
    format!(
        r#"[[clip_set]]
id = "walker"
mesh = "bodies/walker"
cues = {{ walk = {{ clip = "{walk}" }}, breathe = {{ clip = "anims/walker#breathe" }}{wave} }}

[[character]]
id = "walker"
name = "Walker"
body = "bodies/walker"
clip_set = "walker"

{}"#,
        place("inn", 0.0, "load_distance = 50\n", "", "tex/other")
    )
}

/// Spawns an entity from the character entry `id` during play, fully simulated from its first
/// tick.
fn spawn(s: &mut Sim, id: &str) -> Entity {
    let entry = EntryRef {
        kind: crate::define::CHARACTER_KIND.to_owned(),
        id: id.to_owned(),
    };
    let mut next = 1000;
    let mut ids = || {
        next += 1;
        next
    };
    let at = Transform::from_translation(Vec3::new(2.0, SKIN, 0.0));
    let (_, e) =
        s.f.streaming
            .spawn_defined(&mut s.f.world, &mut ids, &entry, at)
            .unwrap();
    s.f.world.insert(e, crate::npc::FullySimulated);
    e
}

fn request(s: &Sim, e: Entity, layer: Layer, cue: &str) {
    s.f.world
        .get_mut::<Animator>(e)
        .unwrap()
        .request(layer, Request::cue(cue, Priority::HIGH));
}

// req: ENG-ANIM-020
#[test]
fn a_reloaded_set_keeps_cues_by_name_clamps_a_shortened_clip_and_drops_a_removed_cue() {
    let clips = vec![
        bent("anims/walker#walk", 1.0, |_| 0.1),
        bent("anims/walker#walk_short", 0.5, |_| 0.3),
        bent("anims/walker#wave", 1.0, |_| 0.0),
        bent("anims/walker#breathe", 2.0, |_| 0.0),
    ];
    let mut s = world(&walker("anims/walker#walk", true), clips);
    let w = spawn(&mut s, "walker");
    let mut loads = ClipLoads::new();
    load(&mut s, &mut loads);
    for _ in 0..54 {
        request(&s, w, Layer::Base, "walk");
        request(&s, w, Layer::UpperBody, "wave");
        request(&s, w, Layer::Additive, "breathe");
        s.tick();
    }
    let (walked, _) = cue(&s, w, Layer::Base, "walk").unwrap();
    assert!((walked - 0.9).abs() < 1e-3, "{walked}");
    let (breathed, _) = cue(&s, w, Layer::Additive, "breathe").unwrap();

    // `walk` now plays a 0.5 s clip, and the set no longer has `wave`.
    s.reload(&walker("anims/walker#walk_short", false));
    load(&mut s, &mut loads);
    request(&s, w, Layer::Base, "walk");
    s.tick();
    assert_eq!(clip_of(&s, "walker", "walk"), "anims/walker#walk_short");
    let a = s.f.world.get::<Animator>(w).unwrap();
    // `walk` kept its place: clamped to its new clip's end, it wrapped in the tick.
    assert_eq!(a.cues(Layer::Base).len(), 1);
    assert_eq!(a.requested(Layer::Base).len(), 1);
    let (time, weight) = cue(&s, w, Layer::Base, "walk").unwrap();
    assert!((time - TICK).abs() < 1e-4, "{time}");
    assert_eq!(weight, 1.0);
    // The removed `wave` is gone, and its layer waits for the next request.
    assert!(a.cues(Layer::UpperBody).is_empty());
    assert!(a.requested(Layer::UpperBody).is_empty());
    // The unchanged `breathe` went on from where it was.
    let (time, _) = cue(&s, w, Layer::Additive, "breathe").unwrap();
    assert!(
        (time - (breathed + TICK)).abs() < 1e-4,
        "{breathed} then {time}"
    );
}

/// A humanoid set whose `idle` is `idle`, and an orc set extending it that overrides `walk`,
/// which the grunt's entry names.
fn orcs(idle: &str) -> String {
    format!(
        r#"[[clip_set]]
id = "humanoid"
mesh = "bodies/human"
cues = {{ idle = {{ clip = "{idle}" }}, walk = {{ clip = "anims/human#walk" }} }}

[[clip_set]]
id = "orc"
extends = "humanoid"
cues = {{ walk = {{ clip = "anims/orc#walk" }} }}

[[character]]
id = "grunt"
name = "Grunt"
body = "bodies/human"
clip_set = "orc"

{}"#,
        place("inn", 0.0, "load_distance = 50\n", "", "tex/other")
    )
}

/// Ticks `e` for half a second requesting `cue` on its base layer, past any crossfade.
fn play(s: &mut Sim, e: Entity, cue: &str) {
    for _ in 0..30 {
        request(s, e, Layer::Base, cue);
        s.tick();
    }
}

// req: ENG-ANIM-048
#[test]
fn a_spawned_orc_plays_the_orc_walk_and_the_humanoid_idle_and_a_reloaded_humanoid_idle() {
    let clips = vec![
        bent("anims/human#idle", 1.0, |_| 0.1),
        bent("anims/human#idle_tired", 1.0, |_| 0.15),
        bent("anims/human#walk", 1.0, |_| 0.25),
        bent("anims/orc#walk", 1.0, |_| 0.3),
    ];
    let mut s = world(&orcs("anims/human#idle"), clips);
    let grunt = spawn(&mut s, "grunt");
    assert_eq!(&*s.f.world.get::<Animator>(grunt).unwrap().clip_set, "orc");
    s.f.world
        .insert(grunt, AnimatedSkeleton(humanoid("bodies/human", 1.6)));
    let mut loads = ClipLoads::new();
    load(&mut s, &mut loads);
    play(&mut s, grunt, "idle");
    assert!((spine(&s, grunt) - 0.1).abs() < 1e-3, "the humanoid idle");
    play(&mut s, grunt, "walk");
    assert!((spine(&s, grunt) - 0.3).abs() < 1e-3, "the orc walk");

    // A change to the humanoid `idle` reaches the orc on hot reload.
    s.reload(&orcs("anims/human#idle_tired"));
    load(&mut s, &mut loads);
    assert_eq!(clip_of(&s, "orc", "idle"), "anims/human#idle_tired");
    assert_eq!(clip_of(&s, "orc", "walk"), "anims/orc#walk");
    play(&mut s, grunt, "idle");
    assert!((spine(&s, grunt) - 0.15).abs() < 1e-3, "the tired idle");
    play(&mut s, grunt, "walk");
    assert!((spine(&s, grunt) - 0.3).abs() < 1e-3, "still the orc walk");
}

/// A set no animator plays isn't requested, and one whose clips are still loading isn't given
/// yet.
#[test]
fn a_set_reaches_the_animation_resource_once_an_animator_plays_it_and_its_clips_loaded() {
    let clips = vec![
        bent("anims/walker#walk", 1.0, |_| 0.1),
        bent("anims/walker#breathe", 2.0, |_| 0.0),
        bent("anims/walker#wave", 1.0, |_| 0.0),
    ];
    let mut s = world(&walker("anims/walker#walk", true), clips);
    let mut loads = ClipLoads::new();
    // No animator plays it: nothing is requested.
    loads.step(&mut s.f.world, &mut s.f.assets, &s.f.streaming);
    assert!(
        s.f.world
            .resource::<Animation>()
            .clip_set("walker")
            .is_none()
    );
    let w = spawn(&mut s, "walker");
    loads.step(&mut s.f.world, &mut s.f.assets, &s.f.streaming);
    assert!(
        s.f.world
            .resource::<Animation>()
            .clip_set("walker")
            .is_none(),
        "its clips are loading"
    );
    s.f.settle();
    loads.step(&mut s.f.world, &mut s.f.assets, &s.f.streaming);
    assert_eq!(clip_of(&s, "walker", "walk"), "anims/walker#walk");
    let id = mudwright_assets::AssetRef::parse("anims/walker#walk")
        .unwrap()
        .id();
    assert_ne!(s.f.assets.state(id), mudwright_assets::AssetState::Loading);
    assert!(s.f.world.get::<Animator>(w).is_some());
}
