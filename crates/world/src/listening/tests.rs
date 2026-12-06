use std::f64::consts::TAU;
use std::sync::Arc;

use mudwright_assets::CookedAsset;
use mudwright_audio::{Audio, EventPlay, MixConfig, Mixer, ReverbPreset, SoundData, SoundSource};
use mudwright_core::math::{Quat, Vec3};
use mudwright_physics::{BodyDesc, BodyKind, Owner, Pose, Shape};

use super::*;
use crate::emitter::{Emitters, SoundEmitter};
use crate::physics::scenery_tests::{model, physical, pump, shape};
use crate::sound_event::define_sound_events;
use crate::stream::{AreaStage, Slice};
use crate::testkit::Fixture;

/// The output rate.
const RATE: f64 = 48_000.0;
/// Output frames per 1/60 s frame.
const FRAME: usize = 800;
const DT: f64 = 1.0 / 60.0;

/// The test tone: 480 Hz with a 6 kHz partial 19 dB below it, so it has energy above 4 kHz
/// and most of it lower; both fit whole cycles into a 1/60 s frame.
fn test_tone() -> SoundSource {
    let samples = (0..48_000)
        .map(|i| {
            let t = f64::from(i) / RATE;
            let s = 0.8 * (TAU * 480.0 * t).sin() + 0.09 * (TAU * 6_000.0 * t).sin();
            (s * 32_767.0).round() as i16
        })
        .collect();
    SoundSource::from(Arc::new(SoundData::new(48_000, 1, samples).unwrap()))
}

/// One full-scale sample after 20 ms of silence, so it plays after the voice's start ramp.
fn impulse() -> SoundSource {
    let mut samples = vec![0; 1_000];
    samples[960] = i16::MAX;
    SoundSource::from(Arc::new(SoundData::new(48_000, 1, samples).unwrap()))
}

fn sound(path: &str) -> Option<SoundSource> {
    match path {
        "audio/tone.wav" => Some(test_tone()),
        "audio/impulse.wav" => Some(impulse()),
        _ => None,
    }
}

const EVENTS: &str = r#"
[[sound_event]]
id = "tone"
sounds = [{ sound = "audio/tone.wav" }]
spatial = { min = 1, max = 40 }
loop = true

[[sound_event]]
id = "impulse"
sounds = [{ sound = "audio/impulse.wav" }]
spatial = { min = 1, max = 40 }
"#;

/// The yard: a scenery wall 0.3 m thick, 4 m wide along X, and 4 m tall, centered on
/// (0, 2, -2.5), between the origin and a tone 5 m ahead of it.
const YARD: &str = r#"
[[place]]
id = "yard"
region = "vale"
scenery = [{ position = [0, 0, -2.5], asset = "models/thin" }]
entities = []
"#;

const TONE_AT: Vec3 = Vec3::new(0.0, 1.5, -5.0);

fn thin_wall() -> Vec<CookedAsset> {
    let wall = shape(
        Pose::at(Vec3::new(0.0, 2.0, 0.0)),
        Shape::Box {
            half_extents: Vec3::new(2.0, 2.0, 0.15),
        },
    );
    model("models/thin", wall).into_iter().collect()
}

/// A loaded physical fixture over the content, both halves of the audio crate with the
/// test's sound events, and the listening system. Each frame lasts 1/60 s.
struct Rig {
    fx: Fixture,
    audio: Audio,
    mixer: Mixer,
    listening: Listening,
    listener: Listener,
}

impl Rig {
    fn new(content: &str, extra: Vec<CookedAsset>, areas: &[&str]) -> Self {
        let (mut fx, _) = physical(&format!("{EVENTS}\n{content}"), extra);
        fx.update(0.0);
        let loaded = |fx: &Fixture| areas.iter().all(|a| fx.stage(a) == Some(AreaStage::Loaded));
        for _ in 0..100 {
            pump(&mut fx);
            fx.streaming
                .step(&mut fx.world, &fx.assets, Slice::Unlimited);
            if loaded(&fx) {
                break;
            }
        }
        assert!(loaded(&fx));
        let (mut audio, mixer) = Audio::open(MixConfig::default());
        define_sound_events(&mut audio, fx.all.values(), &mut sound);
        Self {
            fx,
            audio,
            mixer,
            listening: Listening::new(),
            listener: Listener::default(),
        }
    }

