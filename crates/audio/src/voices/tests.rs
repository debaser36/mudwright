use std::f32::consts::FRAC_1_SQRT_2;
use std::sync::Arc;

use mudwright_core::math::vec3;

use crate::testing::{RATE, Rig, tone, tone_db};
use crate::{
    Bus, ChannelLayout, Distances, EVENT_VOICES, Listener, Placement, Play, Sound, SoundData,
    VIRTUAL_VOICES, VoiceClass, VoiceHandle,
};

const RANGE: Distances = Distances {
    min: 1.0,
    max: 40.0,
};

/// A looping play of a reserved class on its bus.
fn reserved(class: VoiceClass, volume: f32) -> Play {
    let bus = match class {
        VoiceClass::Music => Bus::Music,
        VoiceClass::Bed => Bus::Ambience,
        _ => Bus::Voice,
    };
    Play {
        class,
        bus,
        volume,
        looping: true,
        ..Play::default()
    }
}

fn silence(seconds: f64) -> Sound {
    let frames = (seconds * f64::from(RATE)) as usize;
    Arc::new(SoundData::new(RATE, 1, vec![0; frames]).unwrap())
}

/// The level of each of `tones` (frequency, expected dB) in every 10 ms window of `out` after
/// the first, which holds the start ramps, must stay within `low` and `high` dB of what is
/// expected.
fn assert_no_gap(out: &[f32], tones: &[(f64, f64)], low: f64, high: f64) {
    for (w, window) in out.as_chunks::<960>().0.iter().enumerate().skip(1) {
        for &(freq, expected) in tones {
            let db = tone_db(window, 2, freq);
            assert!(
                db >= expected - low && db <= expected + high,
                "{freq} Hz at {db:.2} dB in window {w}, expected {expected:.2}"
            );
        }
    }
}

fn db(volume: f32) -> f64 {
    20.0 * f64::from(volume).log10()
}

// req: ENG-AUD-008
#[test]
fn sound_events_get_56_real_voices_ranked_by_priority() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let crossfade = [
        rig.audio
            .play(tone(200.0, 2.0), reserved(VoiceClass::Music, 0.7)),
        rig.audio
            .play(tone(300.0, 2.0), reserved(VoiceClass::Music, 0.3)),
    ];
    let bed = rig
        .audio
        .play(tone(400.0, 2.0), reserved(VoiceClass::Bed, 0.5));
    let line = rig
        .audio
        .play(tone(500.0, 2.0), reserved(VoiceClass::Bark, 0.5));
    rig.run(0.1);
    let shot = tone(1_000.0, 1.0);
    let shots: Vec<VoiceHandle> = (0..100u8)
        .map(|priority| {
            rig.audio.play(
                Arc::clone(&shot),
                Play {
                    priority,
                    placement: Placement::At(vec3(3.0, 0.0, -4.0), RANGE),
                    ..Play::default()
                },
            )
        })
        .collect();
    rig.run(0.1);
    assert_eq!(rig.mixer.playing(), EVENT_VOICES + 4);
    let real: Vec<usize> = (0..100).filter(|&p| rig.audio.is_real(shots[p])).collect();
    assert_eq!(
        real,
        (44..100).collect::<Vec<_>>(),
        "the 56 highest priorities"
    );
    assert!(
        shots.iter().all(|&v| rig.audio.is_live(v)),
        "the rest are virtual"
    );
    for voice in crossfade.into_iter().chain([bed, line]) {
        assert!(rig.audio.is_real(voice));
    }
}

#[test]
fn equal_priorities_rank_by_audible_volume() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let shot = tone(1_000.0, 1.0);
    // 80 voices at 1 m to 40 m: the 56 nearest are the loudest.
    let shots: Vec<_> = (0..80)
        .map(|i| {
            let z = 1.0 + 38.0 * i as f32 / 80.0;
            rig.audio.play(
                Arc::clone(&shot),
                Play {
                    placement: Placement::At(vec3(0.0, 0.0, -z), RANGE),
                    ..Play::default()
                },
            )
        })
        .collect();
    rig.run(0.05);
    let real: Vec<usize> = (0..80).filter(|&i| rig.audio.is_real(shots[i])).collect();
    assert_eq!(real, (0..56).collect::<Vec<_>>());

    // The listener walks to the far end: the farthest voices take over.
    rig.audio.set_listener(Listener {
        position: vec3(0.0, 0.0, -39.5),
        ..Listener::default()
    });
    rig.frames(0.1);
    let real: Vec<usize> = (0..80).filter(|&i| rig.audio.is_real(shots[i])).collect();
    assert_eq!(real, (24..80).collect::<Vec<_>>());
}

