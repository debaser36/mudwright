//! Output channel layouts and panning (ENG-AUD, Output and mixer; Spatial sound).
//!
//! Channels are in SDL3's order: stereo is FL FR; 5.1 is FL FR FC LFE BL BR, its last two
//! being the ITU surrounds at ±110°; 7.1 is FL FR FC LFE BL BR SL SR.

use std::f32::consts::{FRAC_1_SQRT_2, FRAC_PI_2};

/// The most output channels a layout has.
pub const MAX_CHANNELS: usize = 8;

/// Front left channel.
pub const FRONT_LEFT: usize = 0;
/// Front right channel.
pub const FRONT_RIGHT: usize = 1;
/// Front center channel, in 5.1 and 7.1; it gets no positional sound.
pub const CENTER: usize = 2;
/// Low-frequency channel, in 5.1 and 7.1; it gets no positional sound.
pub const LFE: usize = 3;

/// Per-channel gains of one source channel.
pub(crate) type Gains = [f32; MAX_CHANNELS];

/// The channel layout the mixer pans into.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChannelLayout {
    /// Two channels, also used for headphones and for layouts the mixer doesn't pan to.
    Stereo,
    /// Six channels.
    Surround51,
    /// Eight channels.
    Surround71,
}

impl ChannelLayout {
    /// Every layout.
    pub const ALL: [Self; 3] = [Self::Stereo, Self::Surround51, Self::Surround71];

    /// The layout the mixer uses for a device with `channels` channels: other layouts, such as
    /// mono or quad, get the stereo mix, which SDL converts.
    pub fn for_device(channels: usize) -> Self {
        match channels {
            6 => Self::Surround51,
            8 => Self::Surround71,
            _ => Self::Stereo,
        }
    }

    /// The number of channels.
    pub const fn channels(self) -> usize {
        match self {
            Self::Stereo => 2,
            Self::Surround51 => 6,
            Self::Surround71 => 8,
        }
    }

    /// The channels on the listener's left: front left, and side and rear left as the layout
    /// has them.
    pub const fn left_channels(self) -> &'static [usize] {
        match self {
            Self::Stereo => &[0],
            Self::Surround51 => &[0, 4],
            Self::Surround71 => &[0, 4, 6],
        }
    }

    /// The channels on the listener's right, each matching the left channel at its index in
    /// [`Self::left_channels`].
    pub const fn right_channels(self) -> &'static [usize] {
        match self {
            Self::Stereo => &[1],
            Self::Surround51 => &[1, 5],
            Self::Surround71 => &[1, 5, 7],
        }
    }

    /// Speakers as (angle in degrees from the front, left positive, in 0..360; channel),
    /// sorted by angle.
    fn speakers(self) -> &'static [(f32, usize)] {
        match self {
            Self::Stereo => &[(30.0, 0), (330.0, 1)],
            Self::Surround51 => &[(30.0, 0), (110.0, 4), (250.0, 5), (330.0, 1)],
            Self::Surround71 => &[
                (30.0, 0),
                (90.0, 6),
                (150.0, 4),
                (210.0, 5),
                (270.0, 7),
                (330.0, 1),
            ],
        }
    }

    /// Constant-power gains that place a mono source at `azimuth` degrees (0 ahead, 90 to the
    /// left), between the two speakers adjacent to it. Stereo folds a direction behind the
    /// listener onto the front arc and keeps one beyond a speaker in that speaker.
    pub(crate) fn pan(self, azimuth: f32) -> Gains {
        let mut angle = wrap_degrees(azimuth);
        if self == Self::Stereo {
            if angle > 90.0 {
                angle = 180.0 - angle;
            } else if angle < -90.0 {
                angle = -180.0 - angle;
            }
            angle = angle.clamp(-30.0, 30.0);
        }
        let angle = angle.rem_euclid(360.0);
        let speakers = self.speakers();
        let mut gains = [0.0; MAX_CHANNELS];
        let n = speakers.len();
        for i in 0..n {
            let (from, a) = speakers[i];
            let (to, b) = speakers[(i + 1) % n];
            let span = (to - from).rem_euclid(360.0);
            let offset = (angle - from).rem_euclid(360.0);
            if offset <= span {
                let t = offset / span * FRAC_PI_2;
                gains[a] = t.cos();
                gains[b] = t.sin();
                break;
            }
        }
        gains
    }

    /// Gains of a non-positional mono source: equal power to front left and right.
    pub(crate) fn flat(self) -> Gains {
        let mut gains = [0.0; MAX_CHANNELS];
        gains[FRONT_LEFT] = FRAC_1_SQRT_2;
        gains[FRONT_RIGHT] = FRAC_1_SQRT_2;
        gains
    }
}

/// `degrees` in -180..=180.
fn wrap_degrees(degrees: f32) -> f32 {
    let d = (degrees + 180.0).rem_euclid(360.0) - 180.0;
    if d == -180.0 { 180.0 } else { d }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn power(g: &Gains) -> f32 {
        g.iter().map(|g| g * g).sum()
    }

    #[test]
    fn panning_keeps_power_and_skips_center_and_lfe() {
        for layout in ChannelLayout::ALL {
            for step in -360..=360 {
                let g = layout.pan(step as f32);
                assert!(
                    (power(&g) - 1.0).abs() < 1e-5,
                    "{layout:?} at {step}: {g:?}"
                );
                assert!(g[layout.channels()..].iter().all(|&g| g == 0.0));
                if layout != ChannelLayout::Stereo {
                    assert_eq!((g[CENTER], g[LFE]), (0.0, 0.0), "{layout:?} at {step}");
                }
            }
            let ahead = layout.pan(0.0);
            assert!(
                (ahead[0] - FRAC_1_SQRT_2).abs() < 1e-6 && (ahead[1] - FRAC_1_SQRT_2).abs() < 1e-6
            );
        }
    }

    #[test]
    fn speakers_get_their_own_direction() {
        assert_eq!(ChannelLayout::Surround71.pan(90.0)[6], 1.0);
        assert_eq!(ChannelLayout::Surround71.pan(-150.0)[5], 1.0);
        assert!((ChannelLayout::Surround51.pan(-110.0)[5] - 1.0).abs() < 1e-6);
        // Stereo folds the back onto the front: 150° left sounds like 30° left.
        assert_eq!(
            ChannelLayout::Stereo.pan(150.0),
            ChannelLayout::Stereo.pan(30.0)
        );
        assert!((ChannelLayout::Stereo.pan(-60.0)[1] - 1.0).abs() < 1e-6);
    }
}
