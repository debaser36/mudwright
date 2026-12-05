//! The one shared reverb that positional voices send to, and its built-in presets (ENG-AUD,
//! Reverb).
//!
//! It is a Schroeder reverb with Freeverb's delay lengths: eight feedback combs in parallel,
//! then four allpasses in series, per output side. Each comb's feedback is set from the
//! preset's decay time, so the tail falls by 60 dB in that time at every frequency, and its
//! input is scaled so the tail's energy doesn't depend on the decay: the wet level alone sets
//! how loud the reverb is. The combs don't damp their tails: a damped tail's broadband decay
//! comes out well short of the preset's. A preset change fades decay and wet level from the old preset's to the new
//! one's over [`FADE_SECONDS`]. Every delay line is made for the highest supported rate when
//! the reverb is made, so a rate change on the audio thread allocates nothing.

use std::f32::consts::FRAC_1_SQRT_2;

/// One of the engine's built-in reverb presets, chosen by name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ReverbPreset {
    /// No reverb.
    #[default]
    None,
    /// A small room: 0.4 s decay.
    SmallRoom,
    /// A hall: 1.8 s decay.
    Hall,
    /// A cave: 3.5 s decay.
    Cave,
}

impl ReverbPreset {
    /// Every preset.
    pub const ALL: [Self; 4] = [Self::None, Self::SmallRoom, Self::Hall, Self::Cave];

    /// The preset of a content name, such as `small_room`; `None` for an unknown name, which
    /// is invalid content.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == name)
    }

    /// The preset's content name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::SmallRoom => "small_room",
            Self::Hall => "hall",
            Self::Cave => "cave",
        }
    }

    /// Seconds the reverb takes to fall by 60 dB.
    pub const fn decay(self) -> f32 {
        match self {
            Self::None => 0.0,
            Self::SmallRoom => 0.4,
            Self::Hall => 1.8,
            Self::Cave => 3.5,
        }
    }

    /// The default wet level in dB: the reverb's energy relative to the direct sound's.
    /// `None` has none.
    pub const fn wet_db(self) -> Option<f32> {
        match self {
            Self::None => None,
            Self::SmallRoom => Some(-12.0),
            Self::Hall => Some(-8.0),
            Self::Cave => Some(-6.0),
        }
    }

    fn wet_gain(self) -> f32 {
        self.wet_db().map_or(0.0, |db| 10f32.powf(db / 20.0))
    }
}

/// Seconds a preset change takes to fade the old preset into the new one.
pub(crate) const FADE_SECONDS: f32 = 0.5;

/// Freeverb's comb lengths, in frames at [`TUNING_RATE`].
const COMBS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
/// Freeverb's allpass lengths, in frames at [`TUNING_RATE`].
const ALLPASSES: [usize; 4] = [556, 441, 341, 225];
/// How much longer the right side's delays are, so the sides are uncorrelated.
const SPREAD: usize = 23;
const TUNING_RATE: f64 = 44_100.0;
/// Delay lines are made long enough for this rate; above it they keep these lengths.
const MAX_RATE: f64 = 192_000.0;
const ALLPASS_FEEDBACK: f32 = 0.5;
/// Values below this are flushed to zero, so a fading tail never turns denormal.
const TINY: f32 = 1e-25;

#[derive(Debug)]
struct Delay {
    buf: Vec<f32>,
    len: usize,
    pos: usize,
}

impl Delay {
    fn new(tuned: usize) -> Self {
        let capacity = scaled(tuned, MAX_RATE);
        Self {
            buf: vec![0.0; capacity],
            len: capacity,
            pos: 0,
        }
    }

    fn resize(&mut self, tuned: usize, rate: f64) {
        self.len = scaled(tuned, rate).min(self.buf.len());
        self.pos = 0;
        self.buf.fill(0.0);
    }

    fn front(&self) -> f32 {
        self.buf[self.pos]
    }

