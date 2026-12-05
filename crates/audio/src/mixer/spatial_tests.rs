//! Occlusion, the reverb, and conversation lines in the mixer.

use std::f64::consts::TAU;
use std::sync::Arc;

use mudwright_core::math::{Quat, Vec3, vec3};

use crate::testing::{RATE, Rig, channel_energy, level_db, tone, tone_db};
use crate::{
    Bus, ChannelLayout, Distances, Listener, Placement, Play, ReverbPreset, Sound, SoundData,
    VoiceClass,
};

const RANGE: Distances = Distances {
    min: 1.0,
    max: 40.0,
};

/// The test tone: 480 Hz with a 6 kHz partial 19 dB below it, so it has energy above 4 kHz
/// and most of it lower, like most sounds. Both fit whole cycles into a 1/60 s frame.
fn test_tone(seconds: f64) -> Sound {
    let frames = (seconds * f64::from(RATE)).round() as usize;
    let samples = (0..frames)
        .map(|i| {
            let t = i as f64 / f64::from(RATE);
            let s = 0.8 * (TAU * 480.0 * t).sin() + 0.09 * (TAU * 6_000.0 * t).sin();
            (s * 32_767.0).round() as i16
        })
        .collect();
    Arc::new(SoundData::new(RATE, 1, samples).unwrap())
}

/// One full-scale sample after 20 ms of silence, so it plays after the voice's start ramp.
fn impulse() -> Sound {
    let mut samples = vec![0; 1_000];
    samples[960] = i16::MAX;
    Arc::new(SoundData::new(RATE, 1, samples).unwrap())
}

fn world(placement: Placement) -> Play {
    Play {
        looping: true,
        placement,
        ..Play::default()
    }
}

fn line(placement: Placement) -> Play {
    Play {
        class: VoiceClass::Line,
        bus: Bus::Voice,
        looping: true,
        placement,
        ..Play::default()
    }
}

/// The decay time of the reverb tail in `out`, from its energy decay curve: three times the
/// time the curve takes to fall from −5 to −25 dB, measured from `from` seconds on.
fn decay_time(out: &[f32], channels: usize, from: f64) -> f64 {
    let energy: Vec<f64> = out
        .chunks_exact(channels)
        .map(|f| f.iter().map(|&s| f64::from(s) * f64::from(s)).sum())
        .collect();
    let start = (from * f64::from(RATE)) as usize;
    let mut curve = vec![0.0; energy.len() - start];
    let mut sum = 0.0;
    for i in (start..energy.len()).rev() {
        sum += energy[i];
        curve[i - start] = sum;
    }
    let total = curve[0];
    let crossing = |db: f64| {
        let level = total * 10f64.powf(db / 10.0);
        curve.iter().position(|&c| c < level).unwrap() as f64 / f64::from(RATE)
    };
    3.0 * (crossing(-25.0) - crossing(-5.0))
}

// req: ENG-AUD-014
#[test]
fn an_occluded_world_sound_is_at_least_6_db_quieter_and_12_db_quieter_above_4_khz() {
    for layout in ChannelLayout::ALL {
        let mut rig = Rig::new(layout);
        let voice = rig.audio.play(
            test_tone(1.0),
            world(Placement::At(vec3(0.0, 0.0, -5.0), RANGE)),
        );
        let out = rig.run(0.5);
        let open = rig.tail(&out, 0.1);
        let (open_db, open_high) = (
            level_db(open, rig.channels),
            tone_db(open, rig.channels, 6_000.0),
        );
        rig.audio.set_occluded(voice, true);
        let out = rig.run(0.5);
        let shut = rig.tail(&out, 0.1);
        let (shut_db, shut_high) = (
            level_db(shut, rig.channels),
            tone_db(shut, rig.channels, 6_000.0),
        );
        assert!(
            open_db - shut_db >= 6.0,
            "{layout:?}: {open_db} to {shut_db}"
        );
        assert!(
            open_high - shut_high >= 12.0,
            "{layout:?}: 6 kHz from {open_high} to {shut_high}"
        );
        // Clear again, it returns to its open level.
        rig.audio.set_occluded(voice, false);
        let out = rig.run(0.5);
        let back = level_db(rig.tail(&out, 0.1), rig.channels);
        assert!(
            (back - open_db).abs() < 0.1,
            "{layout:?}: {back} vs {open_db}"
        );
    }
}

// req: ENG-AUD-014
#[test]
fn walking_behind_a_wall_changes_the_level_by_at_most_1_db_per_frame() {
    let mut rig = Rig::new(ChannelLayout::Surround71);
    let source = vec3(0.0, 0.0, 0.0);
    let voice = rig
        .audio
        .play(test_tone(3.0), world(Placement::At(source, RANGE)));
    // The listener walks 180° around the source at 5 m, facing it; the ray is blocked from
    // halfway, and cleared again on the way back.
    let mut levels = Vec::new();
    for frame in 0..240 {
        let turn = if frame < 120 { frame } else { 240 - frame } as f32;
        let angle = turn / 120.0 * std::f32::consts::PI;
        let position = vec3(5.0 * angle.sin(), 0.0, 5.0 * angle.cos());
        rig.audio.set_listener(Listener {
            position,
            rotation: Quat::from_rotation_y(angle),
        });
        rig.audio.set_occluded(voice, turn >= 60.0);
        let out = rig.run(1.0 / 60.0);
        if frame >= 2 {
            levels.push(level_db(&out, rig.channels));
        }
    }
    let quietest = levels.iter().copied().fold(f64::INFINITY, f64::min);
    let loudest = levels.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    assert!(
        loudest - quietest >= 6.0,
        "it is occluded: {loudest} to {quietest}"
    );
    for pair in levels.windows(2) {
        assert!(
            (pair[1] - pair[0]).abs() <= 1.0,
            "a step from {} to {} dB",
            pair[0],
            pair[1]
        );
    }
}