// req: ENG-AUD-009
#[test]
fn a_virtual_voice_keeps_its_time_and_resumes_from_it() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    // A 10 s loop whose level tells where it is: frame i is i / length of full scale.
    let frames = 10 * RATE as usize;
    let samples = (0..frames)
        .map(|i| (i as f64 / frames as f64 * 32_767.0) as i16)
        .collect();
    let ramp = Arc::new(SoundData::new(RATE, 1, samples).unwrap());
    let voice = rig.audio.play(
        ramp,
        Play {
            looping: true,
            ..Play::default()
        },
    );
    rig.frames(2.0);

    // At 2 s, 56 voices of a higher priority take every real voice.
    let rivals: Vec<_> = (0..EVENT_VOICES)
        .map(|_| {
            rig.audio.play(
                silence(1.0),
                Play {
                    priority: 255,
                    looping: true,
                    ..Play::default()
                },
            )
        })
        .collect();
    let out = rig.frames(3.0);
    assert!(rig.audio.is_live(voice) && !rig.audio.is_real(voice));
    assert!(
        out[480..].iter().all(|&s| s == 0.0),
        "the virtual voice isn't mixed"
    );

    // At 5 s they stop, and it becomes real again.
    for rival in rivals {
        rig.audio.stop(rival);
    }
    let out = rig.frames(0.1);
    assert!(rig.audio.is_real(voice));
    let left: Vec<f32> = out.as_chunks::<2>().0.iter().map(|f| f[0]).collect();
    let resumed = left.iter().position(|&s| s > 0.0).unwrap();
    let resumed_at = 5.0 + resumed as f64 / f64::from(RATE);
    assert!(
        (resumed_at - 5.0).abs() <= 0.02,
        "real again at {resumed_at} s"
    );
    // Once its start ramp is over, its level gives its time.
    let after_ramp = resumed + 240;
    let time = f64::from(left[after_ramp] / FRAC_1_SQRT_2) * 10.0;
    let now = 5.0 + after_ramp as f64 / f64::from(RATE);
    assert!(
        (time - now).abs() <= 0.02,
        "at {now} s it plays its {time} s point"
    );
}

// req: ENG-AUD-010
#[test]
fn music_and_voice_over_are_never_made_virtual() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let music = rig
        .audio
        .play(tone(200.0, 3.0), reserved(VoiceClass::Music, 0.5));
    let line = rig
        .audio
        .play(tone(500.0, 3.0), reserved(VoiceClass::Bark, 0.5));
    let before = rig.frames(0.5);
    let tail = rig.tail(&before, 0.01);
    let levels = [
        (200.0, tone_db(tail, 2, 200.0)),
        (500.0, tone_db(tail, 2, 500.0)),
    ];

    let shot = tone(1_000.0, 0.5);
    for _ in 0..200 {
        rig.audio.play(
            Arc::clone(&shot),
            Play {
                volume: 0.001,
                priority: 255,
                ..Play::default()
            },
        );
    }
    let out = rig.frames(1.0);
    assert_no_gap(&out, &levels, 0.5, 0.5);
    assert!(rig.audio.is_real(music) && rig.audio.is_real(line));
}

