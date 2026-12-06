use std::sync::Arc;

use mudwright_audio::{Audio, Listener, MixConfig, Mixer, SoundData, SoundSource};
use mudwright_content::{LogicRegistry, RunValue};
use mudwright_core::math::Vec3;
use mudwright_ecs::{
    Phase, Schedule, ScheduleBuilder, Transform, World, add_transform_propagation,
};

use super::*;
use crate::dialogue::{Shown, pick_choice, shown};
use crate::effects::LogicFns;
use crate::ids::placed_id;
use crate::npc::tests::Sim;
use crate::sound_event::define_sound_events;
use crate::surface_sound::SurfaceSound;
use crate::testkit::{place, validate_content};

/// A mono sound of 2 s.
fn sound(_: &str) -> Option<SoundSource> {
    Some(SoundSource::from(Arc::new(
        SoundData::new(48_000, 1, vec![8_000; 96_000]).unwrap(),
    )))
}

const SOUNDS: &str = r#"
[[sound_event]]
id = "chime"
sounds = [{ sound = "audio/chime.wav" }]
bus = "ui"

[[sound_event]]
id = "bell"
sounds = [{ sound = "audio/bell.wav" }]
spatial = { min = 2, max = 30 }
"#;

const SMITH: &str = r#"
[[character]]
id = "smith"
name = "Smith"
body = "bodies/smith"
"#;

/// The audio crate's halves with the content's sound events, the listener at the origin.
fn audio(entries: &[&mudwright_content::Checked]) -> (Audio, Mixer) {
    let (mut audio, mixer) = Audio::open(MixConfig::default());
    define_sound_events(&mut audio, entries.iter().copied(), &mut sound);
    audio.set_listener(Listener::default());
    (audio, mixer)
}

/// The positioned voices playing, by where they play.
fn positioned(audio: &Audio) -> Vec<Vec3> {
    audio.world_sounds().map(|w| w.at).collect()
}

// req: ENG-AUD-028
#[test]
fn a_dialogue_plays_a_sound_without_a_position_at_its_speaker_and_at_a_placed_marker() {
    let dialogue = r#"dialogue ring
topic bells for smith
  menu "Ring"
  do play_sound(chime)
  do play_sound_at(bell, speaker)
  do play_sound_at(bell, home#spot)
  speaker: Rung.
"#;
    let people = place(
        "home",
        0.0,
        "",
        "{ id = \"s\", position = [3, 0, 0], defines = \"smith\" }, { id = \"spot\", position = [0, 1, 5] }",
        "tex/other",
    );
    let mut s = Sim::new(&format!("{SMITH}{SOUNDS}{people}\n#!dlg\n{dialogue}"));
    s.f.update(0.0);
    s.f.settle();
    s.player(Vec3::ZERO);
    s.f.world.insert_resource(SoundQueue::default());
    let entries: Vec<_> = s.f.all.values().collect();
    let (mut audio, _mixer) = audio(&entries);
    let mut sounds = Sounds::new();

    let smith = placed_id("home", "s");
    s.effect("start_conversation", vec![RunValue::Entity(smith)]);
    s.tick();
    let ring = match shown(&s.f.world) {
        Shown::Menu(items, _) => items.iter().position(|(t, _)| t == "Ring").unwrap(),
        other => panic!("not at the menu: {other:?}"),
    };
    pick_choice(&s.f.world, ring);
    s.tick();
    s.tick();
    assert!(matches!(shown(&s.f.world), Shown::Line { .. }));
    // Nothing plays before step 6, and nothing in the simulation saw the plays.
    assert_eq!(audio.live_voices(), 0);
    assert_eq!(s.f.world.resource::<SoundQueue>().len(), 3);

    sounds.update(&s.f.world, 1.0, &mut audio);
    assert_eq!(audio.live_voices(), 3);
    let at = positioned(&audio);
    assert_eq!(at.len(), 2, "the chime plays without a position: {at:?}");
    for target in [s.at(smith), s.at(placed_id("home", "spot"))] {
        assert!(
            at.iter().any(|p| p.distance(target) < 0.1),
            "nothing at {target}: {at:?}"
        );
    }
    assert!(s.f.world.resource::<SoundQueue>().is_empty());
}

// req: ENG-AUD-028
#[test]
fn play_sound_at_an_entity_that_isnt_spawned_plays_nothing_and_warns() {
    crate::testkit::logs::start();
    let mut s = Sim::new(&format!(
        "{SMITH}{SOUNDS}{}",
        place(
            "home",
            0.0,
            "",
            "{ id = \"spot\", position = [0, 0, 5] }",
            "tex/other"
        )
    ));
    s.f.update(0.0);
    s.f.settle();
    s.f.world.insert_resource(SoundQueue::default());
    let bell = RunValue::Entry(SOUND_EVENT.to_owned(), "bell".to_owned());
    s.effect(
        "play_sound_at",
        vec![
            bell.clone(),
            RunValue::Entity(placed_id("elsewhere", "spot")),
        ],
    );
    assert!(s.f.world.resource::<SoundQueue>().is_empty());
    let warnings = crate::testkit::logs::at(log::Level::Warn);
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("`play_sound_at`") && w.contains("isn't spawned")),
        "{warnings:?}"
    );
    s.effect(
        "play_sound_at",
        vec![bell, RunValue::Entity(placed_id("home", "spot"))],
    );
    assert_eq!(s.f.world.resource::<SoundQueue>().len(), 1);
}

const SOUND_EVENT: &str = crate::sound_event::SOUND_EVENT_KIND;

fn world() -> World {
    let mut w = World::new();
    crate::stream::register_components(&mut w);
    w.end_startup();
    w
}

