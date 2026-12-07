use std::sync::{Arc, Weak};

use crate::testing::{CALLBACK, Rig, capture_warnings, take_warnings, tone};
use crate::{
    Bus, COMMAND_CAPACITY, ChannelLayout, EVENT_VOICES, Play, REAL_VOICES, SoundData, VoiceClass,
};

// req: ENG-AUD-046
#[test]
fn a_queue_three_quarters_full_drops_new_plays_but_keeps_stops() {
    capture_warnings();
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let t = tone(500.0, 1.0);
    let looping = Play {
        looping: true,
        ..Play::default()
    };
    let voices: Vec<_> = (0..50)
        .map(|_| rig.audio.play(Arc::clone(&t), looping))
        .collect();
    rig.run(0.01);
    assert_eq!(rig.mixer.playing(), 50);

    // The audio thread stalls (no mix calls) while volume changes fill three quarters of the
    // queue.
    for i in 0..COMMAND_CAPACITY * 3 / 4 {
        rig.audio.set_volume(voices[i % voices.len()], 0.5);
    }
    rig.audio.flush(0.0);
    assert!(take_warnings().is_empty());
    // 200 plays and 50 stops: the plays that would take one of the 56 real voices of sound events need the
    // queue and are dropped; the rest become virtual, which sends nothing.
    let plays: Vec<_> = (0..200)
        .map(|_| rig.audio.play(Arc::clone(&t), Play::default()))
        .collect();
    for &voice in &voices {
        rig.audio.stop(voice);
    }
    rig.audio.flush(0.0);
    let warnings = take_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains(&format!("{EVENT_VOICES} sound plays dropped")),
        "{}",
        warnings[0]
    );
    let (virt, dropped): (Vec<_>, Vec<_>) = plays.iter().partition(|&&v| rig.audio.is_live(v));
    assert_eq!(
        (dropped.len(), virt.len()),
        (EVENT_VOICES, 200 - EVENT_VOICES)
    );

    // A dropped play's handle does nothing, silently.
    rig.audio.stop(dropped[0]);
    rig.audio.set_volume(dropped[1], 0.1);
    rig.audio.set_paused(dropped[2], true);
    rig.audio.flush(0.0);
    assert!(take_warnings().is_empty());

    // The stall ends: every stop takes effect, and at the next flush, with the queue empty,
    // the virtual plays take the real voices.
    rig.run(0.01);
    assert!(voices.iter().all(|&v| !rig.audio.is_live(v)));
    assert_eq!(rig.mixer.playing(), 0);
    assert_eq!(rig.audio.live_voices(), 200 - EVENT_VOICES);
    rig.run(0.01);
    assert_eq!(rig.mixer.playing(), EVENT_VOICES);
    assert!(take_warnings().is_empty());
    for &voice in &virt {
        rig.audio.stop(voice);
    }
    rig.run(0.01);
    assert_eq!(rig.mixer.playing(), 0);
    assert_eq!(rig.audio.live_voices(), 0);
    assert_eq!(Arc::strong_count(&t), 1, "every buffer came back");
}

#[test]
fn music_beds_and_voice_over_are_sent_even_when_plays_are_dropped() {
    capture_warnings();
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let t = tone(500.0, 1.0);
    let filler = rig.audio.play(
        Arc::clone(&t),
        Play {
            looping: true,
            ..Play::default()
        },
    );
    rig.run(0.01);
    for _ in 0..COMMAND_CAPACITY * 3 / 4 {
        rig.audio.set_volume(filler, 0.5);
    }
    rig.audio.flush(0.0);
    let event = rig.audio.play(
        Arc::clone(&t),
        Play {
            priority: 255,
            ..Play::default()
        },
    );
    let reserved = [VoiceClass::Music, VoiceClass::Bed, VoiceClass::Bark].map(|class| {
        rig.audio.play(
            Arc::clone(&t),
            Play {
                class,
                priority: 0,
                ..Play::default()
            },
        )
    });
    rig.audio.flush(0.0);
    assert_eq!(take_warnings().len(), 1);
    assert!(!rig.audio.is_live(event));
    rig.run(0.01);
    assert!(reserved.iter().all(|&v| rig.audio.is_live(v)));
    assert_eq!(rig.mixer.playing(), 4);
}