    /// Puts the listener at `at`, facing the tone along the Z axis.
    fn stand(&mut self, at: Vec3) {
        let rotation = if at.z < TONE_AT.z {
            Quat::from_rotation_y(std::f32::consts::PI)
        } else {
            Quat::IDENTITY
        };
        self.listener = Listener {
            position: at,
            rotation,
        };
    }

    /// One frame: the listening step, the flush, and the mix; its stereo output.
    fn frame(&mut self) -> Vec<f32> {
        self.listening.update(
            &self.fx.world,
            &self.fx.streaming,
            self.listener,
            &mut self.audio,
            DT,
        );
        self.audio.flush(DT);
        let mut out = vec![0.0; FRAME * 2];
        self.mixer.mix(&mut out);
        out
    }

    /// Runs `seconds`; the output.
    fn run(&mut self, seconds: f64) -> Vec<f32> {
        let mut out = Vec::new();
        for _ in 0..(seconds / DT).round() as usize {
            out.extend(self.frame());
        }
        out
    }

    fn add_body(&mut self, kind: BodyKind, at: Vec3, shape: Shape, layer: Layer, owner: Owner) {
        let mut physics = self.fx.world.resource_mut::<Physics>();
        physics
            .world
            .add_body(BodyDesc::new(kind, Pose::at(at), shape, layer, owner))
            .unwrap();
    }
}

/// The level of stereo output in dB, from its mean square over both channels.
fn level_db(out: &[f32]) -> f64 {
    let sum: f64 = out.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    10.0 * (sum / out.len() as f64).log10()
}

/// The level in dB of the component at `hz` in stereo output, both channels summed.
fn tone_db(out: &[f32], hz: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (i, [l, r]) in out.as_chunks::<2>().0.iter().enumerate() {
        let s = f64::from(*l) + f64::from(*r);
        let w = TAU * hz * i as f64 / RATE;
        re += s * w.cos();
        im += s * w.sin();
    }
    let n = (out.len() / 2) as f64;
    20.0 * ((re * re + im * im).sqrt() / n).log10()
}

/// The last frame of `out`.
fn last(out: &[f32]) -> &[f32] {
    &out[out.len() - FRAME * 2..]
}

/// The tone heard from `at` after the rays and fades have settled: its level overall and at
/// 6 kHz.
fn heard(rig: &mut Rig, at: Vec3) -> (f64, f64) {
    rig.stand(at);
    let out = rig.run(0.5);
    let frame = last(&out);
    (level_db(frame), tone_db(frame, 6_000.0))
}

// req: ENG-AUD-014
#[test]
fn a_tone_behind_a_scenery_wall_is_6_db_quieter_and_12_db_quieter_above_4_khz_and_a_character_changes_nothing()
 {
    let mut rig = Rig::new(YARD, thin_wall(), &["yard"]);
    rig.audio.play_event("tone", Some(TONE_AT));
    // In the open: 5 m beyond the tone, with nothing between.
    let open_at = Vec3::new(0.0, 1.5, -10.0);
    let (open, open_high) = heard(&mut rig, open_at);
    // Behind the wall, at the same distance.
    let (shut, shut_high) = heard(&mut rig, Vec3::new(0.0, 1.5, 0.0));
    assert!(
        open - shut >= 6.0,
        "{open} dB in the open, {shut} dB behind"
    );
    assert!(
        open_high - shut_high >= 12.0,
        "6 kHz: {open_high} dB in the open, {shut_high} dB behind"
    );
    // A character and a loose object between them in the open occlude nothing.
    rig.add_body(
        BodyKind::Kinematic,
        Vec3::new(0.0, 1.5, -7.5),
        Shape::Capsule {
            half_height: 0.5,
            radius: 0.4,
        },
        Layer::CHARACTER,
        Owner::Entity(1),
    );
    rig.add_body(
        BodyKind::Dynamic,
        Vec3::new(0.0, 1.5, -6.5),
        Shape::Box {
            half_extents: Vec3::splat(0.3),
        },
        Layer::LOOSE_OBJECT,
        Owner::Entity(2),
    );
    let rays = rig.listening.rays();
    let (between, _) = heard(&mut rig, open_at);
    assert!(rig.listening.rays() > rays, "rays were cast");
    assert!(
        (between - open).abs() <= 0.5,
        "{between} dB with a character between, {open} dB without"
    );
}