// req: ENG-AUD-043
#[test]
fn music_beds_and_voice_over_have_reserved_real_voices() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let shot = tone(1_000.0, 2.0);
    for _ in 0..EVENT_VOICES {
        rig.audio.play(
            Arc::clone(&shot),
            Play {
                volume: 0.001,
                priority: 255,
                looping: true,
                ..Play::default()
            },
        );
    }
    rig.frames(0.1);
    assert_eq!(rig.mixer.playing(), EVENT_VOICES);

    // A crossfade's two tracks, a bed, and four lines, all started at once.
    let reserved_plays = [
        (VoiceClass::Music, 200.0, 0.6),
        (VoiceClass::Music, 300.0, 0.3),
        (VoiceClass::Bed, 400.0, 0.4),
        (VoiceClass::Bark, 500.0, 0.2),
        (VoiceClass::Bark, 600.0, 0.2),
        (VoiceClass::Bark, 700.0, 0.2),
        (VoiceClass::Bark, 800.0, 0.2),
    ];
    for (class, freq, volume) in reserved_plays {
        rig.audio.play(tone(freq, 3.0), reserved(class, volume));
    }
    let out = rig.frames(1.0);
    assert_eq!(rig.mixer.playing(), EVENT_VOICES + reserved_plays.len());
    // Voice-over ducks music and ambience by up to 6 dB; nothing drops out.
    let ducked: Vec<_> = reserved_plays[..3]
        .iter()
        .map(|&(_, freq, volume)| (freq, db(volume)))
        .collect();
    let lines: Vec<_> = reserved_plays[3..]
        .iter()
        .map(|&(_, freq, volume)| (freq, db(volume)))
        .collect();
    assert_no_gap(&out, &ducked, 6.5, 0.5);
    assert_no_gap(&out, &lines, 0.5, 0.5);
}

// req: ENG-AUD-051
#[test]
fn beyond_512_virtual_voices_the_lowest_ranked_are_dropped() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let loop_sound = tone(500.0, 1.0);
    // Three at each priority from 0 to 199, all beyond their maximum distance.
    let voices: Vec<(u8, VoiceHandle)> = (0..600)
        .map(|i| {
            let priority = (i / 3) as u8;
            let voice = rig.audio.play(
                Arc::clone(&loop_sound),
                Play {
                    priority,
                    looping: true,
                    placement: Placement::At(vec3(0.0, 0.0, -50.0), RANGE),
                    ..Play::default()
                },
            );
            (priority, voice)
        })
        .collect();
    rig.run(0.05);
    assert_eq!(rig.mixer.playing(), 0, "out of range is virtual at once");
    assert_eq!(rig.audio.live_voices(), VIRTUAL_VOICES);
    let kept = voices.iter().filter(|(_, v)| rig.audio.is_live(*v));
    let dropped = voices.iter().filter(|(_, v)| !rig.audio.is_live(*v));
    let lowest_kept = kept.map(|(p, _)| *p).min().unwrap();
    let highest_dropped = dropped.map(|(p, _)| *p).max().unwrap();
    assert!(
        lowest_kept >= highest_dropped,
        "{lowest_kept} kept, {highest_dropped} dropped"
    );
    // The 88 dropped are the 87 below priority 29 and one at 29.
    assert_eq!(lowest_kept, 29);

    // The listener walks up to them: the 56 highest priorities become real.
    rig.audio.set_listener(Listener {
        position: vec3(0.0, 0.0, -45.0),
        ..Listener::default()
    });
    rig.run(0.05);
    let real = voices.iter().filter(|(_, v)| rig.audio.is_real(*v));
    assert!(real.clone().all(|(p, _)| *p >= 181));
    assert_eq!(real.count(), EVENT_VOICES);
}

#[test]
fn a_virtual_one_shot_that_ends_while_virtual_is_gone() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let voice = rig.audio.play(
        tone(500.0, 0.5),
        Play {
            placement: Placement::At(vec3(0.0, 0.0, -50.0), RANGE),
            ..Play::default()
        },
    );
    rig.frames(0.3);
    assert!(rig.audio.is_live(voice) && !rig.audio.is_real(voice));
    assert!((rig.audio.position(voice).unwrap() - 0.3).abs() < 0.02);
    rig.frames(0.3);
    assert!(!rig.audio.is_live(voice));
}

