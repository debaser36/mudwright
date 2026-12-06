//! What the application state and window focus let play (ENG-AUD, Application states).

use std::sync::Arc;

use mudwright_core::math::vec3;

use crate::testing::{Rig, level_db, tone, tone_db};
use crate::{
    AudioMode, Bus, ChannelLayout, Distances, Placement, Play, ReverbPreset, Sound, VoiceClass,
    VoiceHandle,
};

/// 10 ms windows at 48 kHz: every test tone, a multiple of 100 Hz, has whole cycles in one.
const WINDOW: usize = 480;

const NEAR: Distances = Distances {
    min: 1.0,
    max: 40.0,
};

const HELD: AudioMode = AudioMode {
    hold_world: true,
    music: 1.0,
    muted: false,
};

fn plays(class: VoiceClass, bus: Bus, placement: Placement, looping: bool) -> Play {
    Play {
        class,
        bus,
        placement,
        looping,
        ..Play::default()
    }
}

fn near() -> Placement {
    Placement::At(vec3(1.0, 0.0, -2.0), NEAR)
}

/// The level of each 10 ms window of `out`, at `freq`.
fn windows(out: &[f32], channels: usize, freq: f64) -> Vec<f64> {
    out.chunks_exact(WINDOW * channels)
        .map(|w| tone_db(w, channels, freq))
        .collect()
}

/// Music at 400 Hz, a bed at 300 Hz, and a world sound at 1 kHz, all looping.
fn music_bed_and_world(rig: &mut Rig) -> VoiceHandle {
    rig.audio.play(
        tone(400.0, 1.0),
        plays(VoiceClass::Music, Bus::Music, Placement::Flat, true),
    );
    rig.audio.play(
        tone(300.0, 1.0),
        plays(VoiceClass::Bed, Bus::Ambience, Placement::Flat, true),
    );
    rig.audio.play(
        tone(1_000.0, 1.0),
        plays(VoiceClass::Event, Bus::Effects, near(), true),
    )
}

// req: ENG-AUD-020
#[test]
fn music_and_beds_play_on_without_a_gap_while_world_sounds_are_held_for_5_s() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    music_bed_and_world(&mut rig);
    let out = rig.frames(1.0);
    let last = rig.tail(&out, 0.01);
    let (music, bed, world) = (
        tone_db(last, 2, 400.0),
        tone_db(last, 2, 300.0),
        tone_db(last, 2, 1_000.0),
    );
    assert!(world > -20.0, "the world sound plays: {world} dB");

    rig.audio.set_mode(HELD);
    let out = rig.frames(5.0);
    let (m, b, w) = (
        windows(&out, 2, 400.0),
        windows(&out, 2, 300.0),
        windows(&out, 2, 1_000.0),
    );
    assert_eq!(m.len(), 500);
    for i in 0..m.len() {
        assert!(
            (m[i] - music).abs() < 0.05 && (b[i] - bed).abs() < 0.05,
            "window {i}: music {} dB, bed {} dB, before {music}, {bed}",
            m[i],
            b[i]
        );
        // The world sound fades out over the ramp time at the hold's start.
        assert!(i == 0 || w[i] < -90.0, "window {i}: world {} dB", w[i]);
    }

    rig.audio.set_mode(AudioMode::default());
    let out = rig.frames(0.1);
    let resumed = tone_db(rig.tail(&out, 0.01), 2, 1_000.0);
    assert!((resumed - world).abs() < 0.05, "{resumed} vs {world}");
}

// req: ENG-AUD-021
#[test]
fn held_world_sounds_and_barks_stop_where_they_are_and_resume_there() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let sound = tone(1_000.0, 4.0);
    let one_shot = |class, bus, placement| plays(class, bus, placement, false);
    let event = rig.audio.play(
        Arc::clone(&sound),
        one_shot(VoiceClass::Event, Bus::Effects, near()),
    );
    let bark = rig.audio.play(
        Arc::clone(&sound),
        one_shot(VoiceClass::Bark, Bus::Voice, near()),
    );
    // A conversation line follows its line instead, and UI sounds play on.
    let long = tone(1_000.0, 20.0);
    let line = rig.audio.play(
        Arc::clone(&long),
        one_shot(VoiceClass::Line, Bus::Voice, Placement::Flat),
    );
    let ui = rig
        .audio
        .play(long, one_shot(VoiceClass::Event, Bus::Ui, Placement::Flat));
    rig.frames(2.0);
    let at = |rig: &Rig, v| rig.audio.position(v).unwrap();
    let (event_at, bark_at, line_at, ui_at) = (
        at(&rig, event),
        at(&rig, bark),
        at(&rig, line),
        at(&rig, ui),
    );
    assert!((event_at - 2.0).abs() < 0.01, "{event_at}");

    rig.audio.set_mode(HELD);
    rig.frames(10.0);
    for (name, voice, before) in [("event", event, event_at), ("bark", bark, bark_at)] {
        let now = at(&rig, voice);
        // It moves on only while it fades out, over the 5 ms ramp.
        assert!(
            now >= before && now - before < 0.01,
            "{name}: {before} s before, {now} s after"
        );
    }
    for (name, voice, before) in [("line", line, line_at), ("ui", ui, ui_at)] {
        let now = at(&rig, voice);
        assert!(
            (now - before - 10.0).abs() < 0.02,
            "{name}: {before} -> {now}"
        );
    }

    // Resumed, each plays its remaining 2 s, then ends.
    rig.audio.set_mode(AudioMode::default());
    rig.frames(1.95);
    assert!(rig.audio.is_live(event) && rig.audio.is_live(bark));
    rig.frames(0.1);
    assert!(!rig.audio.is_live(event) && !rig.audio.is_live(bark));
}

