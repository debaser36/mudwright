//! Automatic exposure (ENG-REN, Exposure): the luminance histogram's average with the darkest
//! and brightest pixels ignored, and adaptation toward it within a clamped range. The
//! histogram's compute pass bins the frame's pixels the way [`LuminanceHistogram::add`] does;
//! render reads the bins back a frame or two later and adapts here.

pub(crate) mod pass;

/// Bins of the luminance histogram.
pub const HISTOGRAM_BINS: usize = 128;
/// The log2 luminance (cd/m²) at the histogram's lower edge; darker pixels count in bin 0.
pub const HISTOGRAM_LOG2_MIN: f32 = -8.0;
/// The log2 luminance at the histogram's upper edge; brighter pixels count in the last bin.
pub const HISTOGRAM_LOG2_MAX: f32 = 16.0;
/// The share of pixels ignored at each end of the histogram.
pub const HISTOGRAM_IGNORED: f32 = 0.05;

/// The lowest average log2 luminance adaptation aims for: about a single torch.
pub const ADAPTATION_LOG2_MIN: f32 = 1.0;
/// The highest average log2 luminance adaptation aims for: about noon; 10 stops above the
/// lowest.
pub const ADAPTATION_LOG2_MAX: f32 = 11.0;
/// Seconds to adapt across the whole range toward a brighter image.
pub const BRIGHTER_SECONDS: f32 = 1.0;
/// Seconds to adapt across the whole range toward a darker image.
pub const DARKER_SECONDS: f32 = 3.0;
/// The exposed luminance an adapted image's average lands on, before tone mapping.
pub const EXPOSURE_KEY: f32 = 0.18;

/// A histogram of pixel luminances over log2 bins.
#[derive(Clone, Debug, PartialEq)]
pub struct LuminanceHistogram {
    /// The pixel count of each bin.
    pub bins: [u32; HISTOGRAM_BINS],
}

impl Default for LuminanceHistogram {
    fn default() -> Self {
        Self {
            bins: [0; HISTOGRAM_BINS],
        }
    }
}

const BIN_STOPS: f32 = (HISTOGRAM_LOG2_MAX - HISTOGRAM_LOG2_MIN) / HISTOGRAM_BINS as f32;

impl LuminanceHistogram {
    /// The bin a pixel of this luminance in cd/m² counts in.
    pub fn bin(luminance: f32) -> usize {
        if luminance.is_nan() || luminance <= 0.0 {
            return 0;
        }
        let at = (luminance.log2() - HISTOGRAM_LOG2_MIN) / BIN_STOPS;
        // The cast saturates, so infinities land in the end bins.
        (at.max(0.0) as usize).min(HISTOGRAM_BINS - 1)
    }

    /// Counts one pixel.
    pub fn add(&mut self, luminance: f32) {
        let b = &mut self.bins[Self::bin(luminance)];
        *b = b.saturating_add(1);
    }

    /// The average log2 luminance of the pixels between the darkest and the brightest
    /// [`HISTOGRAM_IGNORED`] share, or `None` for an empty histogram.
    pub fn average_log2(&self) -> Option<f32> {
        let total: f64 = self.bins.iter().map(|&n| f64::from(n)).sum();
        if total == 0.0 {
            return None;
        }
        let ignored = total * f64::from(HISTOGRAM_IGNORED);
        let (lo, hi) = (ignored, total - ignored);
        let (mut below, mut sum, mut kept) = (0.0, 0.0, 0.0);
        for (i, &n) in self.bins.iter().enumerate() {
            let n = f64::from(n);
            let take = (below + n).min(hi) - below.max(lo);
            below += n;
            if take > 0.0 {
                let center =
                    f64::from(HISTOGRAM_LOG2_MIN) + (i as f64 + 0.5) * f64::from(BIN_STOPS);
                sum += center * take;
                kept += take;
            }
        }
        // Precision is a fraction of a bin, far finer than f32 needs.
        #[allow(clippy::cast_possible_truncation)]
        (kept > 0.0).then(|| (sum / kept) as f32)
    }
}

/// Adapted exposure: the log2 luminance the image's average is mapped to the key at, moving
/// toward the measured average at [`BRIGHTER_SECONDS`] and [`DARKER_SECONDS`] per range.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Exposure {
    adapted: Option<f32>,
}

impl Exposure {
    /// Adapts over `dt` seconds toward the measured average log2 luminance with the frame's
    /// exposure bias in stops. The first measurement is taken at once.
    pub fn update(&mut self, measured_log2: Option<f32>, bias: f32, dt: f32) {
        let Some(m) = measured_log2.filter(|m| m.is_finite()) else {
            return;
        };
        let target = m.clamp(ADAPTATION_LOG2_MIN, ADAPTATION_LOG2_MAX) - bias;
        let range = ADAPTATION_LOG2_MAX - ADAPTATION_LOG2_MIN;
        self.adapted = Some(match self.adapted {
            None => target,
            Some(a) if target > a => (a + range / BRIGHTER_SECONDS * dt).min(target),
            Some(a) => (a - range / DARKER_SECONDS * dt).max(target),
        });
    }

    /// The factor scene luminance is multiplied by before tone mapping.
    pub fn multiplier(&self) -> f32 {
        let a = self.adapted.unwrap_or(ADAPTATION_LOG2_MAX);
        EXPOSURE_KEY / a.exp2()
    }
}

#[cfg(test)]
mod tests;
