//! The engine's fixed buses and ducking (ENG-AUD, Mixer and buses).

/// One of the fixed buses, all under the master bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Bus {
    /// Music tracks.
    Music,
    /// Ambience beds and sound emitters.
    Ambience,
    /// Sound events from gameplay, animation, and the world.
    Effects,
    /// Voice-over from conversations and barks.
    Voice,
    /// Screen sounds.
    Ui,
}

impl Bus {
    /// Every bus, in index order.
    pub const ALL: [Self; 5] = [
        Self::Music,
        Self::Ambience,
        Self::Effects,
        Self::Voice,
        Self::Ui,
    ];

    /// The number of buses, the master bus not counted.
    pub const COUNT: usize = Self::ALL.len();

    pub(crate) const fn index(self) -> usize {
        self as usize
    }

    /// Whether voice-over ducks this bus.
    pub(crate) const fn ducked(self) -> bool {
        matches!(self, Self::Music | Self::Ambience)
    }
}

/// How voice-over lowers the music and ambience buses; game settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ducking {
    /// How far the buses are lowered, in dB.
    pub depth_db: f32,
    /// Seconds to reach the full depth, as a linear ramp in dB.
    pub attack: f32,
    /// Seconds to return from the full depth, as a linear ramp in dB.
    pub release: f32,
}

impl Default for Ducking {
    fn default() -> Self {
        Self {
            depth_db: 6.0,
            attack: 0.3,
            release: 1.0,
        }
    }
}

/// The ducking level the mixer moves each frame, in dB below the bus level.
#[derive(Debug, Default)]
pub(crate) struct Duck {
    db: f32,
    gain: f32,
}

impl Duck {
    pub(crate) fn new() -> Self {
        Self { db: 0.0, gain: 1.0 }
    }

    /// Moves one frame toward the full depth while `active`, else toward none, and returns the
    /// gain for the ducked buses.
    pub(crate) fn step(&mut self, settings: &Ducking, active: bool, rate: f32) -> f32 {
        let depth = settings.depth_db.max(0.0);
        let before = self.db;
        if active {
            let speed = depth / (settings.attack.max(0.0) * rate);
            self.db = if speed.is_finite() {
                (self.db + speed).min(depth)
            } else {
                depth
            };
        } else {
            let speed = depth / (settings.release.max(0.0) * rate);
            self.db = if speed.is_finite() {
                (self.db - speed).max(0.0)
            } else {
                0.0
            };
        }
        if self.db != before {
            self.gain = 10f32.powf(-self.db / 20.0);
        }
        self.gain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duck_ramps_linearly_in_db_and_completes_after_its_time() {
        let settings = Ducking::default();
        let mut duck = Duck::new();
        let rate = 1_000.0;
        for _ in 0..150 {
            duck.step(&settings, true, rate);
        }
        assert!(
            (duck.db - 3.0).abs() < 1e-3,
            "half the attack is half the depth: {}",
            duck.db
        );
        for _ in 0..150 {
            duck.step(&settings, true, rate);
        }
        assert!((duck.db - 6.0).abs() < 1e-4);
        let gain = duck.step(&settings, true, rate);
        assert!((20.0 * gain.log10() + 6.0).abs() < 1e-4);
        for _ in 0..1_000 {
            duck.step(&settings, false, rate);
        }
        assert!(duck.db.abs() < 1e-6);
        assert_eq!(duck.step(&settings, false, rate), 1.0);
    }
}