    fn push(&mut self, value: f32) {
        self.buf[self.pos] = value;
        self.pos += 1;
        if self.pos == self.len {
            self.pos = 0;
        }
    }
}

fn scaled(tuned: usize, rate: f64) -> usize {
    ((tuned as f64 * rate.min(MAX_RATE) / TUNING_RATE).round() as usize).max(1)
}

#[derive(Debug)]
struct Comb {
    delay: Delay,
    feedback: f32,
    gain: f32,
}

impl Comb {
    fn process(&mut self, input: f32) -> f32 {
        let out = self.delay.front();
        let mut next = input * self.gain + out * self.feedback;
        if next.abs() < TINY {
            next = 0.0;
        }
        self.delay.push(next);
        out
    }

    /// Sets the feedback for a 60 dB fall in `decay` seconds, and the input gain that keeps
    /// the comb's share of the tail's energy at one eighth: a unit impulse into a comb of
    /// feedback g leaves an energy of 1 / (1 − g²).
    fn tune(&mut self, decay: f32, rate: f32) {
        self.feedback = if decay > 0.0 {
            10f32.powf(-3.0 * self.delay.len as f32 / (rate * decay))
        } else {
            0.0
        };
        let energy = 1.0 - self.feedback * self.feedback;
        self.gain = (energy / COMBS.len() as f32).sqrt();
    }
}

#[derive(Debug)]
struct Allpass {
    delay: Delay,
}

impl Allpass {
    fn process(&mut self, input: f32) -> f32 {
        let delayed = self.delay.front();
        let mut w = input + ALLPASS_FEEDBACK * delayed;
        if w.abs() < TINY {
            w = 0.0;
        }
        self.delay.push(w);
        delayed - ALLPASS_FEEDBACK * w
    }
}

/// The reverb the mixer runs on the audio thread.
#[derive(Debug)]
pub(crate) struct Reverb {
    combs: [[Comb; COMBS.len()]; 2],
    allpasses: [[Allpass; ALLPASSES.len()]; 2],
    rate: f32,
    fade_frames: u32,
    /// The preset and wet scale last asked for.
    target: (ReverbPreset, f32),
    decay_from: f32,
    decay_to: f32,
    wet_from: f32,
    wet_to: f32,
    fade_left: u32,
    decay: f32,
    wet: f32,
    wet_step: f32,
}

impl Reverb {
    pub(crate) fn new(rate: u32) -> Self {
        let side = |spread: usize| {
            (
                COMBS.map(|tuned| Comb {
                    delay: Delay::new(tuned + spread),
                    feedback: 0.0,
                    gain: 0.0,
                }),
                ALLPASSES.map(|tuned| Allpass {
                    delay: Delay::new(tuned + spread),
                }),
            )
        };
        let (left_combs, left_allpasses) = side(0);
        let (right_combs, right_allpasses) = side(SPREAD);
        let mut reverb = Self {
            combs: [left_combs, right_combs],
            allpasses: [left_allpasses, right_allpasses],
            rate: 1.0,
            fade_frames: 1,
            target: (ReverbPreset::None, 1.0),
            decay_from: 0.0,
            decay_to: 0.0,
            wet_from: 0.0,
            wet_to: 0.0,
            fade_left: 0,
            decay: 0.0,
            wet: 0.0,
            wet_step: 0.0,
        };
        reverb.reformat(rate);
        reverb
    }

    /// Takes a new sample rate: the delay lines keep their length in seconds, and the tail is
    /// cleared.
    pub(crate) fn reformat(&mut self, rate: u32) {
        let rate = f64::from(rate.max(1));
        for (side, spread) in [0, SPREAD].into_iter().enumerate() {
            for (comb, tuned) in self.combs[side].iter_mut().zip(COMBS) {
                comb.delay.resize(tuned + spread, rate);
            }
            for (allpass, tuned) in self.allpasses[side].iter_mut().zip(ALLPASSES) {
                allpass.delay.resize(tuned + spread, rate);
            }
        }
        self.rate = rate as f32;
        self.fade_frames = ((rate as f32 * FADE_SECONDS).round() as u32).max(1);
        self.fade_left = self.fade_left.min(self.fade_frames);
        self.tune(self.decay);
    }

