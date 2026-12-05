//! The mixer on a thread of its own, under a counting allocator (ENG-AUD-003).

use std::sync::Arc;
use std::sync::mpsc::sync_channel;
use std::thread;

use mudwright_audio::{
    Audio, Bus, ChannelLayout, Distances, Listener, MixConfig, Placement, Play, Sound, SoundData,
    VoiceClass,
};
use mudwright_core::math::{Quat, vec3};
use mudwright_platform::{CountingAllocator, thread_calls};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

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

// req: ENG-AUD-003
#[test]
fn the_mixer_makes_no_allocator_call_on_the_audio_thread() {
    let config = MixConfig {
        layout: ChannelLayout::Surround71,
        ..MixConfig::default()
    };
    let (mut audio, mut mixer) = Audio::open(config);
    let (go, calls) = sync_channel::<usize>(0);
    let (done, report) = sync_channel::<(usize, usize)>(0);
    let audio_thread = thread::spawn(move || {
        let before = thread_calls();
        let mut out = vec![0.0; 2_048 * 8];
        assert_eq!(
            thread_calls(),
            before + 1,
            "the allocator counts this thread's calls"
        );
        let mut allocator_calls = 0;
        while let Ok(frames) = calls.recv() {
            let before = thread_calls();
            mixer.mix(&mut out[..frames * 8]);
            allocator_calls += thread_calls() - before;
            done.send((allocator_calls, mixer.playing())).unwrap();
        }
    });

    let mut rng = Lcg(7);
    let sounds = [
        noise(&mut rng, 48_000, 1, 0.05),
        noise(&mut rng, 44_100, 1, 0.3),
        noise(&mut rng, 22_050, 2, 0.2),
        noise(&mut rng, 48_000, 2, 1.0),
        Arc::new(SoundData::new(48_000, 1, Vec::new()).unwrap()),
    ];
    let range = Distances {
        min: 1.0,
        max: 30.0,
    };
    let mut voices = Vec::new();
    for (class, bus, n) in [
        (VoiceClass::Music, Bus::Music, 2),
        (VoiceClass::Bed, Bus::Ambience, 2),
        (VoiceClass::VoiceOver, Bus::Voice, 4),
    ] {
        for i in 0..n {
            let placement = if i == 0 {
                Placement::Flat
            } else {
                Placement::At(vec3(3.0, 0.0, -2.0), range)
            };
            let play = Play {
                class,
                bus,
                looping: true,
                placement,
                ..Play::default()
            };
            audio.play(Arc::clone(&sounds[3]), play);
        }
    }

    let mut most_playing = 0;
    let mut allocator_calls = 0;
    for frame in 0..400 {
        // Frames 200 to 259 stall the main thread: it sends nothing and reads no report, so
        // the status queue fills.
        if !(200..260).contains(&frame) {
            // Keep the 56 sound event voices busy, with one-shots that end, loops, and more
            // plays than real voices.
            while voices.len() < 100 {
                let sound = Arc::clone(&sounds[rng.next() as usize % sounds.len()]);
                let placement = match rng.next() % 3 {
                    0 => Placement::Flat,
                    _ => Placement::At(
                        vec3(rng.unit() * 40.0 - 20.0, 0.0, rng.unit() * 40.0 - 20.0),
                        range,
                    ),
                };
                let bus = [Bus::Effects, Bus::Ui, Bus::Ambience][rng.next() as usize % 3];
                let play = Play {
                    bus,
                    pitch: 0.5 + rng.unit() * 1.5,
                    looping: rng.next().is_multiple_of(2),
                    placement,
                    ..Play::default()
                };
                voices.push(audio.play(sound, play));
            }
            voices.retain(|&v| audio.is_live(v));
            for &v in &voices {
                match rng.next() % 32 {
                    0 => audio.stop(v),
                    1 => audio.set_paused(v, rng.next().is_multiple_of(2)),
                    2 => audio.set_volume(v, rng.unit()),
                    _ => audio.set_position(
                        v,
                        vec3(rng.unit() * 40.0 - 20.0, 1.0, rng.unit() * 40.0 - 20.0),
                    ),
                }
            }
            audio.set_listener(Listener {
                position: vec3(rng.unit(), 0.0, rng.unit()),
                rotation: Quat::from_rotation_y(rng.unit() * 6.0),
            });
            audio.set_bus_volume(Bus::ALL[frame % Bus::COUNT], rng.unit());
            audio.set_master_volume(0.5 + rng.unit() * 0.5);
            audio.flush(3_528.0 / 48_000.0);
        }
        for frames in [480, 2_048, 1_000] {
            go.send(frames).unwrap();
            let (calls, playing) = report.recv().unwrap();
            allocator_calls = calls;
            most_playing = most_playing.max(playing);
        }
    }
    drop(go);
    audio_thread.join().unwrap();
    assert_eq!(most_playing, 64, "every real voice was in use");
    assert_eq!(
        allocator_calls, 0,
        "the mixer called the allocator on the audio thread"
    );
}
