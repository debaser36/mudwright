//! The sun's and moon's paths, the moon's phase, the directional light, the weather
//! parameters, and the sky pass (ENG-REN, Sky and weather).

use std::f64::consts::{PI, TAU};

use mudwright_core::math::{Mat3, Vec3};

use crate::residency::TextureHandle;

/// The clock time over which the directional light fades around a crossing: half an hour of a
/// 24-hour day, as a fraction of the day.
pub const LIGHT_FADE: f64 = 1.0 / 48.0;

/// The side of the sky the sun's arc leans toward, seen from above with sunrise at the bottom.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SunSide {
    /// Left of the line from sunrise to sunset.
    #[default]
    Left,
    /// Right of it.
    Right,
}

/// A region's sky parameters; the default is the engine's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkyParams {
    /// The sunrise time as a fraction of the day.
    pub sunrise: f64,
    /// The sunset time as a fraction of the day.
    pub sunset: f64,
    /// The sun's highest angle above the horizon, in radians.
    pub sun_elevation: f64,
    /// The compass direction of sunrise in radians, clockwise from north seen from above.
    pub sun_azimuth: f64,
    /// The side the sun's arc leans toward.
    pub sun_side: SunSide,
    /// Days from one full moon to the next.
    pub moon_cycle: f64,
    /// The cloud layer's texture, which repeats across the layer and whose red channel is the
    /// cloud density, best cooked with usage `mask`; `None` is the engine's.
    pub clouds: Option<TextureHandle>,
    /// The night sky's texture, by azimuth across and zenith angle down, each texel a star of
    /// its color; `None` is the engine's.
    pub stars: Option<TextureHandle>,
}

impl Default for SkyParams {
    fn default() -> Self {
        Self {
            sunrise: 0.25,
            sunset: 0.75,
            sun_elevation: 60f64.to_radians(),
            sun_azimuth: 90f64.to_radians(),
            sun_side: SunSide::Left,
            moon_cycle: 28.0,
            clouds: None,
            stars: None,
        }
    }
}

/// The in-game time: the clock's day counter and the fraction of the day elapsed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TimeOfDay {
    /// The day counter.
    pub day: u64,
    /// The fraction of the day, in `[0, 1)`.
    pub fraction: f64,
}

/// Which body the directional light is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Body {
    /// The sun.
    Sun,
    /// The moon.
    Moon,
}

/// The directional light of a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectionalLight {
    /// The body it comes from.
    pub body: Body,
    /// The unit vector from the scene toward the body; the light travels the opposite way.
    pub toward: Vec3,
    /// The body's full intensity is scaled by this, in `[0, 1]`: the fade around crossings
    /// and, for the moon, its illuminated fraction.
    pub strength: f32,
}

/// The sky of a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkyState {
    /// The unit vector toward the sun's disc.
    pub sun: Vec3,
    /// The unit vector toward the moon's disc.
    pub moon: Vec3,
    /// The position in the moon's cycle, in `[0, 1)`: 0 is full, 0.5 new.
    pub moon_age: f32,
    /// The moon's illuminated fraction: 1 full, 0 new.
    pub moon_illumination: f32,
    /// The directional light, or `None` when neither body is above the horizon.
    pub light: Option<DirectionalLight>,
}

impl Default for SkyState {
    fn default() -> Self {
        SkyParams::default().state(TimeOfDay::default())
    }
}

/// The shortest moon cycle and day half, in days, that the sky computes with.
const MIN_SPAN: f64 = 1e-3;

/// One body's arc: when it rises and how long it stays above the horizon, as fractions of
/// the day.
#[derive(Clone, Copy)]
struct Arc {
    rise: f64,
    up: f64,
}

impl Arc {
    /// The fraction of the day since rising, in `[0, 1)`.
    fn since_rise(self, f: f64) -> f64 {
        (f - self.rise).rem_euclid(1.0)
    }

    fn is_up(self, f: f64) -> bool {
        self.since_rise(f) < self.up
    }

    /// The angle along the circle: 0 at rising, π at setting, constant speed on each half.
    fn angle(self, f: f64) -> f64 {
        let t = self.since_rise(f);
        if t < self.up {
            PI * t / self.up
        } else {
            PI + PI * (t - self.up) / (1.0 - self.up)
        }
    }

    fn set(self) -> f64 {
        (self.rise + self.up).rem_euclid(1.0)
    }
}

/// The distance between two fractions of a day, going around midnight if shorter.
fn circular(a: f64, b: f64) -> f64 {
    let d = (a - b).rem_euclid(1.0);
    d.min(1.0 - d)
}

impl SkyParams {
    /// The unit vector toward a compass direction in radians clockwise from north. North is
    /// −Z and east +X (ENG-REN, Sky and weather).
    fn compass(azimuth: f64) -> [f64; 3] {
        [azimuth.sin(), 0.0, -azimuth.cos()]
    }

    fn sun_arc(&self) -> Arc {
        let up = (self.sunset - self.sunrise)
            .rem_euclid(1.0)
            .clamp(MIN_SPAN, 1.0 - MIN_SPAN);
        Arc {
            rise: self.sunrise.rem_euclid(1.0),
            up,
        }
    }

    fn moon_arc(&self) -> Arc {
        let sun = self.sun_arc();
        Arc {
            rise: (sun.rise + 0.5).rem_euclid(1.0),
            up: sun.up,
        }
    }

