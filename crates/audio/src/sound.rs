//! Decoded sound data a voice plays, and what a voice plays: resident PCM or a streamed sound
//! asset (ENG-AUD, Sound asset kind).

use std::sync::Arc;

use mudwright_assets::{AssetId, AssetState, Assets};

use crate::asset::SoundAsset;

/// Interleaved 16-bit PCM, mono or stereo: the resident form of a sound.
///
/// Voices share it through an [`Arc`]. The audio thread never drops one: it hands every
/// buffer it took back through the status queue, so the last reference always goes on the
/// main thread (ENG-AUD, Output and mixer).
#[derive(Debug)]
pub struct SoundData {
    rate: u32,
    channels: u16,
    samples: Box<[i16]>,
}

/// A shared sound buffer.
pub type Sound = Arc<SoundData>;

impl SoundData {
    /// Wraps interleaved samples. `None` unless there are 1 or 2 channels, the rate isn't 0,
    /// and the samples fill whole frames.
    pub fn new(rate: u32, channels: u16, samples: Vec<i16>) -> Option<Self> {
        let whole = samples.len().is_multiple_of(usize::from(channels.max(1)));
        ((1..=2).contains(&channels) && rate > 0 && whole).then(|| Self {
            rate,
            channels,
            samples: samples.into_boxed_slice(),
        })
    }

    /// The rate of [`Self::empty`].
    pub(crate) const EMPTY_RATE: u32 = 48_000;

    /// Mono silence of zero length.
    pub(crate) fn empty() -> Self {
        Self {
            rate: Self::EMPTY_RATE,
            channels: 1,
            samples: Box::new([]),
        }
    }

    /// Sample rate in Hz.
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// 1 for mono, 2 for stereo.
    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// Length in frames.
    pub fn frames(&self) -> usize {
        self.samples.len() / usize::from(self.channels)
    }

    /// Length in seconds.
    pub fn seconds(&self) -> f64 {
        self.frames() as f64 / f64::from(self.rate)
    }

    /// The interleaved sample at `index`; silence past the end.
    #[cfg(test)]
    pub(crate) fn sample(&self, index: usize) -> i16 {
        self.samples.get(index).copied().unwrap_or(0)
    }

    /// The memory its samples hold, in bytes.
    pub(crate) fn bytes(&self) -> usize {
        std::mem::size_of_val(&*self.samples)
    }

    /// The frame at `index` as left and right, or the mono sample twice; silence past the end.
    pub(crate) fn frame(&self, index: usize) -> (f32, f32) {
        const SCALE: f32 = 1.0 / 32_768.0;
        if self.channels == 1 {
            let s = self
                .samples
                .get(index)
                .map_or(0.0, |&s| f32::from(s) * SCALE);
            (s, s)
        } else {
            let at = index * 2;
            match self.samples.get(at..at + 2) {
                Some(&[l, r]) => (f32::from(l) * SCALE, f32::from(r) * SCALE),
                _ => (0.0, 0.0),
            }
        }
    }
}

/// What a voice plays: resident PCM, or a streamed sound asset, whose detail parts
/// [`crate::Audio::stream`] loads while it plays (ENG-AUD, Sound asset kind).
#[derive(Clone, Debug)]
pub enum SoundSource {
    /// Resident PCM, and the sound asset it was loaded from, if any.
    Resident(Sound, Option<AssetId>),
    /// A streamed sound asset, by ID, with its base part.
    Streamed(AssetId, Arc<SoundAsset>),
}

impl From<Sound> for SoundSource {
    fn from(sound: Sound) -> Self {
        Self::Resident(sound, None)
    }
}

impl SoundSource {
    /// The placeholder of a sound that failed: silence of zero length (ENG-ASSET, Failure
    /// handling).
    pub fn silence() -> Self {
        Self::Resident(Arc::new(SoundData::empty()), None)
    }

    /// A loaded sound asset: its PCM if it is resident, else the asset to stream.
    pub fn from_asset(id: AssetId, asset: Arc<SoundAsset>) -> Self {
        match asset.resident() {
            Some(sound) => Self::Resident(Arc::clone(sound), Some(id)),
            None => Self::Streamed(id, asset),
        }
    }

    /// A sound asset as the assets crate holds it: `None` while it loads, and the
    /// placeholder, silence of zero length, once it failed (ENG-ASSET, Failure handling).
    pub fn of_asset(assets: &Assets, id: AssetId) -> Option<Self> {
        if assets.state(id) == AssetState::Loading {
            return None;
        }
        let asset = assets
            .value(id)
            .and_then(|v| v.downcast::<SoundAsset>().ok())
            .unwrap_or_else(|| Arc::new(SoundAsset::silence()));
        Some(Self::from_asset(id, asset))
    }

    /// The sound asset it was loaded from, if any.
    pub fn asset(&self) -> Option<AssetId> {
        match self {
            Self::Resident(_, id) => *id,
            Self::Streamed(id, _) => Some(*id),
        }
    }

    /// Sample rate in Hz.
    pub fn rate(&self) -> u32 {
        match self {
            Self::Resident(sound, _) => sound.rate(),
            Self::Streamed(_, asset) => asset.rate(),
        }
    }

    /// 1 for mono, 2 for stereo.
    pub fn channels(&self) -> u16 {
        match self {
            Self::Resident(sound, _) => sound.channels(),
            Self::Streamed(_, asset) => asset.channels(),
        }
    }

    /// Length in frames.
    pub fn frames(&self) -> u64 {
        match self {
            Self::Resident(sound, _) => sound.frames() as u64,
            Self::Streamed(_, asset) => asset.frames(),
        }
    }

    /// Length in seconds.
    pub fn seconds(&self) -> f64 {
        self.frames() as f64 / f64::from(self.rate())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_layouts() {
        assert!(SoundData::new(48_000, 0, vec![]).is_none());
        assert!(SoundData::new(48_000, 3, vec![0; 6]).is_none());
        assert!(SoundData::new(48_000, 2, vec![0; 3]).is_none());
        assert!(SoundData::new(0, 1, vec![0; 3]).is_none());
        let s = SoundData::new(48_000, 2, vec![16_384, -16_384, 0, 0]).unwrap();
        assert_eq!(s.frames(), 2);
        assert_eq!(s.frame(0), (0.5, -0.5));
        assert_eq!(s.frame(5), (0.0, 0.0));
    }
}
