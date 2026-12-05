//! The listener, distance attenuation, and direction (ENG-AUD, Spatial sound).

use mudwright_core::math::{Quat, Vec3};

/// Where the sound is heard from: the active camera's position and orientation. It looks
/// along its local −Z, with +Y up and +X to the right.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Listener {
    /// World position.
    pub position: Vec3,
    /// World orientation.
    pub rotation: Quat,
}

impl Default for Listener {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        }
    }
}

impl Listener {
    /// The direction of `point` in degrees from straight ahead, positive to the left, in
    /// -180..=180, ignoring height. A point straight above or below, or at the listener, is
    /// straight ahead.
    pub fn azimuth(&self, point: Vec3) -> f32 {
        let local = self.rotation.inverse() * (point - self.position);
        if local.x.hypot(local.z) < 1e-6 {
            return 0.0;
        }
        (-local.x).atan2(-local.z).to_degrees()
    }
}

/// A positional voice's distances, in metres, from its sound event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Distances {
    /// Within this distance the voice plays at full level.
    pub min: f32,
    /// From this distance on the voice is silent.
    pub max: f32,
}

impl Distances {
    /// The gain at `distance`: 1 within the minimum distance, then the minimum distance divided
    /// by the distance, faded linearly to 0 over the last 20% of the range up to the maximum.
    pub fn attenuation(self, distance: f32) -> f32 {
        let Self { min, max } = self;
        if distance.is_nan() || distance >= max {
            return 0.0;
        }
        if distance <= min {
            return 1.0;
        }
        let fade = 0.2 * (max - min);
        let fade_start = max - fade;
        let gain = min / distance;
        if distance > fade_start {
            gain * (max - distance) / fade
        } else {
            gain
        }
    }
}

/// Seconds an occlusion value takes to move from 0 to 1 or back when a ray flips.
pub(crate) const OCCLUSION_SECONDS: f32 = 0.2;

/// What full occlusion does to a world sound; game settings (ENG-AUD, Spatial sound).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Occlusion {
    /// How much quieter, in dB.
    pub depth_db: f32,
    /// The low-pass filter's cutoff, in Hz.
    pub cutoff_hz: f32,
}

impl Default for Occlusion {
    fn default() -> Self {
        Self {
            depth_db: 9.0,
            cutoff_hz: 1_000.0,
        }
    }
}

impl Occlusion {
    /// The gain at an occlusion value from 0 to 1, linear in dB.
    pub(crate) fn gain(self, occlusion: f32) -> f32 {
        if occlusion <= 0.0 {
            return 1.0;
        }
        10f32.powf(-self.depth_db.max(0.0) * occlusion.min(1.0) / 20.0)
    }

    /// The one-pole low-pass coefficient at `rate` Hz.
    pub(crate) fn lowpass(self, rate: u32) -> f32 {
        let w = std::f32::consts::TAU * self.cutoff_hz.max(1.0) / rate.max(1) as f32;
        1.0 - (-w).exp()
    }
}

/// Moves an occlusion value `step` toward 1 if `occluded`, else toward 0.
pub(crate) fn approach(value: f32, occluded: bool, step: f32) -> f32 {
    if occluded {
        (value + step).min(1.0)
    } else {
        (value - step).max(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mudwright_core::math::vec3;

    #[test]
    fn azimuth_is_left_positive_in_the_listeners_frame() {
        let mut listener = Listener::default();
        assert_eq!(listener.azimuth(vec3(0.0, 0.0, -5.0)), 0.0);
        assert!((listener.azimuth(vec3(-1.0, 0.0, 0.0)) - 90.0).abs() < 1e-4);
        assert!((listener.azimuth(vec3(1.0, 3.0, 0.0)) + 90.0).abs() < 1e-4);
        assert!((listener.azimuth(vec3(0.0, 0.0, 2.0)).abs() - 180.0).abs() < 1e-4);
        assert_eq!(listener.azimuth(vec3(0.0, 4.0, 0.0)), 0.0);
        // Turned 90° to the left, the old front is on the right.
        listener.rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        listener.position = vec3(10.0, 0.0, 0.0);
        assert!((listener.azimuth(vec3(10.0, 0.0, -1.0)) + 90.0).abs() < 1e-4);
    }

    #[test]
    fn attenuation_is_continuous_and_reaches_zero_at_the_maximum() {
        let d = Distances {
            min: 2.0,
            max: 12.0,
        };
        assert_eq!(d.attenuation(0.0), 1.0);
        assert_eq!(d.attenuation(2.0), 1.0);
        assert!((d.attenuation(4.0) - 0.5).abs() < 1e-6);
        // The fade starts at 10 m without a jump.
        assert!((d.attenuation(10.0) - 0.2).abs() < 1e-6);
        assert!((d.attenuation(11.0) - 2.0 / 11.0 * 0.5).abs() < 1e-6);
        assert_eq!(d.attenuation(12.0), 0.0);
        assert_eq!(d.attenuation(f32::NAN), 0.0);
        let mut last = 1.0;
        for cm in 0..1_300 {
            let g = d.attenuation(cm as f32 / 100.0);
            assert!(g <= last && last - g < 0.01, "at {cm} cm");
            last = g;
        }
    }
}
