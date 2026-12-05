use std::sync::Arc;

use mudwright_core::math::{Quat, Vec3, vec3};

use crate::testing::{Rig, channel_energy, level_db, tone, tone_db};
use crate::{
    Bus, CENTER, ChannelLayout, Distances, LFE, Listener, Placement, Play, Sound, SoundData,
    VoiceClass,
};

/// The distances of the attenuation tests: the per-step bound of ENG-AUD-012 needs a range
/// long enough for the fade to drop below −60 dB first.
const RANGE: Distances = Distances {
    min: 1.0,
    max: 40.0,
};

fn looping(placement: Placement) -> Play {
    Play {
        looping: true,
        placement,
        ..Play::default()
    }
}

fn at(x: f32, y: f32, z: f32) -> Placement {
    Placement::At(vec3(x, y, z), RANGE)
}

// req: ENG-AUD-012
#[test]
fn a_positional_voice_is_full_within_its_minimum_distance_and_silent_at_its_maximum() {
    for layout in ChannelLayout::ALL {
        let mut rig = Rig::new(layout);
        let t = tone(1_000.0, 1.0);
        let flat = rig.audio.play(Arc::clone(&t), looping(Placement::Flat));
        let out = rig.run(0.1);
        let flat_db = level_db(rig.tail(&out, 0.05), rig.channels);
        assert!(
            flat_db.abs() < 0.01,
            "a full-scale tone measures 0 dB: {flat_db}"
        );
        rig.audio.stop(flat);
        rig.run(0.05);
        let near = rig.audio.play(t, looping(at(0.0, 0.0, -0.5)));
        let out = rig.run(0.1);
        let near_db = level_db(rig.tail(&out, 0.05), rig.channels);
        assert!(
            (near_db - flat_db).abs() <= 0.5,
            "{layout:?}: {near_db} vs {flat_db}"
        );
        rig.audio.set_position(near, vec3(0.0, 0.0, -40.0));
        let out = rig.run(0.1);
        let far_db = level_db(rig.tail(&out, 0.05), rig.channels);
        assert!(
            far_db < -90.0,
            "{layout:?}: {far_db} dB at the maximum distance"
        );
    }
}

// req: ENG-AUD-012
#[test]
fn moving_from_the_minimum_to_the_maximum_distance_changes_the_level_by_at_most_half_a_db_per_cm() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let voice = rig
        .audio
        .play(tone(1_000.0, 1.0), looping(at(0.0, 0.0, -1.0)));
    rig.run(0.02);
    let mut last: Option<f64> = None;
    let mut loud = 0;
    for cm in 100..=4_000 {
        rig.audio
            .set_position(voice, vec3(0.0, 0.0, -(cm as f32) / 100.0));
        // The gain ramps over 5 ms; the last 10 ms measure the new level.
        let out = rig.run(0.02);
        let db = level_db(rig.tail(&out, 0.01), rig.channels);
        if let Some(prev) = last
            && (prev > -60.0 || db > -60.0)
        {
            assert!(
                (db - prev).abs() <= 0.5,
                "{cm} cm: {prev:.3} dB to {db:.3} dB"
            );
            loud += 1;
        }
        last = Some(db);
    }
    assert!(
        loud > 3_000,
        "most of the range is above -60 dB: {loud} steps"
    );
    assert!(last.is_some_and(|db| db < -90.0));
}

// req: ENG-AUD-013
#[test]
fn a_tone_to_the_left_goes_to_the_left_channels_and_never_to_center_or_lfe() {
    let turned_right = Listener {
        position: Vec3::ZERO,
        rotation: Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2),
    };
    for layout in ChannelLayout::ALL {
        let right: Vec<usize> = layout.left_channels().iter().map(|c| c + 1).collect();
        // To the left, to the right, and ahead in the world but left of a listener turned
        // to the right.
        let cases = [
            (
                Listener::default(),
                at(-5.0, 0.0, 0.0),
                layout.left_channels().to_vec(),
            ),
            (Listener::default(), at(5.0, 1.0, 0.0), right),
            (
                turned_right,
                at(0.0, 0.0, -5.0),
                layout.left_channels().to_vec(),
            ),
        ];
        for (listener, placement, side) in cases {
            let mut rig = Rig::new(layout);
            rig.audio.set_listener(listener);
            rig.audio.play(tone(1_000.0, 1.0), looping(placement));
            let out = rig.run(0.1);
            let energy = channel_energy(rig.tail(&out, 0.05), rig.channels);
            let total: f64 = energy.iter().sum();
            let on_side: f64 = side.iter().map(|&c| energy[c]).sum();
            assert!(total > 0.0);
            assert!(
                on_side >= 0.9 * total,
                "{layout:?} {placement:?}: {energy:?}"
            );
            if rig.channels > 2 {
                assert_eq!((energy[CENTER], energy[LFE]), (0.0, 0.0), "{layout:?}");
            }
        }
    }
}