// req: ENG-AUD-014
#[test]
fn walking_behind_the_wall_with_rays_at_10_hz_changes_the_level_by_at_most_1_db_a_frame() {
    let mut rig = Rig::new(YARD, thin_wall(), &["yard"]);
    let voice = rig.audio.play_event("tone", Some(TONE_AT));
    // From x = -6 to 0 at 1.5 m/s, facing −Z: the ray crosses the wall's plane at x / 2, so
    // the wall blocks it from x = -4 on.
    let mut levels = Vec::new();
    for frame in 0..240 {
        let x = -6.0 + 1.5 * frame as f32 * DT as f32;
        rig.listener = Listener {
            position: Vec3::new(x, 1.5, 0.0),
            rotation: Quat::IDENTITY,
        };
        let out = rig.frame();
        if frame >= 2 {
            levels.push(level_db(&out));
        }
    }
    // Nearer, it would be 3.9 dB louder; occluded, it ends quieter than it started.
    let first = levels[0];
    let end = *levels.last().unwrap();
    assert!(first - end >= 4.0, "{first} to {end} dB");
    assert_eq!(rig.audio.occlusion(voice), Some(1.0));
    for pair in levels.windows(2) {
        assert!(
            (pair[1] - pair[0]).abs() <= 1.0,
            "a step from {} to {} dB",
            pair[0],
            pair[1]
        );
    }
}

// req: ENG-AUD-014
#[test]
fn each_world_sound_gets_a_ray_ten_times_a_second_spread_across_frames_and_a_new_one_at_once() {
    let mut rig = Rig::new(YARD, thin_wall(), &["yard"]);
    rig.stand(Vec3::new(0.0, 1.5, 0.0));
    for i in 0..30 {
        rig.audio
            .play_event("tone", Some(Vec3::new(i as f32 - 15.0, 1.5, 10.0)));
    }
    rig.frame();
    assert_eq!(
        rig.listening.rays(),
        30,
        "each new voice gets its ray at once"
    );
    // 30 voices, each once per 0.1 s: 5 rays in every 1/60 s frame.
    for _ in 0..60 {
        let before = rig.listening.rays();
        rig.frame();
        assert_eq!(rig.listening.rays() - before, 5);
    }
    // A tone played behind the wall starts occluded: its ray is cast before it plays.
    let before = rig.listening.rays();
    let hidden = rig.audio.play_event("tone", Some(TONE_AT));
    rig.listening.update(
        &rig.fx.world,
        &rig.fx.streaming,
        rig.listener,
        &mut rig.audio,
        DT,
    );
    assert_eq!(rig.listening.rays() - before, 6);
    assert_eq!(rig.audio.occlusion(hidden), Some(1.0));
    // A stopped voice gets no more rays.
    rig.audio.stop(hidden);
    rig.audio.flush(DT);
    let mut out = vec![0.0; FRAME * 2];
    rig.mixer.mix(&mut out);
    let before = rig.listening.rays();
    for _ in 0..6 {
        rig.frame();
    }
    assert_eq!(rig.listening.rays() - before, 30);
}

// req: ENG-AUD-014
#[test]
fn an_emitters_own_entity_doesnt_occlude_its_sound_and_another_entity_on_the_world_layer_does() {
    let mut rig = Rig::new(YARD, thin_wall(), &["yard"]);
    rig.stand(Vec3::new(0.0, 1.5, -10.0));
    // A fountain: an entity whose World-layer collider encloses its emitter.
    let at = Vec3::new(3.0, 1.5, -5.0);
    let fountain = rig.fx.world.spawn();
    rig.fx
        .world
        .insert(fountain, mudwright_ecs::Transform::from_translation(at));
    rig.fx.world.insert(
        fountain,
        SoundEmitter {
            event: "tone".to_owned(),
            ..SoundEmitter::default()
        },
    );
    let solid = Shape::Box {
        half_extents: Vec3::splat(0.5),
    };
    rig.add_body(
        BodyKind::Static,
        at,
        solid.clone(),
        Layer::WORLD,
        Owner::Entity(fountain.to_bits()),
    );
    // A door, another entity's collider on the World layer, halfway between the listener and
    // a tone that names the fountain as its entity: only the fountain's colliders are left out.
    let door_at = Vec3::new(-1.5, 1.5, -7.5);
    rig.add_body(
        BodyKind::Kinematic,
        door_at,
        solid,
        Layer::WORLD,
        Owner::Entity(99),
    );
    let behind_door = rig.audio.play_event_with(
        "tone",
        EventPlay {
            at: Some(Vec3::new(-3.0, 1.5, -5.0)),
            owner: Some(fountain.to_bits()),
            ..EventPlay::default()
        },
    );
    let mut emitters = Emitters::new();
    for _ in 0..30 {
        emitters.update(
            &rig.fx.world,
            &rig.fx.streaming,
            rig.listener.position,
            1.0,
            &mut rig.audio,
            DT,
        );
        rig.frame();
    }
    let voices = emitters.voices();
    assert_eq!(voices.len(), 1);
    assert_eq!(rig.audio.occlusion(voices[0]), Some(0.0));
    assert_eq!(rig.audio.occlusion(behind_door), Some(1.0));
}

