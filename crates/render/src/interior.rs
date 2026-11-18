//! What interior volumes make of the light at a point (ENG-REN, Lighting): which volumes
//! apply, how they fade over their margin, and how overlapping volumes nest. The opaque pass's
//! shading evaluates the same rules per surface point from the volumes in its cluster; this is
//! the CPU side, used for the exposure bias at the camera and as the reference the shader
//! follows.

use std::cmp::Ordering;

use mudwright_core::math::Vec3;

use crate::scene::{InteriorVolume, Scene, VolumeHandle};

/// The margin inside a volume's edge over which its values fade toward those outside it, in
/// meters.
pub const INTERIOR_MARGIN: f32 = 1.0;

/// The interior volumes' effect at one point. Indirect light there is the sky's ambient and
/// reflections times [`sky`](Self::sky), plus [`ambient`](Self::ambient), plus each probe's
/// reflections times its weight in [`probes`](Self::probes); `sky` and the probe weights sum
/// to 1.
#[derive(Clone, Debug, PartialEq)]
pub struct InteriorBlend {
    /// The weight of sky ambient and sky reflections, in `[0, 1]`.
    pub sky: f32,
    /// The volumes' ambient light: color times intensity, weighted.
    pub ambient: Vec3,
    /// The weight of each volume's reflection probe, in the order the volumes were applied.
    pub probes: Vec<(VolumeHandle, f32)>,
    /// The factor on the directional light, in `[0, 1]`: 0 deep inside a volume that switches
    /// it off.
    pub directional: f32,
    /// How dry surfaces stay, in `[0, 1]`: 1 inside a volume (ENG-REN, Sky and weather).
    pub dryness: f32,
    /// The volumes' exposure bias in stops; meaningful at the camera (ENG-REN, Exposure).
    pub exposure_bias: f32,
}

impl Default for InteriorBlend {
    /// The blend outside every volume: all sky.
    fn default() -> Self {
        Self {
            sky: 1.0,
            ambient: Vec3::ZERO,
            probes: Vec::new(),
            directional: 1.0,
            dryness: 0.0,
            exposure_bias: 0.0,
        }
    }
}

impl InteriorBlend {
    /// The wetness surfaces get at this point under the weather's wetness.
    pub fn wetness(&self, weather: f32) -> f32 {
        weather * (1.0 - self.dryness)
    }

    /// Fades the blend so far toward a volume's values by its weight `w`.
    fn apply(&mut self, h: VolumeHandle, v: &InteriorVolume, w: f32) {
        let keep = 1.0 - w;
        self.sky *= keep;
        for (_, p) in &mut self.probes {
            *p *= keep;
        }
        self.probes.push((h, w));
        self.ambient = self.ambient * keep + v.ambient_color * v.ambient_intensity * w;
        let directional = if v.directional_off { 0.0 } else { 1.0 };
        self.directional = self.directional * keep + directional * w;
        self.dryness = self.dryness * keep + w;
        self.exposure_bias = self.exposure_bias * keep + v.exposure_bias * w;
    }
}

/// A volume's weight at a point: 0 outside it, rising linearly over the margin inside its edge
/// to 1 from [`INTERIOR_MARGIN`] inward.
pub fn volume_weight(v: &InteriorVolume, point: Vec3) -> f32 {
    let local = v.rotation.inverse() * (point - v.position);
    let inside = (v.size * 0.5 - local.abs()).min_element();
    (inside / INTERIOR_MARGIN).clamp(0.0, 1.0)
}

/// Which of two volumes wins where they overlap: the smaller box, then the place entry ID
/// first by code point, then the one listed first. `Less` means `a` wins.
fn wins(a: &InteriorVolume, b: &InteriorVolume) -> Ordering {
    let size = |v: &InteriorVolume| v.size.x * v.size.y * v.size.z;
    size(a)
        .total_cmp(&size(b))
        .then_with(|| a.entry.cmp(&b.entry))
        .then(a.index.cmp(&b.index))
}

/// Each volume's place in the order volumes apply in, where they overlap: 0 for the one that
/// loses every overlap, rising to the one that wins. The opaque pass's shading applies the
/// volumes containing a point in this order, as [`blend_at`] does.
pub(crate) fn ranks(volumes: &[&InteriorVolume]) -> Vec<u32> {
    let mut order: Vec<usize> = (0..volumes.len()).collect();
    order.sort_by(|&a, &b| wins(volumes[b], volumes[a]));
    let mut ranks = vec![0; volumes.len()];
    for (rank, i) in order.into_iter().enumerate() {
        ranks[i] = u32::try_from(rank).unwrap_or(u32::MAX);
    }
    ranks
}

/// The blend at a point from these volumes. Volumes containing the point apply from the one
/// that loses every overlap to the one that wins, each fading what came before toward its own
/// values by its weight, so the winner fades toward the others' values at its margin rather
/// than the sky's.
pub fn blend_at<'a>(
    volumes: impl IntoIterator<Item = (VolumeHandle, &'a InteriorVolume)>,
    point: Vec3,
) -> InteriorBlend {
    let mut containing: Vec<_> = volumes
        .into_iter()
        .map(|(h, v)| (h, v, volume_weight(v, point)))
        .filter(|&(_, _, w)| w > 0.0)
        .collect();
    containing.sort_by(|a, b| wins(b.1, a.1));
    let mut blend = InteriorBlend::default();
    for (h, v, w) in containing {
        blend.apply(h, v, w);
    }
    blend
}

impl Scene {
    /// The interior volumes' blend at a point.
    pub fn interior_at(&self, point: Vec3) -> InteriorBlend {
        blend_at(self.volumes.iter(), point)
    }

    /// The exposure bias adaptation aims with this frame: the volumes' at the camera plus the
    /// game's (ENG-REN, Exposure).
    pub fn camera_exposure_bias(&self) -> f32 {
        self.interior_at(self.camera.position).exposure_bias + self.exposure_bias
    }
}

#[cfg(test)]
mod tests;
