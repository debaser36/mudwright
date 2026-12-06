use std::sync::Arc;

use mudwright_audio::{Audio, AudioMode, Listener, MixConfig, Mixer, SoundData, SoundSource};
use mudwright_content::LogicRegistry;
use mudwright_ecs::{Phase, ScheduleBuilder, World, add_transform_propagation};

use super::*;
use crate::effects::{Effect, EffectQueue, apply_ui};
use crate::sound_event::define_sound_events;
use crate::testkit::{Fixture, validate_content};

/// Seconds per frame of the rig: 10 ms, one mix call each.
const STEP: f64 = 0.01;
/// Output frames per step at 48 kHz.
const FRAMES: usize = 480;

/// A mono sound of a constant level, half a second long.
fn constant(level: f32) -> SoundSource {
    let sample = (level * 32_767.0) as i16;
    SoundSource::from(Arc::new(
        SoundData::new(48_000, 1, vec![sample; 24_000]).unwrap(),
    ))
}

/// The test's sounds: the fountain and the stream at a positive level, the bell at a
/// negative one, so the output's sign tells which plays; the bird call lasts 0.2 s.
fn sound(path: &str) -> Option<SoundSource> {
    match path {
        "audio/fountain.wav" | "audio/stream.wav" => Some(constant(0.5)),
        "audio/bell.wav" => Some(constant(-0.5)),
        "audio/bird.wav" => Some(SoundSource::from(Arc::new(
            SoundData::new(48_000, 1, vec![16_000; 9_600]).unwrap(),
        ))),
        _ => None,
    }
}

const EVENTS: &str = r#"
[[sound_event]]
id = "stream"
sounds = [{ sound = "audio/stream.wav" }]
bus = "ambience"
spatial = { min = 2, max = 20 }

[[sound_event]]
id = "fountain"
sounds = [{ sound = "audio/fountain.wav" }]
bus = "ambience"
spatial = { min = 2, max = 20 }

[[sound_event]]
id = "bell"
sounds = [{ sound = "audio/bell.wav" }]
spatial = { min = 2, max = 20 }

[[sound_event]]
id = "bird"
sounds = [{ sound = "audio/bird.wav" }]
bus = "ambience"
spatial = { min = 2, max = 20 }
"#;

/// A streaming fixture over the test's places with its area loaded, both halves of the
/// audio crate with the test's sound events, and the emitters. Each step updates the
/// emitters, flushes, and mixes 10 ms.
struct Rig {
    fx: Fixture,
    audio: Audio,
    mixer: Mixer,
    emitters: Emitters,
    listener: Vec3,
    t: f64,
    out: Vec<f32>,
}

impl Rig {
    fn new(places: &str, area: &str) -> Self {
        let mut fx = Fixture::new(&format!("{EVENTS}\n{places}"));
        for _ in 0..10 {
            fx.update(0.0);
            fx.settle();
        }
        assert!(fx.streaming.is_loaded(area));
        fx.world.insert_resource(EffectQueue::default());
        let (mut audio, mixer) = Audio::open(MixConfig::default());
        define_sound_events(&mut audio, fx.all.values(), &mut sound);
        Self {
            fx,
            audio,
            mixer,
            emitters: Emitters::new(),
            listener: Vec3::ZERO,
            t: 0.0,
            out: vec![0.0; FRAMES * 2],
        }
    }

    /// One step; the level of its last output frame, left and right summed.
    fn step(&mut self) -> f32 {
        self.audio.set_listener(Listener {
            position: self.listener,
            ..Listener::default()
        });
        self.emitters.update(
            &self.fx.world,
            &self.fx.streaming,
            self.listener,
            1.0,
            &mut self.audio,
            STEP,
        );
        self.audio.flush(STEP);
        self.mixer.mix(&mut self.out);
        self.t += STEP;
        let last = &self.out[self.out.len() - 2..];
        last[0] + last[1]
    }