// req: ENG-AUD-021
#[test]
fn a_held_virtual_voice_keeps_its_place_too() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let sound = tone(1_000.0, 20.0);
    let others: Vec<_> = (0..crate::EVENT_VOICES)
        .map(|_| {
            let play = Play {
                priority: 255,
                ..plays(VoiceClass::Event, Bus::Effects, near(), true)
            };
            rig.audio.play(Arc::clone(&sound), play)
        })
        .collect();
    let low = Play {
        priority: 0,
        ..plays(VoiceClass::Event, Bus::Effects, near(), false)
    };
    let voice = rig.audio.play(sound, low);
    rig.frames(1.0);
    assert!(rig.audio.is_live(voice) && !rig.audio.is_real(voice));
    assert!(others.iter().all(|&v| rig.audio.is_real(v)));
    let before = rig.audio.position(voice).unwrap();
    assert!((before - 1.0).abs() < 0.02, "{before}");

    // A flush advances a virtual voice by the frame before it, under the mode of that frame:
    // the hold's first flush still advances the last frame that played.
    let frame = 1.0 / 60.0;
    rig.audio.set_mode(HELD);
    rig.frames(0.5);
    let held = rig.audio.position(voice).unwrap();
    assert!((held - before - frame).abs() < 1e-9, "{before} -> {held}");
    rig.frames(2.0);
    let still = rig.audio.position(voice).unwrap();
    assert!((still - held).abs() < 1e-9, "{held} -> {still}");
    rig.audio.set_mode(AudioMode::default());
    rig.frames(1.0);
    let after = rig.audio.position(voice).unwrap();
    assert!(
        (after - held - (1.0 - frame)).abs() < 1e-9,
        "{held} -> {after}"
    );
}

/// Music at 200 Hz, measured before any voice-over.
fn music(rig: &mut Rig) -> f64 {
    rig.audio.play(
        tone(200.0, 1.0),
        plays(VoiceClass::Music, Bus::Music, Placement::Flat, true),
    );
    let out = rig.run(0.5);
    tone_db(rig.tail(&out, 0.1), 2, 200.0)
}

// req: ENG-AUD-017, ENG-AUD-021
#[test]
fn a_held_bark_releases_the_ducking_and_a_line_that_plays_on_keeps_it() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let before = music(&mut rig);
    let bark = plays(VoiceClass::Bark, Bus::Voice, near(), false);
    rig.audio.play(tone(700.0, 10.0), bark);
    let out = rig.run(0.5);
    let ducked = tone_db(rig.tail(&out, 0.1), 2, 200.0);
    assert!((before - ducked - 6.0).abs() <= 0.5, "{before} -> {ducked}");
    rig.audio.set_mode(HELD);
    let out = rig.run(1.1);
    let held = tone_db(rig.tail(&out, 0.1), 2, 200.0);
    assert!((held - before).abs() <= 0.5, "{held} dB with the bark held");

    let line = plays(VoiceClass::Line, Bus::Voice, Placement::Flat, false);
    rig.audio.play(tone(700.0, 10.0), line);
    let out = rig.run(0.5);
    let ducked = tone_db(rig.tail(&out, 0.1), 2, 200.0);
    assert!(
        (before - ducked - 6.0).abs() <= 0.5,
        "{ducked} dB with a line during the hold"
    );
}

/// The peak of `samples` in dBFS.
fn peak_dbfs(samples: &[f32]) -> f64 {
    let peak = samples.iter().fold(0.0f32, |p, s| p.max(s.abs()));
    20.0 * f64::from(peak).log10()
}