#[test]
fn an_occluded_voice_ranks_below_a_clear_one_and_keeps_its_occlusion_while_virtual() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let shot = tone(1_000.0, 2.0);
    let at = |z: f32| Play {
        looping: true,
        placement: Placement::At(vec3(0.0, 0.0, -z), RANGE),
        ..Play::default()
    };
    // 56 voices at 2 m; the nearest one is walled off.
    let near = rig.audio.play(Arc::clone(&shot), at(1.5));
    let others: Vec<_> = (0..55)
        .map(|_| rig.audio.play(Arc::clone(&shot), at(2.0)))
        .collect();
    rig.frames(0.1);
    rig.audio.set_occluded(near, true);
    rig.frames(0.3);
    assert!(rig.audio.is_real(near));
    // A 57th at 2 m is louder than the occluded one at 1.5 m: 9 dB down is more than the
    // 2.5 dB nearer.
    let late = rig.audio.play(shot, at(2.0));
    rig.frames(0.1);
    assert!(rig.audio.is_real(late));
    assert!(!rig.audio.is_real(near) && rig.audio.is_live(near));
    assert!(others.iter().all(|&v| rig.audio.is_real(v)));
    // While virtual, no ray is cast and it stays occluded, so it stays virtual.
    rig.frames(0.5);
    assert!(!rig.audio.is_real(near));
}

/// A long bark or line, `metres` in front of the listener.
fn voice_over(class: VoiceClass, metres: f32) -> (Sound, Play) {
    let distances = match class {
        VoiceClass::Line => Distances {
            min: 2.0,
            max: 20.0,
        },
        _ => Distances {
            min: 3.0,
            max: 30.0,
        },
    };
    let play = Play {
        class,
        bus: Bus::Voice,
        placement: Placement::At(vec3(0.0, 0.0, -metres), distances),
        ..Play::default()
    };
    (tone(300.0, 10.0), play)
}

// req: ENG-AUD-050
#[test]
fn a_line_cuts_off_the_farthest_bark_and_a_bark_replaces_only_a_farther_one() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let bark = |rig: &mut Rig, metres: f32| {
        let (sound, play) = voice_over(VoiceClass::Bark, metres);
        rig.audio.play(sound, play)
    };
    let barks: Vec<_> = [5.0, 10.0, 15.0, 20.0]
        .into_iter()
        .map(|m| bark(&mut rig, m))
        .collect();
    rig.frames(0.1);
    assert!(barks.iter().all(|&b| rig.audio.is_real(b)));

    // The line takes the 20 m bark's voice, and starts in the frame after it faded out.
    let (sound, play) = voice_over(VoiceClass::Line, 3.0);
    let line = rig.audio.play(sound, play);
    rig.frames(1.0 / 60.0);
    assert!(!rig.audio.is_live(barks[3]), "the 20 m bark is cut off");
    rig.frames(1.0 / 60.0);
    assert!(rig.audio.is_real(line));
    assert!(barks[..3].iter().all(|&b| rig.audio.is_real(b)));

    // A bark at 8 m replaces the 15 m one; the line is never replaced by a bark.
    let at_8 = bark(&mut rig, 8.0);
    rig.frames(2.0 / 60.0);
    assert!(!rig.audio.is_live(barks[2]), "the 15 m bark is cut off");
    assert!(rig.audio.is_real(at_8));

    // A bark at 25 m is farther than every playing bark, so it is dropped.
    let at_25 = bark(&mut rig, 25.0);
    rig.frames(2.0 / 60.0);
    assert!(!rig.audio.is_live(at_25));
    for voice in [line, barks[0], barks[1], at_8] {
        assert!(rig.audio.is_real(voice));
    }
}

#[test]
fn a_line_with_four_lines_playing_cuts_off_the_oldest_line() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let lines: Vec<_> = (0..5)
        .map(|i| {
            let (sound, play) = voice_over(VoiceClass::Line, 2.0 + i as f32);
            let voice = rig.audio.play(sound, play);
            rig.frames(2.0 / 60.0);
            voice
        })
        .collect();
    assert!(!rig.audio.is_live(lines[0]));
    assert!(lines[1..].iter().all(|&l| rig.audio.is_real(l)));
}