    /// Steps for `seconds`; the level at the end.
    fn run(&mut self, seconds: f64) -> f32 {
        let mut level = 0.0;
        for _ in 0..(seconds / STEP).round() as usize {
            level = self.step();
        }
        level
    }

    /// Steps until the level meets `want`, for at most a second; the seconds it took.
    fn until(&mut self, want: impl Fn(f32) -> bool) -> f64 {
        let start = self.t;
        while self.t - start < 1.0 {
            if want(self.step()) {
                return self.t - start;
            }
        }
        panic!("the level never met the condition within 1 s");
    }

    fn apply(&mut self, apply: impl FnOnce(&mut crate::effects::EffectCx<'_, '_>) + 'static) {
        apply_ui(
            &mut self.fx.world,
            Effect::new("test", "test_effect", apply),
        );
    }
}

fn audible(level: f32) -> bool {
    level.abs() > 1e-3
}

fn silent(level: f32) -> bool {
    level.abs() < 1e-4
}

/// 100 stream emitters on a 10 by 10 grid, 50 m apart, from the origin.
fn glade() -> String {
    let items: Vec<String> = (0..100)
        .map(|i| {
            let (x, z) = ((i % 10) * 50, (i / 10) * 50);
            format!("{{ position = [{x}, 0, {z}], sound = {{ event = \"stream\" }} }}")
        })
        .collect();
    format!(
        "[[place]]\nid = \"glade\"\nregion = \"vale\"\nscenery = [{}]\n",
        items.join(", ")
    )
}

// req: ENG-AUD-023
#[test]
fn a_hundred_scenery_emitters_spawn_no_entities_and_one_starts_its_loop_as_the_listener_comes_in_range()
 {
    let mut rig = Rig::new(&glade(), "glade");
    assert_eq!(rig.fx.world.entity_count(), 0, "emitters spawn no entities");

    // Between four emitters, 35 m from each: none is in range.
    rig.listener = Vec3::new(25.0, 0.0, 25.0);
    assert!(silent(rig.run(1.0)));
    assert!(rig.emitters.voices().is_empty());

    // 5 m from the emitter at (200, 0, 200), within its 20 m.
    rig.listener = Vec3::new(205.0, 0.0, 200.0);
    let took = rig.until(audible);
    assert!(
        took <= 0.1,
        "the loop started {took} s after the listener came in range"
    );
    let voices = rig.emitters.voices();
    assert_eq!(voices.len(), 1);
    // The 0.5 s sound loops.
    assert!(audible(rig.run(2.0)));
    assert!(rig.audio.is_live(voices[0]));

    // Out of range again, it stops.
    rig.listener = Vec3::new(225.0, 0.0, 225.0);
    rig.run(0.1);
    assert!(silent(rig.run(0.1)));
    assert!(!rig.audio.is_live(voices[0]));
    assert!(rig.emitters.voices().is_empty());
}

const SQUARE: &str = r#"
[[place]]
id = "square"
region = "vale"
entities = [{ id = "fountain", position = [0, 0, 0], components = { sound_emitter = { event = "fountain" } } }]
"#;