/// Music, a UI sound, and a world sound in a cave, whose reverb rings on.
fn everything(rig: &mut Rig) {
    music_bed_and_world(rig);
    rig.audio.play(
        tone(500.0, 1.0),
        plays(VoiceClass::Event, Bus::Ui, Placement::Flat, true),
    );
    rig.audio.set_reverb(ReverbPreset::Cave, 1.0);
    for bus in Bus::ALL {
        rig.audio.set_bus_volume(bus, 0.3);
    }
}

// req: ENG-AUD-022
#[test]
fn muting_silences_every_bus_and_the_reverb_within_100_ms_and_unmuting_restores_it() {
    for layout in ChannelLayout::ALL {
        let mut rig = Rig::new(layout);
        everything(&mut rig);
        let out = rig.frames(1.0);
        let before = level_db(rig.tail(&out, 0.1), rig.channels);
        assert!(before > -20.0, "{layout:?}: {before} dB");

        rig.audio.set_mode(AudioMode {
            muted: true,
            ..AudioMode::default()
        });
        let out = rig.frames(0.5);
        let after_100_ms = &out[(0.1 * 48_000.0) as usize * rig.channels..];
        let peak = peak_dbfs(after_100_ms);
        assert!(peak < -90.0, "{layout:?}: {peak} dBFS once muted");

        rig.audio.set_mode(AudioMode::default());
        let out = rig.frames(0.5);
        let after = level_db(rig.tail(&out, 0.1), rig.channels);
        assert!(
            (after - before).abs() <= 0.5,
            "{layout:?}: {after} dB unmuted, {before} dB before"
        );
    }
}

// req: ENG-AUD-022
#[test]
fn a_mode_that_doesnt_mute_leaves_the_output_as_it_was() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    everything(&mut rig);
    let out = rig.frames(1.0);
    let before = level_db(rig.tail(&out, 0.1), 2);
    // Unfocused with the player's setting on: the facade's mode doesn't mute.
    rig.audio.set_mode(AudioMode::default());
    let out = rig.frames(1.0);
    for (i, w) in out.chunks_exact(10 * WINDOW * rig.channels).enumerate() {
        let level = level_db(w, 2);
        assert!(
            (level - before).abs() <= 0.5,
            "window {i}: {level} vs {before}"
        );
    }
}

/// A sound emitter's stand-in: a looping sound event on the ambience bus at a position.
fn emitter(rig: &mut Rig, sound: Sound) -> VoiceHandle {
    rig.audio
        .play(sound, plays(VoiceClass::Event, Bus::Ambience, near(), true))
}

// req: ENG-AUD-048
#[test]
fn edit_plays_beds_emitters_and_reverb_and_music_only_with_the_toggle_on() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    rig.audio.set_reverb(ReverbPreset::Cave, 1.0);
    rig.audio.play(
        tone(400.0, 1.0),
        plays(VoiceClass::Music, Bus::Music, Placement::Flat, true),
    );
    rig.audio.play(
        tone(300.0, 1.0),
        plays(VoiceClass::Bed, Bus::Ambience, Placement::Flat, true),
    );
    let source = emitter(&mut rig, tone(1_000.0, 1.0));
    let out = rig.frames(2.0);
    let last = rig.tail(&out, 0.01);
    let (music, bed, world) = (
        tone_db(last, 2, 400.0),
        tone_db(last, 2, 300.0),
        tone_db(last, 2, 1_000.0),
    );

    // Edit with the editor's music toggle off.
    let off = AudioMode {
        music: 0.0,
        ..AudioMode::default()
    };
    rig.audio.set_mode(off);
    let out = rig.frames(0.5);
    let last = rig.tail(&out, 0.01);
    let m = tone_db(last, 2, 400.0);
    assert!(m < -90.0, "music is silent: {m} dB");
    let (b, w) = (tone_db(last, 2, 300.0), tone_db(last, 2, 1_000.0));
    assert!((b - bed).abs() < 0.5, "the bed plays: {b} vs {bed}");
    assert!((w - world).abs() < 0.5, "the emitter plays: {w} vs {world}");

    rig.audio.set_mode(AudioMode::default());
    let out = rig.frames(0.5);
    let m = tone_db(rig.tail(&out, 0.01), 2, 400.0);
    assert!((m - music).abs() < 0.05, "the toggle on: {m} vs {music}");

    // The reverb rings on after the emitter stops.
    rig.audio.stop(source);
    let out = rig.frames(0.1);
    let tail = tone_db(rig.tail(&out, 0.01), 2, 1_000.0);
    assert!(tail > -60.0, "the cave's tail: {tail} dB");
}