// req: ENG-AUD-015
#[test]
fn the_decay_time_follows_the_reverb_preset_within_1_s_of_a_change() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let near = Placement::At(vec3(0.0, 0.0, -0.5), RANGE);
    let shot = Play {
        placement: near,
        ..Play::default()
    };
    // The region default, then the listener enters a hall's volume and leaves it again.
    rig.audio.set_reverb(ReverbPreset::SmallRoom, 1.0);
    rig.run(2.0);
    for (preset, record) in [
        (ReverbPreset::Hall, 5.0),
        (ReverbPreset::SmallRoom, 2.0),
        (ReverbPreset::Cave, 9.0),
    ] {
        rig.audio.set_reverb(preset, 1.0);
        rig.run(1.0);
        rig.audio.play(impulse(), shot);
        let out = rig.run(record);
        let measured = decay_time(&out, rig.channels, 0.03);
        let expected = f64::from(preset.decay());
        assert!(
            (measured - expected).abs() <= 0.1 * expected,
            "{preset:?}: {measured} s, expected {expected} s"
        );
    }
}

// req: ENG-AUD-015
#[test]
fn the_wet_level_follows_the_preset_and_its_scale() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let near = Placement::At(vec3(0.0, 0.0, -0.5), RANGE);
    let shot = Play {
        placement: near,
        ..Play::default()
    };
    let tail = |rig: &mut Rig| {
        rig.audio.play(impulse(), shot);
        let out = rig.run(6.0);
        // The impulse plays at frame 960, its tail from the shortest comb on.
        let tail = &out[1_000 * rig.channels..];
        10.0 * (tail
            .iter()
            .map(|&s| f64::from(s) * f64::from(s))
            .sum::<f64>())
        .log10()
    };
    rig.audio.set_reverb(ReverbPreset::None, 1.0);
    rig.run(1.0);
    assert!(tail(&mut rig) < -90.0, "`none` has no reverb");
    rig.audio.set_reverb(ReverbPreset::Hall, 1.0);
    rig.run(1.0);
    let full = tail(&mut rig);
    assert!((full + 8.0).abs() < 1.0, "the hall is −8 dB wet: {full}");
    rig.audio.set_reverb(ReverbPreset::Hall, 0.5);
    rig.run(1.0);
    let half = tail(&mut rig);
    assert!((full - half - 6.02).abs() < 0.2, "{full} then {half}");
}

// req: ENG-AUD-029
#[test]
fn a_conversation_line_is_never_occluded_and_sends_nothing_to_the_reverb() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    rig.audio.set_reverb(ReverbPreset::Cave, 1.0);
    let speaker = Placement::At(
        vec3(1.0, 0.0, -3.0),
        Distances {
            min: 2.0,
            max: 20.0,
        },
    );
    let voice = rig.audio.play(tone(700.0, 3.0), line(speaker));
    let out = rig.run(1.0);
    let clear = level_db(rig.tail(&out, 0.1), 2);
    rig.audio.set_occluded(voice, true);
    let out = rig.run(0.5);
    let walled = level_db(rig.tail(&out, 0.1), 2);
    assert!((clear - walled).abs() <= 0.5, "{clear} then {walled} dB");
    rig.audio.stop(voice);
    let out = rig.run(0.5);
    assert!(
        level_db(rig.tail(&out, 0.4), 2) < -90.0,
        "no reverb tail after the line"
    );
}

// req: ENG-AUD-029
#[test]
fn a_conversation_line_is_panned_by_half_its_angle() {
    let layout = ChannelLayout::Surround51;
    let energy = |play: Play| {
        let mut rig = Rig::new(layout);
        rig.audio.play(tone(500.0, 1.0), play);
        let out = rig.run(0.3);
        channel_energy(rig.tail(&out, 0.1), rig.channels)
    };
    let close = Distances {
        min: 10.0,
        max: 20.0,
    };
    let left = |degrees: f32| {
        let r = degrees.to_radians();
        Placement::At(Vec3::new(-2.0 * r.sin(), 0.0, -2.0 * r.cos()), close)
    };
    let line_at_90 = energy(line(left(90.0)));
    let bark_at_45 = energy(Play {
        class: VoiceClass::Bark,
        bus: Bus::Voice,
        ..world(left(45.0))
    });
    let total: f64 = line_at_90.iter().sum();
    for (c, (l, b)) in line_at_90.iter().zip(&bark_at_45).enumerate() {
        assert!(
            (l - b).abs() <= 0.01 * total,
            "channel {c}: {l} for the line, {b} for the bark"
        );
    }
}