/// The inn: a hall, a cave inside it, a volume that names no reverb inside it, and two equal
/// rooms in two entries, `b_room` listed before `a_room`, each with two equal volumes.
const INN: &str = r#"
[[region]]
id = "vale"
reverb = "small_room"

[[place]]
id = "inn"
region = "vale"
load_distance = 100
scenery = [
    { position = [0, 5, 0], volume = { size = [20, 10, 20], reverb = "hall", reverb_wet = 0.5 } },
    { position = [5, 2, 0], volume = { size = [4, 4, 4], reverb = "cave" } },
    { position = [-5, 1, 0], volume = { size = [2, 2, 2], ambient_intensity = 20 } },
]
entities = []

[[place]]
id = "b_room"
region = "vale"
load_distance = 100
scenery = [
    { position = [40, 2, 0], volume = { size = [4, 4, 4], reverb = "small_room" } },
    { position = [40, 2, 0], volume = { size = [4, 4, 4], reverb = "none" } },
]
entities = []

[[place]]
id = "a_room"
region = "vale"
load_distance = 100
scenery = [
    { position = [40, 2, 0], volume = { size = [4, 4, 4], reverb = "cave", reverb_wet = 2 } },
    { position = [40, 2, 0], volume = { size = [4, 4, 4], reverb = "hall" } },
]
entities = []
"#;

// req: ENG-AUD-015
#[test]
fn the_reverb_is_the_innermost_volumes_that_names_one_else_the_regions_default() {
    let mut rig = Rig::new(INN, Vec::new(), &["inn", "a_room", "b_room"]);
    let at = |rig: &Rig, x: f32, y: f32| reverb_at(&rig.fx.streaming, Vec3::new(x, y, 0.0));
    let small_room = Reverb::of(ReverbPreset::SmallRoom);
    assert_eq!(at(&rig, 20.0, 1.0), small_room, "outside: the region's");
    let hall = Reverb {
        preset: ReverbPreset::Hall,
        wet_scale: 0.5,
    };
    assert_eq!(at(&rig, 0.0, 1.0), hall);
    assert_eq!(at(&rig, 5.0, 1.0), Reverb::of(ReverbPreset::Cave));
    assert_eq!(
        at(&rig, -5.0, 1.0),
        hall,
        "a volume without reverb leaves it"
    );
    // Equal boxes: the entry ID that sorts first, then the one listed first.
    let first = Reverb {
        preset: ReverbPreset::Cave,
        wet_scale: 2.0,
    };
    assert_eq!(at(&rig, 40.0, 1.0), first);
    // The listening step sets it.
    rig.stand(Vec3::new(5.0, 1.0, 0.0));
    rig.frame();
    assert_eq!(rig.listening.reverb, Some(Reverb::of(ReverbPreset::Cave)));
    // With the areas unloaded, the region's default.
    rig.fx.update(1_000.0);
    for _ in 0..100 {
        pump(&mut rig.fx);
        rig.fx
            .streaming
            .step(&mut rig.fx.world, &rig.fx.assets, Slice::Unlimited);
    }
    assert_eq!(rig.fx.stage("inn"), None);
    assert_eq!(at(&rig, 0.0, 1.0), small_room);
}

