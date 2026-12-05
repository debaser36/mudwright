//! Test tones, level measurements, and a rig that drives both halves on one thread.

use std::cell::RefCell;
use std::f64::consts::TAU;
use std::sync::{Arc, Once};

use log::{Level, Log, Metadata, Record};

use crate::{Audio, ChannelLayout, MixConfig, Mixer, Sound, SoundData};

/// Output sample rate of the rig.
pub(crate) const RATE: u32 = 48_000;

/// Frames per mix call: 10 ms.
pub(crate) const CALLBACK: usize = 480;

/// A mono sine at `freq` Hz, full scale, `seconds` long, at the rig's rate.
pub(crate) fn tone(freq: f64, seconds: f64) -> Sound {
    let frames = (seconds * f64::from(RATE)).round() as usize;
    let samples = (0..frames)
        .map(|i| ((TAU * freq * i as f64 / f64::from(RATE)).sin() * 32_767.0).round() as i16)
        .collect();
    Arc::new(SoundData::new(RATE, 1, samples).unwrap())
}

/// Level in dB, where a full-scale sine is 0 dB: twice the mean square summed over channels.
pub(crate) fn level_db(samples: &[f32], channels: usize) -> f64 {
    let frames = (samples.len() / channels) as f64;
    let sum: f64 = samples.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    10.0 * (2.0 * sum / frames).log10()
}

/// Energy per channel.
pub(crate) fn channel_energy(samples: &[f32], channels: usize) -> Vec<f64> {
    let mut energy = vec![0.0; channels];
    for frame in samples.chunks_exact(channels) {
        for (e, &s) in energy.iter_mut().zip(frame) {
            *e += f64::from(s) * f64::from(s);
        }
    }
    energy
}

/// The level of the `freq` Hz component in dB, a full-scale sine being 0 dB, summed over
/// channels. The window must hold whole cycles of every tone in it.
pub(crate) fn tone_db(samples: &[f32], channels: usize, freq: f64) -> f64 {
    let frames = samples.len() / channels;
    let mut power = 0.0;
    for c in 0..channels {
        let (mut re, mut im) = (0.0, 0.0);
        for f in 0..frames {
            let phase = TAU * freq * f as f64 / f64::from(RATE);
            let s = f64::from(samples[f * channels + c]);
            re += s * phase.cos();
            im += s * phase.sin();
        }
        let amplitude = 2.0 * re.hypot(im) / frames as f64;
        power += amplitude * amplitude;
    }
    10.0 * power.log10()
}

/// Both halves, driven from the test thread in 10 ms calls.
pub(crate) struct Rig {
    pub(crate) audio: Audio,
    pub(crate) mixer: Mixer,
    pub(crate) channels: usize,
    /// Seconds mixed since the last flush.
    since_flush: f64,
}

impl Rig {
    pub(crate) fn new(layout: ChannelLayout) -> Self {
        let (audio, mixer) = Audio::open(MixConfig {
            rate: RATE,
            layout,
            ..MixConfig::default()
        });
        Self {
            audio,
            mixer,
            channels: layout.channels(),
            since_flush: 0.0,
        }
    }

    /// Flushes, then mixes `seconds` of output and returns it.
    pub(crate) fn run(&mut self, seconds: f64) -> Vec<f32> {
        self.audio.flush(self.since_flush);
        self.since_flush = seconds;
        let frames = (seconds * f64::from(RATE)).round() as usize;
        let mut out = vec![0.0; frames * self.channels];
        for chunk in out.chunks_mut(CALLBACK * self.channels) {
            self.mixer.mix(chunk);
            self.audio.poll();
        }
        out
    }

    /// Runs `seconds` in frames of 1/60 s, flushing before each, and returns the output.
    pub(crate) fn frames(&mut self, seconds: f64) -> Vec<f32> {
        let frames = (seconds * 60.0).round() as usize;
        let mut out = Vec::with_capacity(frames * 800 * self.channels);
        for _ in 0..frames {
            out.extend(self.run(1.0 / 60.0));
        }
        out
    }

    /// The last `seconds` of `out`.
    pub(crate) fn tail<'a>(&self, out: &'a [f32], seconds: f64) -> &'a [f32] {
        let n = (seconds * f64::from(RATE)).round() as usize * self.channels;
        &out[out.len() - n..]
    }
}

thread_local! {
    static WARNINGS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

struct Capture;

impl Log for Capture {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &Record<'_>) {
        if record.level() <= Level::Warn {
            WARNINGS.with(|w| w.borrow_mut().push(record.args().to_string()));
        }
    }

    fn flush(&self) {}
}

/// Captures warnings and errors logged on the calling thread from now on.
pub(crate) fn capture_warnings() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        log::set_logger(&Capture).unwrap();
        log::set_max_level(log::LevelFilter::Warn);
    });
    WARNINGS.with(|w| w.borrow_mut().clear());
}

/// Warnings and errors logged on this thread since the last call.
pub(crate) fn take_warnings() -> Vec<String> {
    WARNINGS.with(|w| std::mem::take(&mut *w.borrow_mut()))
}
