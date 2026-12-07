//! Test tones, level measurements, and a rig that drives both halves on one thread.

use std::cell::RefCell;
use std::f64::consts::TAU;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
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

/// Interleaved 16-bit samples of a sine at `hz`, at half scale, `seconds` long, with the same
/// signal in every channel.
pub(crate) fn pcm(rate: u32, channels: u16, hz: f32, seconds: f32) -> Vec<i16> {
    let frames = (rate as f32 * seconds) as usize;
    (0..frames)
        .flat_map(|i| {
            let s = (i as f32 * hz * std::f32::consts::TAU / rate as f32).sin();
            std::iter::repeat_n((s * 16_384.0) as i16, usize::from(channels))
        })
        .collect()
}

/// A 16-bit PCM WAV file.
pub(crate) fn wav(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
    let data = u32::try_from(samples.len() * 2).unwrap();
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
    out.extend_from_slice(&(channels * 2).to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// A directory under the system's temporary one that removes itself.
pub(crate) struct Dir(pub(crate) PathBuf);

impl Dir {
    pub(crate) fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "mudwright-audio-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    /// Writes `bytes` to `file` under it.
    pub(crate) fn write(&self, file: &str, bytes: &[u8]) {
        let path = self.0.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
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
        Self::at_rate(layout, RATE)
    }

    /// A rig whose output runs at `rate`.
    pub(crate) fn at_rate(layout: ChannelLayout, rate: u32) -> Self {
        let (audio, mixer) = Audio::open(MixConfig {
            rate,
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
        let frames = (seconds * f64::from(self.mixer.config().rate)).round() as usize;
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
        let n = (seconds * f64::from(self.mixer.config().rate)).round() as usize * self.channels;
        &out[out.len() - n..]
    }
}

thread_local! {
    static WARNINGS: RefCell<Vec<(Level, String)>> = const { RefCell::new(Vec::new()) };
}

struct Capture;

impl Log for Capture {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &Record<'_>) {
        if record.level() <= Level::Warn {
            WARNINGS.with(|w| {
                w.borrow_mut()
                    .push((record.level(), record.args().to_string()));
            });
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
    take_logged().into_iter().map(|(_, text)| text).collect()
}

/// [`take_warnings`], with the level of each.
pub(crate) fn take_logged() -> Vec<(Level, String)> {
    WARNINGS.with(|w| std::mem::take(&mut *w.borrow_mut()))
}