/// A logic registry with the entity logic, which holds the sound effect types.
fn logic() -> LogicRegistry {
    let mut logic = LogicRegistry::new();
    let mut fns = LogicFns::default();
    crate::entity_logic::register_entity_logic(&mut logic, &mut fns, &["character".to_owned()]);
    crate::dialogue::register_dialogue_logic(&mut logic, &mut fns);
    logic
}

// req: ENG-AUD-007
#[test]
fn a_clip_set_an_effect_and_a_surface_sound_naming_a_missing_sound_event_are_invalid_content() {
    let content = format!(
        r#"{SMITH}{SOUNDS}
[[clip_set]]
id = "swordsman"
mesh = "bodies/human.glb"
sounds = [{{ event = "swing", sound = "no_swing", socket = "hand_r" }}]

[[surface_sound]]
id = "footstep"
surfaces = {{ wood = "bell", grass = "no_grass" }}
default = "chime"

[[surface_sound]]
id = "landing"
default = "no_landing"

#!dlg
dialogue ring
topic bells for smith
  menu "Ring"
  do play_sound(no_bell)
  speaker: Rung.
"#
    );
    let (v, _) = validate_content(&world(), &content, &logic());
    let errors: Vec<String> = v.errors.iter().map(ToString::to_string).collect();
    for (entry, id) in [
        ("swordsman", "no_swing"),
        ("footstep", "no_grass"),
        ("landing", "no_landing"),
        ("ring", "no_bell"),
    ] {
        assert!(
            errors
                .iter()
                .any(|e| e.contains(&format!("`{entry}`")) && e.contains(&format!("`{id}`"))),
            "{entry}, {id}: {errors:?}"
        );
    }
    assert_eq!(errors.len(), 4, "{errors:?}");
    // The same content naming sound events that exist is valid.
    let fixed = content
        .replace("no_swing", "bell")
        .replace("no_grass", "bell")
        .replace("no_landing", "chime")
        .replace("no_bell", "bell");
    let (v, _) = validate_content(&world(), &fixed, &logic());
    assert!(v.errors.is_empty(), "{:?}", v.errors);
}

#[test]
fn a_surface_sound_plays_its_row_for_a_tag_and_its_default_otherwise() {
    let content = format!(
        "{SOUNDS}\n[[surface_sound]]\nid = \"footstep\"\nsurfaces = {{ wood = \"bell\" }}\ndefault = \"chime\"\n"
    );
    let (v, _) = validate_content(&world(), &content, &LogicRegistry::new());
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    let all = SurfaceSound::of_entries(v.entries.values().map(|c| &c.entry));
    let steps = &all["footstep"];
    assert_eq!(&**steps.sound_for(Some("wood")), "bell");
    assert_eq!(&**steps.sound_for(Some("moss")), "chime");
    assert_eq!(&**steps.sound_for(None), "chime");
}

/// A world with the sound queue and transform propagation, and an entity at `at`.
fn queued_world(at: Vec3) -> (World, Schedule, mudwright_ecs::Entity) {
    let mut w = World::new();
    let mut b = ScheduleBuilder::new();
    add_transform_propagation(&mut b);
    w.insert_resource(SoundQueue::default());
    w.end_startup();
    let schedule = b.build(&mut w);
    let e = w.spawn();
    w.insert(e, Transform::from_translation(at));
    (w, schedule, e)
}

fn bell_audio() -> (Audio, Mixer) {
    let (mut audio, mixer) = Audio::open(MixConfig::default());
    audio.define_event(
        "bell",
        mudwright_audio::SoundEvent {
            sounds: vec![mudwright_audio::EventSound::new(sound("").unwrap())],
            spatial: Some(mudwright_audio::Distances {
                min: 2.0,
                max: 30.0,
            }),
            ..mudwright_audio::SoundEvent::default()
        },
    );
    audio.set_listener(Listener::default());
    (audio, mixer)
}

#[test]
fn a_voice_on_an_entity_follows_it_and_stops_when_it_despawns() {
    let (mut w, mut schedule, e) = queued_world(Vec3::new(4.0, 0.0, 0.0));
    let (mut audio, _mixer) = bell_audio();
    let mut sounds = Sounds::new();
    let place = SoundPlace::Entity {
        entity: e,
        socket: None,
    };
    queue_sound(&w, "bell".into(), place);
    queue_sound(&w, "bell".into(), SoundPlace::At(Vec3::new(0.0, 0.0, 6.0)));
    sounds.update(&w, 1.0, &mut audio);
    audio.flush(0.01);
    let voice = sounds.attached()[0];
    assert_eq!(positioned(&audio).len(), 2);
    w.get_mut::<Transform>(e).unwrap().translation = Vec3::new(-5.0, 0.0, 1.0);
    schedule.run_phase(&mut w, Phase::PostTick);
    sounds.update(&w, 1.0, &mut audio);
    let at = audio.world_sounds().find(|s| s.voice == voice).unwrap().at;
    assert_eq!(at, Vec3::new(-5.0, 0.0, 1.0));
    w.despawn(e);
    sounds.update(&w, 1.0, &mut audio);
    assert!(sounds.attached().is_empty());
    assert!(audio.world_sounds().all(|s| s.voice != voice));
}

#[test]
fn the_queue_holds_at_most_its_limit_and_a_world_without_it_queues_nothing() {
    let (w, _, _) = queued_world(Vec3::ZERO);
    for _ in 0..QUEUED_PLAYS + 10 {
        queue_sound(&w, "bell".into(), SoundPlace::Flat);
    }
    assert_eq!(w.resource::<SoundQueue>().len(), QUEUED_PLAYS);
    let mut bare = World::new();
    bare.end_startup();
    queue_sound(&bare, "bell".into(), SoundPlace::Flat);
    assert!(!bare.contains_resource::<SoundQueue>());
}