// req: ENG-AUD-024
#[test]
fn an_entity_emitter_restarts_when_a_field_changes_and_stops_when_removed_or_despawned() {
    let mut rig = Rig::new(SQUARE, "square");
    let fountain = rig
        .fx
        .world
        .query::<(Entity, &SoundEmitter)>()
        .map(|(e, _)| e)
        .next()
        .unwrap();
    rig.listener = Vec3::new(0.0, 0.0, 1.0);
    assert!(rig.until(|l| l > 0.1) <= 0.1, "the fountain plays");
    assert!(rig.run(0.5) > 0.1);

    // An effect that changes its sound event: the bell, at a negative level, plays.
    rig.apply(move |cx| {
        if let Some(mut c) = cx.world.get_mut::<SoundEmitter>(fountain) {
            c.event = "bell".to_owned();
        }
    });
    let took = rig.until(|l| l < -0.1);
    assert!(took <= 0.1, "the new sound event played after {took} s");
    assert!(rig.run(0.5) < -0.1, "only the bell plays");

    // An effect that removes the emitter component.
    rig.apply(move |cx| cx.commands.remove::<SoundEmitter>(fountain));
    let took = rig.until(silent);
    assert!(
        took <= 0.1,
        "the loop stopped {took} s after its component was removed"
    );
    assert!(silent(rig.run(0.5)));
    assert!(rig.emitters.voices().is_empty());

    // Given back, it plays again; a despawn effect stops it.
    rig.apply(move |cx| {
        cx.commands.insert(
            fountain,
            SoundEmitter {
                event: "fountain".to_owned(),
                ..SoundEmitter::default()
            },
        );
    });
    assert!(rig.until(|l| l > 0.1) <= 0.1);
    rig.apply(move |cx| cx.commands.despawn(fountain));
    let took = rig.until(silent);
    assert!(took <= 0.1, "the loop stopped {took} s after the despawn");
    assert!(silent(rig.run(0.5)));
    assert!(rig.emitters.voices().is_empty());
}

#[test]
fn an_entity_emitter_follows_its_entity() {
    let mut rig = Rig::new(SQUARE, "square");
    let fountain = rig
        .fx
        .world
        .query::<(Entity, &SoundEmitter)>()
        .map(|(e, _)| e)
        .next()
        .unwrap();
    let mut b = ScheduleBuilder::new();
    add_transform_propagation(&mut b);
    let mut schedule = b.build(&mut rig.fx.world);
    let mut move_to = |rig: &mut Rig, x: f32| {
        rig.fx.world.insert(
            fountain,
            Transform::from_translation(Vec3::new(x, 0.0, 0.0)),
        );
        schedule.run_phase(&mut rig.fx.world, Phase::PostTick);
    };
    rig.listener = Vec3::new(0.0, 0.0, 1.0);
    rig.run(0.2);
    assert_eq!(rig.emitters.voices().len(), 1);
    // Moved beyond the event's 20 m, it stops; moved back, it plays again.
    move_to(&mut rig, 30.0);
    assert!(silent(rig.run(0.2)));
    assert!(rig.emitters.voices().is_empty());
    move_to(&mut rig, 1.0);
    assert!(audible(rig.run(0.2)));
}

#[test]
fn an_interval_emitter_waits_a_random_interval_after_each_one_shot_and_not_while_held() {
    let place = r#"
[[place]]
id = "wood"
region = "vale"
scenery = [{ position = [0, 0, 0], sound = { event = "bird", mode = "interval", interval = [1, 2] } }]
"#;
    let mut rig = Rig::new(place, "wood");
    rig.listener = Vec3::new(0.0, 0.0, 1.0);
    // (start, end) of each one-shot, by when its voice is first and last seen.
    let mut calls: Vec<(f64, f64)> = Vec::new();
    let mut last = None;
    let mut watch = |rig: &mut Rig, seconds: f64, calls: &mut Vec<(f64, f64)>| {
        for _ in 0..(seconds / STEP).round() as usize {
            rig.step();
            let voice = rig
                .emitters
                .voices()
                .into_iter()
                .find(|&v| rig.audio.is_live(v));
            match (voice, last) {
                (Some(v), Some(l)) if v == l => calls.last_mut().unwrap().1 = rig.t,
                (Some(_), _) => calls.push((rig.t, rig.t)),
                (None, _) => {}
            }
            if voice.is_some() {
                last = voice;
            }
        }
    };
    watch(&mut rig, 20.0, &mut calls);
    assert!(calls.len() >= 7, "{calls:?}");
    // Each one-shot plays its 0.2 s, and the waits fall between 1 and 2 s.
    let first = calls[0].0;
    assert!((1.0 - STEP..=2.0 + 2.0 * STEP).contains(&first), "{first}");
    for pair in calls.windows(2) {
        let wait = pair[1].0 - pair[0].1;
        assert!((1.0 - STEP..=2.0 + 2.0 * STEP).contains(&wait), "{calls:?}");
    }
    // While held, no one-shot starts.
    rig.audio.set_mode(AudioMode {
        hold_world: true,
        ..AudioMode::default()
    });
    let before = calls.len();
    watch(&mut rig, 5.0, &mut calls);
    assert!(calls.len() <= before + 1, "{calls:?}");
    let held_end = calls.last().unwrap().0;
    rig.audio.set_mode(AudioMode::default());
    watch(&mut rig, 5.0, &mut calls);
    assert!(calls.last().unwrap().0 > held_end);
}

