//! Shadow views on the CPU (ENG-REN, Shadows): the directional light's cascades and the
//! shadowed local lights, each with the volume its shadow map culls against.

use mudwright_core::math::Vec3;

use crate::prepare::Draw;
use crate::scene::LightHandle;
use crate::view::{Camera, Sphere};

/// How far from the camera the cascades reach, in meters.
pub const SHADOW_DISTANCE: f32 = 150.0;
/// A shadowed local light keeps its shadow until another marked light is nearer to the camera
/// than this fraction of its distance.
pub const SHADOW_SWAP: f32 = 0.9;
/// The most shadowed local lights a frame draws maps for, whatever the setting.
pub const MAX_SHADOWED_LIGHTS: u8 = 4;

#[cfg(test)]
mod gpu_tests;
pub(crate) mod pass;

/// The view-depth slices of `n` cascades, near to far. The first starts at the camera's near
/// plane; the i-th of n ends at `SHADOW_DISTANCE^(i/n)` meters, so the splits grow
/// logarithmically from 1 m: 3.5, 12.2, 42.9, and 150 m for 4 cascades.
pub fn cascade_slices(n: u8, near: f32, far: f32) -> Vec<(f32, f32)> {
    let end = SHADOW_DISTANCE.min(far);
    let mut start = near;
    let mut out = Vec::with_capacity(usize::from(n));
    for i in 1..=n {
        let split = SHADOW_DISTANCE
            .powf(f32::from(i) / f32::from(n))
            .clamp(start, end);
        if split > start {
            out.push((start, split));
            start = split;
        }
    }
    out
}

/// One cascade of the directional light's shadow: a slice of the main view and the
/// orthographic volume its shadow map covers.
#[derive(Clone, Debug, PartialEq)]
pub struct Cascade {
    /// The slice's view depth where it starts, in meters.
    pub near: f32,
    /// The slice's view depth where it ends, in meters.
    pub far: f32,
    /// The center of the sphere around the slice.
    pub center: Vec3,
    /// The radius of the sphere around the slice: the half-width of the shadow map.
    pub radius: f32,
    /// The unit vector toward the light.
    pub toward: Vec3,
    /// How far toward the light, from the center, its casters reach: at least the radius.
    pub reach: f32,
    /// What the cascade's shadow map draws.
    pub draws: Vec<Draw>,
}

impl Cascade {
    /// The cascade of the main view's depth slice `[near, far]` for a light shining from
    /// `toward`.
    pub fn new(camera: &Camera, aspect: f32, (near, far): (f32, f32), toward: Vec3) -> Self {
        let forward = camera.rotation * Vec3::NEG_Z;
        let right = camera.rotation * Vec3::X;
        let up = camera.rotation * Vec3::Y;
        let ty = (camera.fov_y * 0.5).tan();
        let tx = ty * aspect;
        let center = camera.position + forward * ((near + far) * 0.5);
        let mut radius = 0.0f32;
        for z in [near, far] {
            for (sx, sy) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
                let corner =
                    camera.position + forward * z + right * (sx * tx * z) + up * (sy * ty * z);
                radius = radius.max(corner.distance(center));
            }
        }
        Self {
            near,
            far,
            center,
            radius,
            toward,
            reach: radius,
            draws: Vec::new(),
        }
    }

    /// Whether a caster's sphere can throw shadow into the slice: it overlaps the column
    /// around the slice's sphere that runs toward the light, however far.
    pub fn reaches(&self, caster: Sphere) -> bool {
        let v = caster.center - self.center;
        let along = v.dot(self.toward);
        let across = (v - self.toward * along).length();
        let reach = self.radius + caster.radius;
        across <= reach && along >= -reach
    }

    /// Adds a caster that [`Cascade::reaches`] the slice, extending the reach toward the light.
    pub(crate) fn add_caster(&mut self, caster: Sphere) {
        let along = (caster.center - self.center).dot(self.toward) + caster.radius;
        self.reach = self.reach.max(along);
    }
}

/// A shadowed local light and what its shadow map draws. Its shadow map culls against the
/// sphere of its range, for spot lights as well.
#[derive(Clone, Debug, PartialEq)]
pub struct ShadowedLight {
    /// The light.
    pub light: LightHandle,
    /// What its shadow map draws.
    pub draws: Vec<Draw>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_cascades_split_logarithmically_up_to_150_m() {
        let s = cascade_slices(4, 0.1, 5_000.0);
        let ends: Vec<f32> = s.iter().map(|&(_, f)| f).collect();
        for (end, want) in ends.iter().zip([3.5, 12.25, 42.86, 150.0]) {
            assert!((end - want).abs() < 0.01, "{ends:?}");
        }
        assert!((s[0].0 - 0.1).abs() < 1e-6);
        assert!(s.windows(2).all(|w| (w[0].1 - w[1].0).abs() < 1e-6));
        assert_eq!(cascade_slices(1, 0.1, 5_000.0), vec![(0.1, 150.0)]);
        assert_eq!(cascade_slices(4, 0.1, 10.0).last().unwrap().1, 10.0);
    }

    #[test]
    fn a_caster_reaches_a_cascade_from_the_light_side_only() {
        let c = Cascade {
            near: 0.0,
            far: 10.0,
            center: Vec3::ZERO,
            radius: 5.0,
            toward: Vec3::Y,
            reach: 5.0,
            draws: Vec::new(),
        };
        let at = |x: f32, y: f32| {
            c.reaches(Sphere {
                center: Vec3::new(x, y, 0.0),
                radius: 1.0,
            })
        };
        assert!(at(0.0, 0.0));
        assert!(at(0.0, 1_000.0), "high above, toward the light");
        assert!(at(5.9, 30.0), "overlapping the column's side");
        assert!(!at(6.1, 30.0), "beside the column");
        assert!(!at(0.0, -6.1), "below the slice, away from the light");
    }
}