/// One looping tone per bus, each at its own frequency, with whole cycles in 50 ms.
const BUS_TONES: [(Bus, VoiceClass, f64); 5] = [
    (Bus::Music, VoiceClass::Music, 200.0),
    (Bus::Ambience, VoiceClass::Bed, 300.0),
    (Bus::Effects, VoiceClass::Event, 500.0),
    (Bus::Voice, VoiceClass::Bark, 700.0),
    (Bus::Ui, VoiceClass::Event, 1_100.0),
];

// req: ENG-AUD-016
#[test]
fn a_bus_volume_of_zero_silences_that_bus_and_leaves_the_others() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    for (bus, class, freq) in BUS_TONES {
        rig.audio.play(
            tone(freq, 1.0),
            Play {
                bus,
                class,
                ..looping(Placement::Flat)
            },
        );
    }
    // The voice-over tone ducks music and ambience; its attack ends after 0.3 s.
    let out = rig.run(0.5);
    let before = BUS_TONES.map(|(.., freq)| tone_db(rig.tail(&out, 0.05), 2, freq));
    for (i, (bus, ..)) in BUS_TONES.iter().enumerate() {
        rig.audio.set_bus_volume(*bus, 0.0);
        let out = rig.run(0.1);
        for (j, (other, _, freq)) in BUS_TONES.iter().enumerate() {
            let db = tone_db(rig.tail(&out, 0.05), 2, *freq);
            if i == j {
                assert!(db < -90.0, "{bus:?} at volume 0 measures {db} dB");
            } else {
                assert!(
                    (db - before[j]).abs() <= 0.5,
                    "{other:?} with {bus:?} at 0: {db}"
                );
            }
        }
        rig.audio.set_bus_volume(*bus, 1.0);
        rig.run(0.1);
    }
    rig.audio.set_master_volume(0.0);
    let out = rig.run(0.1);
    assert!(
        level_db(rig.tail(&out, 0.05), 2) < -90.0,
        "the master bus silences every bus"
    );
}

fn music_and_line() -> (Rig, f64) {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let music = Play {
        class: VoiceClass::Music,
        bus: Bus::Music,
        ..looping(Placement::Flat)
    };
    rig.audio.play(tone(200.0, 1.0), music);
    let out = rig.run(0.5);
    let before = tone_db(rig.tail(&out, 0.1), 2, 200.0);
    (rig, before)
}

fn line(placement: Placement, seconds: f64) -> (Sound, Play) {
    let class = match placement {
        Placement::Flat => VoiceClass::Line,
        Placement::At(..) => VoiceClass::Bark,
    };
    let play = Play {
        class,
        bus: Bus::Voice,
        placement,
        ..Play::default()
    };
    (tone(700.0, seconds), play)
}

// req: ENG-AUD-017
#[test]
fn voice_over_ducks_music_by_6_db_and_it_returns_within_1_1_s_of_the_line_ending() {
    let (mut rig, before) = music_and_line();
    let (sound, play) = line(Placement::Flat, 2.0);
    let voice = rig.audio.play(sound, play);
    let out = rig.run(0.5);
    let ducked = tone_db(rig.tail(&out, 0.1), 2, 200.0);
    assert!(
        (before - ducked - 6.0).abs() <= 0.5,
        "ducked by {} dB",
        before - ducked
    );
    rig.run(1.5);
    assert!(!rig.audio.is_live(voice), "the 2 s line has ended");
    let out = rig.run(1.1);
    let after = tone_db(rig.tail(&out, 0.1), 2, 200.0);
    assert!(
        (after - before).abs() <= 0.5,
        "{after} dB after the line, {before} dB before"
    );
}

// req: ENG-AUD-017
#[test]
fn a_paused_line_and_a_bark_beyond_its_maximum_distance_leave_the_music_unducked() {
    let (mut rig, before) = music_and_line();
    let (sound, play) = line(Placement::Flat, 5.0);
    let voice = rig.audio.play(sound, play);
    let out = rig.run(0.5);
    assert!(before - tone_db(rig.tail(&out, 0.1), 2, 200.0) > 5.5);
    rig.audio.set_paused(voice, true);
    let out = rig.run(1.1);
    let paused = tone_db(rig.tail(&out, 0.1), 2, 200.0);
    assert!(
        (paused - before).abs() <= 0.5,
        "{paused} dB with the line paused"
    );
    rig.audio.stop(voice);
    rig.run(0.05);

    let (sound, play) = line(at(0.0, 0.0, -50.0), 2.0);
    rig.audio.play(sound, play);
    let out = rig.run(1.0);
    for window in out.as_chunks::<4_800>().0 {
        let db = tone_db(window, 2, 200.0);
        assert!((db - before).abs() <= 0.5, "{db} dB during a bark at 50 m");
    }
}

