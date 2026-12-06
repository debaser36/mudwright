use mudwright_audio::{Audio, Bus, Distances, LimitMode, MixConfig, SoundData};
use mudwright_content::{KindRegistry, LogicRegistry, Validated, validate};

use super::*;
use crate::place::{NoBounds, register_world_kinds};

fn validated(text: &str) -> Validated {
    let mut kinds = KindRegistry::with_engine_kinds();
    register_world_kinds(&mut kinds, Arc::new(NoBounds));
    validate(
        &[("s.toml".to_owned(), text.to_owned())],
        &kinds,
        &LogicRegistry::new(),
    )
}

fn tone() -> SoundSource {
    SoundSource::from(Arc::new(
        SoundData::new(48_000, 1, vec![1_000; 480]).unwrap(),
    ))
}

const EVENTS: &str = r#"
[[sound_event]]
id = "sword_swing"
sounds = [{ sound = "audio/swing_a.wav", weight = 2 }, { sound = "audio/swing_b.wav" }, { sound = "audio/missing.wav" }]
volume = 0.8
volume_spread = 0.1
pitch = 1.2
pitch_spread = 0.05
bus = "effects"
spatial = { min = 1, max = 30 }
priority = 200
limit = { count = 4, mode = "drop" }

[[sound_event]]
id = "click"
sounds = [{ sound = "audio/click.wav" }]
bus = "ui"
loop = true
"#;

#[test]
fn a_sound_event_entry_gives_its_fields_and_the_defaults_of_those_it_leaves_out() {
    let v = validated(EVENTS);
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    let entry = |id: &str| &v.entries[&(SOUND_EVENT_KIND.to_owned(), id.to_owned())].entry;
    let mut resolve = |path: &str| (path != "audio/missing.wav").then(tone);

    let swing = sound_event(entry("sword_swing"), &mut resolve);
    assert_eq!(swing.sounds.len(), 3);
    assert_eq!(
        swing.sounds.iter().map(|s| s.weight).collect::<Vec<_>>(),
        [2.0, 1.0, 1.0]
    );
    // A sound that isn't given is the placeholder, silence of zero length.
    assert_eq!(swing.sounds[2].sound.frames(), 0);
    assert_eq!((swing.volume.base, swing.volume.spread), (0.8, 0.1));
    assert_eq!((swing.pitch.base, swing.pitch.spread), (1.2, 0.05));
    assert_eq!(swing.bus, Bus::Effects);
    assert_eq!(
        swing.spatial,
        Some(Distances {
            min: 1.0,
            max: 30.0
        })
    );
    assert_eq!(swing.priority, 200);
    let limit = swing.limit.unwrap();
    assert_eq!((limit.count, limit.mode), (4, LimitMode::Drop));
    assert!(!swing.looping);

    let click = sound_event(entry("click"), &mut resolve);
    assert_eq!((click.volume.base, click.volume.spread), (1.0, 0.0));
    assert_eq!((click.pitch.base, click.pitch.spread), (1.0, 0.0));
    assert_eq!(click.bus, Bus::Ui);
    assert_eq!(
        (click.spatial, click.priority, click.limit),
        (None, 128, None)
    );
    assert!(click.looping);

    // Defined in the audio crate under their entry IDs.
    let (mut audio, _mixer) = Audio::open(MixConfig::default());
    define_sound_events(&mut audio, v.entries.values(), &mut resolve);
    assert_eq!(audio.event("click").map(|e| e.bus), Some(Bus::Ui));
    assert_eq!(audio.event("sword_swing").map(|e| e.priority), Some(200));
    assert!(audio.event("footstep").is_none());
}

#[test]
fn a_sound_event_with_out_of_range_fields_is_invalid_content() {
    for (fields, problem) in [
        ("sounds = []", "at least one sound"),
        (
            "sounds = [{ sound = \"a.wav\", weight = -1 }]",
            "`weight` must be at least 0",
        ),
        (
            "sounds = [{ sound = \"a.wav\" }]\nvolume = -0.5",
            "`volume` must be at least 0",
        ),
        (
            "sounds = [{ sound = \"a.wav\" }]\nbus = \"radio\"",
            "`bus` is one of",
        ),
        (
            "sounds = [{ sound = \"a.wav\" }]\nspatial = { min = 10, max = 5 }",
            "`spatial` needs",
        ),
        (
            "sounds = [{ sound = \"a.wav\" }]\npriority = 300",
            "`priority` is from 0 to 255",
        ),
        (
            "sounds = [{ sound = \"a.wav\" }]\nlimit = { count = 0 }",
            "`count` is at least 1",
        ),
        (
            "sounds = [{ sound = \"a.wav\" }]\nlimit = { count = 2, mode = \"queue\" }",
            "`replace_oldest` or `drop`",
        ),
    ] {
        let v = validated(&format!("[[sound_event]]\nid = \"e\"\n{fields}\n"));
        let errors: Vec<String> = v.errors.iter().map(ToString::to_string).collect();
        assert!(
            errors.len() == 1 && errors[0].contains(problem),
            "{problem}: {errors:?}"
        );
    }
}
