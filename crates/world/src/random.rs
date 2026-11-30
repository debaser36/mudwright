//! The simulation's random generator (ENG-ARCH, Reproducibility): a world resource whose
//! state is world state, so a save holds it and a run from the same state and seed draws the
//! same numbers. Systems draw from it in a fixed order, so the simulation stays reproducible.

use mudwright_core::serial_struct;

/// The seed of a world that sets none.
pub const DEFAULT_SEED: u64 = 0x6d75_6477_7269_6768;

serial_struct! {
    /// The simulation's random generator, SplitMix64, saved under the name `random`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct SimRandom {
        /// The generator's state.
        pub state: u64,
    }
}

impl Default for SimRandom {
    fn default() -> Self {
        Self::seeded(DEFAULT_SEED)
    }
}

impl SimRandom {
    /// A generator started from `seed`.
    pub fn seeded(seed: u64) -> Self {
        Self { state: seed }
    }

    /// The next 64 random bits.
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number in `[0, 1)`.
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// A number from `lo` to `hi`.
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        let u = self.unit() as f32;
        (lo + (hi - lo) * u).clamp(lo.min(hi), lo.max(hi))
    }

    /// An index into `weights`, each chosen with a chance in proportion to its weight; `None`
    /// if no weight is above zero.
    pub fn pick(&mut self, weights: &[f32]) -> Option<usize> {
        let total: f64 = weights.iter().map(|w| f64::from(w.max(0.0))).sum();
        if total <= 0.0 {
            return None;
        }
        let mut at = self.unit() * total;
        let last = weights.iter().rposition(|w| *w > 0.0)?;
        for (i, w) in weights.iter().enumerate() {
            let w = f64::from(w.max(0.0));
            if at < w {
                return Some(i);
            }
            at -= w;
        }
        Some(last)
    }
}

#[cfg(test)]
mod tests {
    use mudwright_core::serial::Serial;

    use super::*;

    #[test]
    fn a_seed_gives_its_sequence_and_picks_follow_the_weights() {
        let mut a = SimRandom::seeded(7);
        let mut b = SimRandom::seeded(7);
        let first: Vec<u64> = (0..16).map(|_| a.next_u64()).collect();
        let again: Vec<u64> = (0..16).map(|_| b.next_u64()).collect();
        assert_eq!(first, again);
        assert_ne!(SimRandom::seeded(8).next_u64(), first[0]);
        // The state survives a save.
        let saved = SimRandom::from_value(&a.to_value()).unwrap();
        assert_eq!(saved, a);
        let mut r = SimRandom::default();
        let mut counts = [0u32; 3];
        for _ in 0..30_000 {
            counts[r.pick(&[1.0, 0.0, 3.0]).unwrap()] += 1;
        }
        assert_eq!(counts[1], 0);
        let share = f64::from(counts[2]) / 30_000.0;
        assert!((share - 0.75).abs() < 0.02, "{counts:?}");
        assert_eq!(r.pick(&[0.0, 0.0]), None);
        for _ in 0..1000 {
            let x = r.range(8.0, 20.0);
            assert!((8.0..=20.0).contains(&x), "{x}");
        }
    }
}
