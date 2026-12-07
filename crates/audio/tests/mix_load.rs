//! The audio thread's load (ENG-AUD, Budget): 64 real voices mixed with their filters and the
//! reverb into 7.1, standing in for the benchmark scene's audio until that scene exists.

use std::sync::Arc;
use std::time::{Duration, Instant};

use mudwright_audio::{
    Audio, Bus, ChannelLayout, Distances, Listener, MixConfig, Placement, Play, REAL_VOICES,
    ReverbPreset, Sound, SoundData, VoiceClass, VoiceHandle,
};
use mudwright_core::math::{Quat, Vec3, vec3};

/// The output rate.
const RATE: u32 = 48_000;
/// Frames per mix call: 10 ms, as SDL's device thread asks for them.
const CALL: usize = 480;
/// The audio mixed while measuring.
const SECONDS: u32 = 10;
/// A frame of the main thread at 60 fps, in mix calls: the flush moves the scene this often.
const CALLS_PER_FLUSH: u32 = 2;

/// Deterministic pseudo-random numbers.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as u32
    }

    fn unit(&mut self) -> f32 {
        self.next() as f32 / (1u64 << 31) as f32
    }
}

fn noise(rng: &mut Lcg, rate: u32, channels: u16, seconds: f32) -> Sound {
    let n = (rate as f32 * seconds) as usize * usize::from(channels);
    let samples = (0..n).map(|_| (rng.next() >> 16) as i16).collect();
    Arc::new(SoundData::new(rate, channels, samples).unwrap())
}

/// A point on the ground within 20 m of the origin.
fn around(rng: &mut Lcg) -> Vec3 {
    vec3(rng.unit() * 40.0 - 20.0, 1.0, rng.unit() * 40.0 - 20.0)
}

/// Whether the tests run on a shared machine: a CI runner, or a slot of a parallel batch,
/// where other processes load the same cores and a measured time can triple.
fn shared_machine() -> bool {
    std::env::var_os("CI").is_some() || std::env::var_os("MUDWRIGHT_SLOT").is_some()
}

// req: ENG-AUD-040
#[test]
fn mixing_64_voices_with_filters_and_reverb_into_7_1_keeps_the_audio_thread_under_a_fifth_of_a_core()
 {
    let config = MixConfig {
        rate: RATE,
        layout: ChannelLayout::Surround71,
        ..MixConfig::default()
    };
    let (mut audio, mut mixer) = Audio::open(config);
    audio.set_reverb(ReverbPreset::Cave, 1.0);
    let mut rng = Lcg(40);
    // Long enough that the loops wrap during the run; other rates than the device's are
    // resampled, mono world sounds panned.
    let music = noise(&mut rng, 44_100, 2, 3.0);
    let bed = noise(&mut rng, 48_000, 2, 2.5);
    let line = noise(&mut rng, 22_050, 1, 2.0);
    let effects = [
        noise(&mut rng, 48_000, 1, 0.7),
        noise(&mut rng, 44_100, 1, 1.1),
        noise(&mut rng, 48_000, 2, 0.9),
    ];
    let range = Distances {
        min: 1.0,
        max: 30.0,
    };
    let looping = |class, bus, placement| Play {
        class,
        bus,
        looping: true,
        placement,
        ..Play::default()
    };
    // The 8 reserved voices: two music tracks crossfading, two beds, and four lines.
    for _ in 0..2 {
        let play = looping(VoiceClass::Music, Bus::Music, Placement::Flat);
        audio.play(Arc::clone(&music), play);
        let play = looping(VoiceClass::Bed, Bus::Ambience, Placement::Flat);
        audio.play(Arc::clone(&bed), play);
    }
    for _ in 0..4 {
        let at = Placement::At(around(&mut rng), range);
        audio.play(Arc::clone(&line), looping(VoiceClass::Line, Bus::Voice, at));
    }
    // The 56 sound event voices: world sounds around the listener, every other one occluded,
    // so its low-pass filter runs, and all sending to the reverb.
    let mut world: Vec<VoiceHandle> = Vec::new();
    for i in 0..56 {
        let mut play = looping(
            VoiceClass::Event,
            [Bus::Effects, Bus::Ambience][i % 2],
            Placement::At(around(&mut rng), range),
        );
        play.pitch = 0.8 + rng.unit() * 0.4;
        let voice = audio.play(Arc::clone(&effects[i % effects.len()]), play);
        audio.set_occluded(voice, i % 2 == 0);
        world.push(voice);
    }
    audio.flush(1.0 / 60.0);
    let mut out = vec![0.0; CALL * ChannelLayout::Surround71.channels()];
    mixer.mix(&mut out);
    assert_eq!(mixer.playing(), REAL_VOICES, "every real voice plays");
    for &voice in &world {
        assert!(audio.is_real(voice));
    }

    let _ = audio.take_mix_time();
    let calls = SECONDS * RATE / CALL as u32;
    let mut outside = Duration::ZERO;
    let mut loudest = 0.0f32;
    for call in 0..calls {
        if call % CALLS_PER_FLUSH == 0 {
            // The scene moves: the listener turns, and the world sounds move and change
            // occlusion now and then.
            audio.set_listener(Listener {
                position: vec3(rng.unit(), 0.0, rng.unit()),
                rotation: Quat::from_rotation_y(call as f32 * 0.01),
            });
            for &voice in &world {
                match rng.next() % 16 {
                    0 => audio.set_occluded(voice, rng.next().is_multiple_of(2)),
                    1 => audio.set_position(voice, around(&mut rng)),
                    _ => {}
                }
            }
            audio.flush(1.0 / 60.0);
            audio.poll();
        }
        let start = Instant::now();
        mixer.mix(&mut out);
        outside += start.elapsed();
        loudest = out.iter().fold(loudest, |m, s| m.max(s.abs()));
        assert_eq!(mixer.playing(), REAL_VOICES);
    }
    let busy = audio.take_mix_time();
    assert!(loudest > 0.01, "the mix is silent");
    // The mixer's own count is the time of its calls, which the test measures around them.
    assert!(
        busy <= outside && busy * 10 >= outside * 9,
        "the mixer counted {busy:?} of {outside:?}"
    );
    let load = busy.as_secs_f64() / f64::from(SECONDS);
    let bound = 0.20;
    let allowed = if shared_machine() { bound * 3.0 } else { bound };
    eprintln!("audio thread load: {load:.3} of a core (bound {bound})");
    assert!(
        load <= allowed,
        "mixing took {load:.3} of a core, over {allowed}"
    );
}
