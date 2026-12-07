use std::sync::Arc;

use super::Events;
use log::Level;

use crate::testing::{Rig, capture_warnings, take_logged, tone};
use crate::{
    Audio, ChannelLayout, EventSound, Limit, LimitMode, MixConfig, Sound, SoundData, SoundEvent,
    SoundSource, Vary,
};

fn sounds(n: usize) -> Vec<Sound> {
    (0..n)
        .map(|i| tone(200.0 + 100.0 * i as f64, 0.05))
        .collect()
}

fn event(sounds: &[Sound], weights: &[f32]) -> SoundEvent {
    SoundEvent {
        sounds: sounds
            .iter()
            .zip(weights)
            .map(|(sound, &weight)| EventSound {
                sound: Arc::clone(sound).into(),
                weight,
            })
            .collect(),
        ..SoundEvent::default()
    }
}

/// Which of `sounds` each of `plays` plays of `id` picked.
fn picks(audio: &mut Audio, id: &str, sounds: &[Sound], plays: usize) -> Vec<usize> {
    (0..plays)
        .map(|_| {
            let voice = audio.play_event(id, None);
            let SoundSource::Resident(sound, _) = audio.sound_of(voice).unwrap() else {
                panic!("a resident sound");
            };
            let pick = sounds.iter().position(|s| Arc::ptr_eq(s, sound)).unwrap();
            audio.stop(voice);
            pick
        })
        .collect()
}

fn counts(picks: &[usize], n: usize) -> Vec<usize> {
    (0..n)
        .map(|i| picks.iter().filter(|&&p| p == i).count())
        .collect()
}

// req: ENG-AUD-005
#[test]
fn a_sound_event_picks_one_of_its_sounds_at_random_by_weight() {
    let (mut audio, _mixer) = Audio::open(MixConfig::default());
    let s = sounds(3);
    audio.define_event("equal", event(&s, &[1.0, 1.0, 1.0]));
    let equal = counts(&picks(&mut audio, "equal", &s, 3_000), 3);
    assert!(equal.iter().all(|c| (900..=1_100).contains(c)), "{equal:?}");
    audio.define_event("weighted", event(&s, &[2.0, 1.0, 1.0]));
    let weighted = counts(&picks(&mut audio, "weighted", &s, 3_000), 3);
    assert!((1_100..=1_300).contains(&weighted[0]), "{weighted:?}");
}

// req: ENG-AUD-042
#[test]
fn a_sound_event_never_plays_the_same_sound_twice_in_a_row() {
    let (mut audio, _mixer) = Audio::open(MixConfig::default());
    let three = sounds(3);
    audio.define_event("three", event(&three, &[1.0, 1.0, 1.0]));
    let two = sounds(2);
    audio.define_event("two", event(&two, &[90.0, 10.0]));
    for (id, s) in [("three", &three), ("two", &two)] {
        let picks = picks(&mut audio, id, s, 3_000);
        assert!(picks.windows(2).all(|w| w[0] != w[1]), "{id} repeated");
    }
}

#[test]
fn a_failed_sound_is_left_out_while_another_is_available() {
    let (mut audio, _mixer) = Audio::open(MixConfig::default());
    let failed = Arc::new(SoundData::new(48_000, 1, Vec::new()).unwrap());
    let good = tone(300.0, 0.05);
    let s = [Arc::clone(&failed), Arc::clone(&good)];
    audio.define_event("half", event(&s, &[1.0, 1.0]));
    assert!(picks(&mut audio, "half", &s, 100).iter().all(|&p| p == 1));
    // With every sound failed, a play still picks one: it plays as silence.
    audio.define_event("none", event(&[Arc::clone(&failed)], &[1.0]));
    assert_eq!(picks(&mut audio, "none", &[failed], 3), [0, 0, 0]);
}

#[test]
fn volume_and_pitch_vary_within_their_spread() {
    let mut events = Events::new();
    let mut e = event(&sounds(1), &[1.0]);
    e.volume = Vary {
        base: 0.5,
        spread: 0.1,
    };
    e.pitch = Vary {
        base: 1.0,
        spread: 0.2,
    };
    events.define("varied".into(), e);
    let index = events.find("varied").unwrap();
    let draws: Vec<_> = (0..1_000).map(|_| events.draw(index).unwrap()).collect();
    let (volumes, pitches): (Vec<_>, Vec<_>) = draws.iter().map(|d| (d.volume, d.pitch)).unzip();
    for (values, lo, hi) in [(&volumes, 0.4, 0.6), (&pitches, 0.8, 1.2)] {
        assert!(values.iter().all(|v| (lo..=hi).contains(v)));
        let (min, max) = values
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
        assert!(min < lo + 0.01 && max > hi - 0.01, "{min} to {max}");
    }
}

// req: ENG-AUD-006
#[test]
fn an_unknown_sound_event_plays_nothing_and_logs_one_error_per_id() {
    capture_warnings();
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let voices: Vec<_> = (0..10)
        .map(|_| rig.audio.play_event("missing_swing", None))
        .collect();
    rig.run(0.05);
    assert!(voices.iter().all(|&v| !rig.audio.is_live(v)));
    assert_eq!(rig.audio.live_voices(), 0);
    assert_eq!(rig.mixer.playing(), 0);
    let errors = take_logged();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].0, Level::Error, "{errors:?}");
    assert!(errors[0].1.contains("missing_swing"), "{errors:?}");
    rig.audio.play_event("missing_step", None);
    let errors = take_logged();
    assert_eq!(errors.len(), 1, "another ID logs its own error");
    assert_eq!(errors[0].0, Level::Error, "{errors:?}");
}

fn limited(mode: LimitMode) -> SoundEvent {
    SoundEvent {
        sounds: vec![EventSound::new(tone(500.0, 1.0))],
        looping: true,
        limit: Some(Limit { count: 3, mode }),
        ..SoundEvent::default()
    }
}

// req: ENG-AUD-011
#[test]
fn an_instance_limit_caps_how_many_voices_of_an_event_play() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    rig.audio.define_event("drop", limited(LimitMode::Drop));
    let voices: Vec<_> = (0..20)
        .map(|_| rig.audio.play_event("drop", None))
        .collect();
    rig.run(0.05);
    assert_eq!(rig.mixer.playing(), 3);
    assert_eq!(rig.audio.live_voices(), 3);
    assert!(voices[..3].iter().all(|&v| rig.audio.is_live(v)));

    let mut rig = Rig::new(ChannelLayout::Stereo);
    rig.audio
        .define_event("replace", limited(LimitMode::ReplaceOldest));
    let voices: Vec<_> = (0..20)
        .map(|_| {
            let voice = rig.audio.play_event("replace", None);
            rig.run(1.0 / 60.0);
            voice
        })
        .collect();
    rig.run(0.05);
    let live: Vec<_> = voices.iter().map(|&v| rig.audio.is_live(v)).collect();
    assert_eq!(live.iter().filter(|&&l| l).count(), 3);
    assert!(live[17..].iter().all(|&l| l), "the three newest play");
    assert_eq!(rig.mixer.playing(), 3);
}