fn world() -> World {
    let mut w = World::new();
    crate::stream::register_components(&mut w);
    w.end_startup();
    w
}

// req: ENG-AUD-007
#[test]
fn a_sound_emitter_naming_a_missing_sound_event_is_invalid_content_naming_the_entry_and_the_id() {
    let content = r#"
[[place]]
id = "brook"
region = "vale"
scenery = [{ position = [0, 0, 0], sound = { event = "no_brook" } }]

[[place]]
id = "yard"
region = "vale"
entities = [{ id = "well", position = [0, 0, 0], components = { sound_emitter = { event = "no_well" } } }]
"#;
    let (v, _) = validate_content(&world(), content, &LogicRegistry::new());
    let errors: Vec<String> = v.errors.iter().map(ToString::to_string).collect();
    assert_eq!(errors.len(), 2, "{errors:?}");
    for (entry, id) in [("brook", "no_brook"), ("yard", "no_well")] {
        assert!(
            errors
                .iter()
                .any(|e| e.contains(&format!("entry `{entry}`")) && e.contains(&format!("`{id}`"))),
            "{errors:?}"
        );
    }
}

#[test]
fn a_sound_emitter_needs_an_event_a_known_mode_and_an_interval_for_one_shots() {
    let place = |item: &str| {
        format!(
            "{EVENTS}\n[[place]]\nid = \"p\"\nregion = \"vale\"\nscenery = [{{ position = [0, 0, 0], {item} }}]\n"
        )
    };
    let entity = |component: &str| {
        format!(
            "{EVENTS}\n[[place]]\nid = \"p\"\nregion = \"vale\"\nentities = [{{ id = \"e\", position = [0, 0, 0], components = {{ sound_emitter = {{ {component} }} }} }}]\n"
        )
    };
    let world = world();
    let logic = LogicRegistry::new();
    for (content, problem) in [
        (
            place("sound = { event = \"bird\", mode = \"burst\" }"),
            "`mode` is `loop` or `interval`",
        ),
        (
            place("sound = { event = \"bird\", mode = \"interval\" }"),
            "needs `interval = [min, max]`",
        ),
        (
            place("sound = { event = \"bird\", mode = \"interval\", interval = [3, 1] }"),
            "needs `interval = [min, max]`",
        ),
        (
            place("asset = \"tex/shared\", sound = { event = \"bird\" }"),
            "a scenery item of more than one kind",
        ),
        (entity("mode = \"loop\""), "names no `event`"),
        (
            entity("event = \"bird\", mode = \"interval\", interval = [-1, 1]"),
            "needs `interval = [min, max]`",
        ),
    ] {
        let (v, _) = validate_content(&world, &content, &logic);
        let errors: Vec<String> = v.errors.iter().map(ToString::to_string).collect();
        assert!(
            errors.len() == 1 && errors[0].contains(problem),
            "{problem}: {errors:?}"
        );
    }
    for good in [
        place("sound = { event = \"bird\" }"),
        place("sound = { event = \"bird\", mode = \"interval\", interval = [0, 0] }"),
        entity("event = \"bird\", mode = \"interval\", interval = [2, 5]"),
    ] {
        let (v, _) = validate_content(&world, &good, &logic);
        assert!(v.errors.is_empty(), "{:?}", v.errors);
    }
}