    /// The point of the sun's circle at an angle from sunrise.
    fn on_circle(&self, angle: f64) -> Vec3 {
        let r = Self::compass(self.sun_azimuth);
        // Left of the way from sunrise to sunset, seen from above: r × up.
        let left = [-r[2], 0.0, r[0]];
        let side = match self.sun_side {
            SunSide::Left => 1.0,
            SunSide::Right => -1.0,
        };
        let e = self.sun_elevation.clamp(0.0, PI / 2.0);
        let top = [side * e.cos() * left[0], e.sin(), side * e.cos() * left[2]];
        let (s, c) = angle.sin_cos();
        Vec3::new(
            (c * r[0] + s * top[0]) as f32,
            (c * r[1] + s * top[1]) as f32,
            (c * r[2] + s * top[2]) as f32,
        )
        .normalize()
    }

    /// The unit vector toward the sun at a fraction of the day.
    pub fn sun(&self, fraction: f64) -> Vec3 {
        self.on_circle(self.sun_arc().angle(fraction))
    }

    /// The rotation from the region's directions to the star sphere's at a fraction of the day.
    /// The stars turn once a day about the axis of the sun's circle, the way the sun moves
    /// along it, at constant speed. The star sphere's pole, its +Y, lies on that axis, so it
    /// stays in place in the sky.
    pub(crate) fn star_rotation(&self, fraction: f64) -> Mat3 {
        let rise = self.on_circle(0.0);
        let axis = rise.cross(self.on_circle(PI / 2.0)).normalize();
        let sphere = Mat3::from_cols(rise, axis, rise.cross(axis));
        let turned = (TAU * fraction.rem_euclid(1.0)) as f32;
        sphere.transpose() * Mat3::from_axis_angle(axis, -turned)
    }

    /// The unit vector toward the moon at a fraction of the day: where the sun was half a day
    /// earlier.
    pub fn moon(&self, fraction: f64) -> Vec3 {
        self.sun(fraction - 0.5)
    }

    /// The position in the moon's cycle, in `[0, 1)`: 0 is full, 0.5 new.
    pub fn moon_age(&self, time: TimeOfDay) -> f64 {
        let cycle = self.moon_cycle.max(MIN_SPAN);
        // The day counter modulo the cycle first, so the sum keeps its precision.
        let day = (time.day as f64).rem_euclid(cycle);
        ((day + time.fraction) / cycle).rem_euclid(1.0)
    }

    /// The sky at a time.
    pub fn state(&self, time: TimeOfDay) -> SkyState {
        let f = time.fraction;
        let age = self.moon_age(time);
        let illumination = 0.5 * (1.0 + (TAU * age).cos());
        let sun = self.sun(f);
        let moon = self.moon(f);
        SkyState {
            sun,
            moon,
            moon_age: age as f32,
            moon_illumination: illumination as f32,
            light: self.light(f, sun, moon, illumination),
        }
    }

    /// The sun while it is up, else the moon while it is up, fading out over the quarter hour
    /// before each change of body and in over the quarter hour after it.
    fn light(&self, f: f64, sun: Vec3, moon: Vec3, illumination: f64) -> Option<DirectionalLight> {
        let (s, m) = (self.sun_arc(), self.moon_arc());
        let (body, toward, scale) = if s.is_up(f) {
            (Body::Sun, sun, 1.0)
        } else if m.is_up(f) {
            (Body::Moon, moon, illumination)
        } else {
            return None;
        };
        // The body changes at every sun crossing, and at a moon crossing while the sun is down.
        let mut changes = vec![s.rise, s.set()];
        changes.extend([m.rise, m.set()].into_iter().filter(|&c| !s.is_up(c)));
        let half = LIGHT_FADE / 2.0;
        let fade = changes
            .into_iter()
            .map(|c| (circular(f, c) / half).min(1.0))
            .fold(1.0, f64::min);
        Some(DirectionalLight {
            body,
            toward,
            strength: (fade * scale) as f32,
        })
    }
}

/// A blend between two color grading tables; `None` is the engine's neutral table.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ColorGrading {
    /// The table blended from.
    pub from: Option<TextureHandle>,
    /// The table blended to.
    pub to: Option<TextureHandle>,
    /// How far toward `to`, in `[0, 1]`.
    pub blend: f32,
}

/// The weather parameters a game changes at run time (ENG-REN-022); the region entry holds
/// their defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Weather {
    /// The sky's cloud cover, in `[0, 1]`.
    pub cloud_cover: f32,
    /// Fog density per meter, added to the distance fog that hides the view distance's edge.
    pub fog_density: f32,
    /// The sky's haze, in `[0, 1]`.
    pub haze: f32,
    /// The wind's horizontal direction, a unit vector.
    pub wind_direction: Vec3,
    /// The wind's strength in meters per second.
    pub wind_strength: f32,
    /// How wet surfaces are, in `[0, 1]`.
    pub wetness: f32,
    /// The color grading tables.
    pub grading: ColorGrading,
}

impl Default for Weather {
    fn default() -> Self {
        Self {
            cloud_cover: 0.0,
            fog_density: 0.0,
            haze: 0.0,
            wind_direction: Vec3::X,
            wind_strength: 0.0,
            wetness: 0.0,
            grading: ColorGrading::default(),
        }
    }
}

pub(crate) mod builtin;
pub(crate) mod cube;
pub(crate) mod pass;
#[cfg(test)]
mod tests;