#[test]
fn a_voice_resumes_where_it_was_paused_and_reports_its_position() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let voice = rig.audio.play(tone(500.0, 2.0), Play::default());
    rig.run(0.5);
    let at_pause = rig.audio.position(voice).unwrap();
    assert!((at_pause - 0.5).abs() < 0.011, "{at_pause}");
    rig.audio.set_paused(voice, true);
    rig.run(1.0);
    let paused = rig.audio.position(voice).unwrap();
    assert!(
        (paused - at_pause).abs() < 0.011,
        "the fade out moves 5 ms at most: {paused}"
    );
    rig.audio.set_paused(voice, false);
    rig.run(0.3);
    assert!((rig.audio.position(voice).unwrap() - paused - 0.3).abs() < 0.011);
}

#[test]
fn starts_and_stops_ramp_over_5_ms() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    // A constant full-scale signal shows the ramp's shape.
    let dc = Arc::new(SoundData::new(48_000, 1, vec![32_767; 48_000]).unwrap());
    let voice = rig.audio.play(
        dc,
        Play {
            looping: true,
            ..Play::default()
        },
    );
    let out = rig.run(0.01);
    let left: Vec<f32> = out.as_chunks::<2>().0.iter().map(|f| f[0]).collect();
    let full = std::f32::consts::FRAC_1_SQRT_2;
    assert!(
        left[0] < 0.01 && left[0] > 0.0,
        "starts near silence: {}",
        left[0]
    );
    assert!(
        (left[119] - full / 2.0).abs() < 0.01,
        "half way after 2.5 ms: {}",
        left[119]
    );
    assert!((left[239] - full).abs() < 1e-3 && (left[479] - full).abs() < 1e-3);
    assert!(
        left.windows(2).all(|w| (w[1] - w[0]).abs() < 0.004),
        "no step clicks"
    );
    rig.audio.stop(voice);
    let out = rig.run(0.01);
    assert!(out.as_chunks::<2>().0.get(240).is_some_and(|f| f[0] == 0.0));
    assert!(!rig.audio.is_live(voice));
}

#[test]
fn a_full_class_and_an_empty_sound_end_the_play_at_once() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let music = Play {
        class: VoiceClass::Music,
        ..Play::default()
    };
    let t = tone(200.0, 1.0);
    let voices: Vec<_> = (0..3)
        .map(|_| rig.audio.play(Arc::clone(&t), music))
        .collect();
    let empty = Arc::new(SoundData::new(48_000, 1, Vec::new()).unwrap());
    let silent = rig.audio.play(Arc::clone(&empty), Play::default());
    rig.run(0.01);
    assert_eq!(rig.mixer.playing(), 2, "music has two real voices");
    assert!(rig.audio.is_live(voices[0]) && rig.audio.is_live(voices[1]));
    assert!(!rig.audio.is_live(voices[2]) && !rig.audio.is_live(silent));
    assert_eq!(
        Arc::strong_count(&empty),
        1,
        "the empty sound came back and was released"
    );
}

// req: ENG-AUD-031
#[test]
fn the_mixer_adapts_to_a_new_device_format_and_keeps_playing() {
    use mudwright_platform::audio::{AudioSource, OutputFormat};

    let mut rig = Rig::new(ChannelLayout::Stereo);
    let voice = rig.audio.play(tone(1_000.0, 1.0), looping(Placement::Flat));
    let out = rig.run(0.1);
    let before = level_db(rig.tail(&out, 0.05), rig.channels);

    // A 7.1 headset at 44.1 kHz becomes the default device.
    let headset = OutputFormat {
        rate: 44_100,
        channels: 8,
    };
    let format = rig.mixer.format(headset);
    assert_eq!(format, headset);
    let mut out = vec![0.0; 4_410 * 8];
    for chunk in out.chunks_mut(441 * 8) {
        rig.mixer.fill(format, chunk);
        rig.audio.poll();
    }
    let tail = &out[out.len() - 2_205 * 8..];
    let after = level_db(tail, 8);
    assert!(
        (after - before).abs() <= 0.5,
        "{after} dB in 7.1 vs {before} dB in stereo"
    );
    let energy = channel_energy(tail, 8);
    assert!(
        energy[2..].iter().all(|&e| e < 1e-9),
        "a flat voice stays on the front pair: {energy:?}"
    );
    // 50 cycles of 1 kHz in 50 ms at the new rate cross zero about 100 times.
    let crossings = tail
        .iter()
        .step_by(8)
        .collect::<Vec<_>>()
        .windows(2)
        .filter(|w| (*w[0] < 0.0) != (*w[1] < 0.0))
        .count();
    assert!(
        (98..=102).contains(&crossings),
        "{crossings} zero crossings"
    );
    assert!(rig.audio.is_live(voice));

    let mono = OutputFormat {
        rate: 48_000,
        channels: 1,
    };
    assert_eq!(
        rig.mixer.format(mono).channels,
        2,
        "mono gets the stereo mix"
    );
}