#[test]
fn plays_beyond_the_room_are_ranked_by_priority() {
    capture_warnings();
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let t = tone(500.0, 1.0);
    let filler = rig.audio.play(
        Arc::clone(&t),
        Play {
            looping: true,
            ..Play::default()
        },
    );
    rig.run(0.01);
    for _ in 0..COMMAND_CAPACITY * 3 / 4 - 2 {
        rig.audio.set_volume(filler, 0.5);
    }
    rig.audio.flush(0.0);
    let plays: Vec<_> = [10, 200, 30, 250]
        .map(|priority| {
            rig.audio.play(
                Arc::clone(&t),
                Play {
                    priority,
                    ..Play::default()
                },
            )
        })
        .into();
    rig.audio.flush(0.0);
    let live: Vec<bool> = plays.iter().map(|&v| rig.audio.is_live(v)).collect();
    assert_eq!(
        live,
        [false, true, false, true],
        "the two highest priorities fit"
    );
    assert!(take_warnings()[0].starts_with("2 sound plays dropped"));
}

// req: ENG-AUD-046
#[test]
fn buffers_released_while_the_main_thread_stalls_are_freed_once_it_ends() {
    let mut rig = Rig::new(ChannelLayout::Stereo);
    let mut released: Vec<Weak<SoundData>> = Vec::new();
    let mut held = Vec::new();
    // 56 sound events that end between 0.6 s and 0.9 s, after positions have filled three
    // quarters of the status queue.
    for i in 0..56 {
        let sound = tone(500.0, 0.6 + f64::from(i) * 0.005);
        released.push(Arc::downgrade(&sound));
        rig.audio.play(sound, Play::default());
    }
    // Looping music, beds, and voice-over keep playing through the stall.
    for (class, bus) in [
        (VoiceClass::Music, Bus::Music),
        (VoiceClass::Music, Bus::Music),
        (VoiceClass::Bed, Bus::Ambience),
        (VoiceClass::Bed, Bus::Ambience),
        (VoiceClass::Bark, Bus::Voice),
        (VoiceClass::Bark, Bus::Voice),
        (VoiceClass::Bark, Bus::Voice),
        (VoiceClass::Bark, Bus::Voice),
    ] {
        let sound = tone(300.0, 2.0);
        held.push((
            Arc::downgrade(&sound),
            rig.audio.play(
                sound,
                Play {
                    class,
                    bus,
                    looping: true,
                    ..Play::default()
                },
            ),
        ));
    }
    // 300 one-shots find no free real voice and wait as virtual voices.
    for _ in 0..300 {
        let sound = tone(700.0, 0.1);
        released.push(Arc::downgrade(&sound));
        rig.audio.play(sound, Play::default());
    }
    rig.audio.flush(0.0);

    // The main thread stalls for 1 s: the audio thread mixes, nobody reads its reports.
    let mut out = vec![0.0; CALLBACK * 2];
    for _ in 0..100 {
        rig.mixer.mix(&mut out);
    }
    assert_eq!(rig.mixer.playing(), REAL_VOICES - 56);
    assert!(
        released.iter().all(|w| w.upgrade().is_some()),
        "the reports still hold them"
    );

    rig.audio.poll();
    assert!(
        released[..56].iter().all(|w| w.upgrade().is_none()),
        "every released buffer is freed"
    );
    // The virtual one-shots ended while virtual, 1 s later.
    rig.audio.flush(1.0);
    assert!(released.iter().all(|w| w.upgrade().is_none()));
    assert!(
        held.iter()
            .all(|(w, v)| w.upgrade().is_some() && rig.audio.is_live(*v))
    );
    // Positions stopped at three quarters of the queue, about 0.4 s in.
    let (_, music) = held[0];
    let stale = rig.audio.position(music).unwrap();
    assert!(stale < 0.9, "position reports were dropped: {stale}");
}