/// The decay time of the reverb tail in `out`, from its energy decay curve: three times the
/// time it takes to fall from −5 to −25 dB.
fn decay_time(out: &[f32], from: f64) -> f64 {
    let energy: Vec<f64> = out
        .as_chunks::<2>()
        .0
        .iter()
        .map(|f| f.iter().map(|&s| f64::from(s) * f64::from(s)).sum())
        .collect();
    let start = (from * RATE) as usize;
    let mut curve = vec![0.0; energy.len() - start];
    let mut sum = 0.0;
    for i in (start..energy.len()).rev() {
        sum += energy[i];
        curve[i - start] = sum;
    }
    let total = curve[0];
    let crossing = |db: f64| {
        let level = total * 10f64.powf(db / 10.0);
        curve.iter().position(|&c| c < level).unwrap() as f64 / RATE
    };
    3.0 * (crossing(-25.0) - crossing(-5.0))
}

// req: ENG-AUD-015
#[test]
fn the_decay_time_is_the_halls_within_1_s_of_entering_its_volume_and_the_regions_within_1_s_of_leaving()
 {
    let mut rig = Rig::new(INN, Vec::new(), &["inn", "a_room", "b_room"]);
    let shot = |rig: &mut Rig, seconds: f64| {
        let at = rig.listener.position + Vec3::new(0.0, 0.0, -0.5);
        rig.audio.play_event("impulse", Some(at));
        decay_time(&rig.run(seconds), 0.03)
    };
    // Outside, in the region's small room; then in the hall, 6 m from the cave.
    rig.stand(Vec3::new(20.0, 1.0, 0.0));
    rig.run(2.0);
    for (x, preset, record) in [
        (-1.0, ReverbPreset::Hall, 5.0),
        (20.0, ReverbPreset::SmallRoom, 2.0),
    ] {
        rig.stand(Vec3::new(x, 1.0, 0.0));
        rig.run(1.0);
        let measured = shot(&mut rig, record);
        let expected = f64::from(preset.decay());
        assert!(
            (measured - expected).abs() <= 0.1 * expected,
            "{preset:?}: {measured} s, expected {expected} s"
        );
    }
}

#[test]
fn an_interior_volume_needs_a_size_and_a_known_preset_and_a_region_a_known_default() {
    let world = {
        let mut w = mudwright_ecs::World::new();
        crate::stream::register_components(&mut w);
        w.end_startup();
        w
    };
    let place = |item: &str| {
        format!(
            "[[place]]\nid = \"p\"\nregion = \"vale\"\nscenery = [{{ position = [0, 0, 0], {item} }}]\n"
        )
    };
    let logic = mudwright_content::LogicRegistry::new();
    for (content, problem) in [
        (
            place("volume = { size = [4, 0, 4] }"),
            "needs `size = [x, y, z]`",
        ),
        (
            place("volume = { size = [4, 4, 4], reverb = \"chapel\" }"),
            "unknown reverb preset; the presets are `none`, `small_room`, `hall`, `cave`",
        ),
        (
            place("volume = { size = [4, 4, 4], reverb = \"hall\", reverb_wet = -1 }"),
            "`reverb_wet` is a number of at least 0",
        ),
        (
            place("volume = { size = [4, 4, 4], ambient_color = [1, -1, 1] }"),
            "`ambient_color` is three numbers of at least 0",
        ),
        (
            place("asset = \"tex/shared\", volume = { size = [4, 4, 4] }"),
            "a scenery item of more than one kind",
        ),
        (
            "[[region]]\nid = \"vale\"\nreverb = \"chapel\"\n".to_owned(),
            "the region `vale` names an unknown reverb preset",
        ),
    ] {
        let (v, _) = crate::testkit::validate_content(&world, &content, &logic);
        let errors: Vec<String> = v.errors.iter().map(ToString::to_string).collect();
        assert!(
            errors.len() == 1 && errors[0].contains(problem),
            "{problem}: {errors:?}"
        );
    }
    let good = place(
        "volume = { size = [4, 4, 4], ambient_color = [0.5, 0.4, 0.3], ambient_intensity = 30, exposure_bias = -1, directional_off = true, reverb = \"cave\", reverb_wet = 0.5 }",
    );
    let (v, _) = crate::testkit::validate_content(&world, &good, &logic);
    assert!(v.errors.is_empty(), "{:?}", v.errors);
}