    /// Fades to `preset`, its wet level scaled by `scale`.
    pub(crate) fn set(&mut self, preset: ReverbPreset, scale: f32) {
        if (preset, scale) == self.target {
            return;
        }
        self.target = (preset, scale);
        self.decay_from = self.decay;
        self.wet_from = self.wet;
        self.decay_to = preset.decay();
        self.wet_to = preset.wet_gain() * scale.max(0.0);
        self.fade_left = self.fade_frames;
    }

    /// Moves the fade on by a block of `frames`, before the block's frames are processed.
    pub(crate) fn prepare(&mut self, frames: usize) {
        let frames = frames.max(1) as u32;
        let wet_end = if self.fade_left > 0 {
            self.fade_left = self.fade_left.saturating_sub(frames);
            let t = 1.0 - self.fade_left as f32 / self.fade_frames as f32;
            self.tune(self.decay_from + (self.decay_to - self.decay_from) * t);
            self.wet_from + (self.wet_to - self.wet_from) * t
        } else {
            self.wet_to
        };
        self.wet_step = (wet_end - self.wet) / frames as f32;
    }

    fn tune(&mut self, decay: f32) {
        self.decay = decay;
        for comb in self.combs.iter_mut().flatten() {
            comb.tune(decay, self.rate);
        }
    }

    /// Takes one frame of the summed send and returns the reverb's left and right output.
    pub(crate) fn process(&mut self, input: f32) -> (f32, f32) {
        self.wet = (self.wet + self.wet_step).max(0.0);
        let mut out = [0.0; 2];
        for (side, o) in out.iter_mut().enumerate() {
            let mut acc = 0.0;
            for comb in &mut self.combs[side] {
                acc += comb.process(input);
            }
            for allpass in &mut self.allpasses[side] {
                acc = allpass.process(acc);
            }
            // Each side carries the full tail energy; the two together carry it once.
            *o = acc * self.wet * FRAC_1_SQRT_2;
        }
        (out[0], out[1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_round_trip_their_names_and_unknown_names_are_none() {
        for preset in ReverbPreset::ALL {
            assert_eq!(ReverbPreset::from_name(preset.name()), Some(preset));
        }
        assert_eq!(ReverbPreset::from_name("cathedral"), None);
        assert_eq!(ReverbPreset::default(), ReverbPreset::None);
    }

    #[test]
    fn the_tail_of_an_impulse_carries_the_wet_level_in_energy() {
        for preset in [
            ReverbPreset::SmallRoom,
            ReverbPreset::Hall,
            ReverbPreset::Cave,
        ] {
            let mut reverb = Reverb::new(48_000);
            reverb.set(preset, 1.0);
            // Let the fade finish.
            for _ in 0..100 {
                reverb.prepare(512);
                for _ in 0..512 {
                    reverb.process(0.0);
                }
            }
            reverb.prepare(512);
            let mut energy = 0.0f64;
            for i in 0..48_000 * 10 {
                let (l, r) = reverb.process(if i == 0 { 1.0 } else { 0.0 });
                energy += f64::from(l * l + r * r);
            }
            let db = 10.0 * energy.log10();
            let wet = f64::from(preset.wet_db().unwrap());
            assert!((db - wet).abs() < 1.0, "{preset:?}: {db} dB, wet {wet} dB");
        }
    }

    #[test]
    fn a_rate_change_keeps_every_delay_line_within_what_was_allocated() {
        let mut reverb = Reverb::new(48_000);
        for rate in [8_000, 44_100, 96_000, 192_000, 384_000] {
            reverb.reformat(rate);
            for comb in reverb.combs.iter().flatten() {
                assert!(comb.delay.len <= comb.delay.buf.len() && comb.delay.len > 0);
            }
        }
    }
}
