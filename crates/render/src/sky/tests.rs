use super::*;
use crate::{GraphicsSettings, Scene};

fn hours(h: f64) -> f64 {
    h / 24.0
}

/// The angle above the horizon in degrees.
fn elevation(v: Vec3) -> f64 {
    f64::from(v.y.clamp(-1.0, 1.0)).asin().to_degrees()
}

fn angle_deg(a: Vec3, b: Vec3) -> f64 {
    f64::from(a.normalize().dot(b.normalize()).clamp(-1.0, 1.0))
        .acos()
        .to_degrees()
}

fn test_region() -> SkyParams {
    SkyParams {
        sunrise: hours(4.0),
        sunset: hours(20.0),
        sun_elevation: 30f64.to_radians(),
        moon_cycle: 4.0,
        ..SkyParams::default()
    }
}

fn at(day: u64, fraction: f64) -> TimeOfDay {
    TimeOfDay { day, fraction }
}

// req: ENG-REN-060
#[test]
fn test_region_sun_crosses_the_horizon_at_its_times_and_peaks_at_its_elevation() {
    let sky = test_region();
    assert!(elevation(sky.sun(hours(4.0))).abs() < 0.5);
    assert!(elevation(sky.sun(hours(20.0))).abs() < 0.5);
    assert!((elevation(sky.sun(hours(12.0))) - 30.0).abs() < 0.5);
    // Above the horizon between, below it outside.
    for h in [5.0, 8.0, 16.0, 19.0] {
        assert!(elevation(sky.sun(hours(h))) > 0.0, "at {h}:00");
    }
    for h in [0.0, 2.0, 21.0, 23.0] {
        assert!(elevation(sky.sun(hours(h))) < 0.0, "at {h}:00");
    }
}

// req: ENG-REN-060
#[test]
fn moon_phase_follows_the_cycle_without_jumping_at_midnight() {
    let sky = test_region();
    let full = |t| sky.state(t).moon_illumination;
    assert!(full(at(0, 0.0)) > 0.999);
    assert!(full(at(4, 0.0)) > 0.999);
    assert!(full(at(2, 0.0)) < 0.001);
    // The last frame of a day and the first of the next, at 600× clock rate and 60 fps.
    let frame = 600.0 / 60.0 / 86_400.0;
    for day in 0..12 {
        let last = full(at(day, 1.0 - frame));
        let first = full(at(day + 1, 0.0));
        assert!((last - first).abs() < 0.01, "day {day}: {last} -> {first}");
    }
    // Far into a game, the phase keeps its precision.
    assert!(full(at(4_000_000, 0.0)) > 0.999);
    assert!(full(at(4_000_002, 0.0)) < 0.001);
}

// req: ENG-REN-060
#[test]
fn default_sun_rises_east_and_stands_due_south_at_noon() {
    let sky = SkyParams::default();
    let noon = sky.sun(hours(12.0));
    let south = Vec3::Z;
    assert!(angle_deg(Vec3::new(noon.x, 0.0, noon.z), south) < 0.5);
    assert!((elevation(noon) - 60.0).abs() < 0.5);
    assert!(angle_deg(sky.sun(hours(6.0)), Vec3::X) < 0.5);
    assert!(angle_deg(sky.sun(hours(18.0)), -Vec3::X) < 0.5);
    // Leaning right puts the noon sun north.
    let right = SkyParams {
        sun_side: SunSide::Right,
        ..sky
    };
    let noon = right.sun(hours(12.0));
    assert!(angle_deg(Vec3::new(noon.x, 0.0, noon.z), -Vec3::Z) < 0.5);
}

// req: ENG-REN-060
#[test]
fn moon_follows_the_sun_half_a_day_later() {
    let sky = SkyParams::default();
    assert!(elevation(sky.moon(hours(18.0))).abs() < 0.5);
    assert!(elevation(sky.moon(hours(6.0))).abs() < 0.5);
    assert!((elevation(sky.moon(0.0)) - 60.0).abs() < 0.5);
    let region = test_region();
    assert!(elevation(region.moon(hours(16.0))).abs() < 0.5);
    assert!(elevation(region.moon(hours(8.0))).abs() < 0.5);
    // Up from 16:00 to 8:00, so up at noon's end of the day and down mid-morning.
    assert!(elevation(region.moon(hours(18.0))) > 0.0);
    assert!(elevation(region.moon(hours(12.0))) < 0.0);
}

// The sky state's part of ENG-REN-021; tagged once render's GPU passes draw the discs and sky.
#[test]
fn directional_light_points_at_the_body_the_path_model_gives() {
    for sky in [SkyParams::default(), test_region()] {
        for i in 0..12 {
            let f = (f64::from(i) * 2.0 + 1.0) / 24.0;
            let state = sky.state(at(1, f));
            assert!(angle_deg(state.sun, sky.sun(f)) < 0.5);
            assert!(angle_deg(state.moon, sky.moon(f)) < 0.5);
            let (sun_up, moon_up) = (elevation(state.sun) > 0.0, elevation(state.moon) > 0.0);
            match state.light {
                Some(l) if sun_up => {
                    assert_eq!(l.body, Body::Sun, "at {f}");
                    assert!(angle_deg(l.toward, state.sun) < 0.5);
                }
                Some(l) if moon_up => {
                    assert_eq!(l.body, Body::Moon, "at {f}");
                    assert!(angle_deg(l.toward, state.moon) < 0.5);
                }
                Some(l) => panic!("{:?} below the horizon at {f}", l.body),
                None => assert!(!sun_up && !moon_up, "no light at {f}"),
            }
        }
    }
}

// The sky state's part of ENG-REN-021; tagged once render's GPU passes draw the discs and sky.
#[test]
fn directional_light_fades_around_each_crossing() {
    let sky = SkyParams::default();
    let strength = |f: f64| sky.state(at(0, f)).light.map_or(0.0, |l| l.strength);
    assert_eq!(strength(hours(12.0)), 1.0);
    assert!(strength(hours(18.0)) < 1e-3);
    assert!(strength(hours(6.0)) < 1e-3);
    // Half faded a quarter of the fade before and after sunset.
    assert!((strength(hours(18.0) - LIGHT_FADE / 4.0) - 0.5).abs() < 1e-3);
    let moon = sky.state(at(0, hours(18.0) + LIGHT_FADE / 4.0));
    let l = moon.light.unwrap();
    assert_eq!(l.body, Body::Moon);
    assert!((l.strength - 0.5 * moon.moon_illumination).abs() < 1e-3);
    // Full strength outside the fade, scaled by the phase for the moon.
    let night = sky.state(at(3, 0.0));
    assert_eq!(night.light.unwrap().strength, night.moon_illumination);
    // Continuous over a day: no step bigger than the fade's slope allows.
    let n = 24 * 60;
    let step = 1.0 / f64::from(n);
    let max_step = (step / (LIGHT_FADE / 2.0)) as f32 + 1e-4;
    for i in 0..n {
        let (a, b) = (
            strength(f64::from(i) * step),
            strength(f64::from(i + 1) * step),
        );
        assert!((a - b).abs() <= max_step, "at minute {i}: {a} -> {b}");
    }
}

// The sky state's part of ENG-REN-021; tagged once render's GPU passes draw the discs and sky.
#[test]
fn moon_crossings_while_the_sun_is_down_fade_the_light() {
    // Days of 16 hours: the moon sets at 8:00 (sun up, no change) and rises at 16:00 (sun up),
    // so the night is the moon's alone and no light is ever missing at night.
    let sky = test_region();
    let night = sky.state(at(0, hours(0.0))).light.unwrap();
    assert_eq!(night.body, Body::Moon);
    // Short days: the moon is up from 20:00 to 2:00, both while the sun is down, and the
    // light fades out before it sets and in after it rises, with darkness between.
    let short = SkyParams {
        sunrise: hours(8.0),
        sunset: hours(14.0),
        ..SkyParams::default()
    };
    assert_eq!(short.state(at(0, hours(3.0))).light, None);
    assert_eq!(short.state(at(0, hours(17.0))).light, None);
    for f in [
        hours(2.0) - LIGHT_FADE / 4.0,
        hours(20.0) + LIGHT_FADE / 4.0,
    ] {
        let state = short.state(at(0, f));
        let l = state.light.unwrap();
        assert_eq!(l.body, Body::Moon);
        assert!((l.strength - 0.5 * state.moon_illumination).abs() < 1e-3);
    }
}

// The scene's part of ENG-REN-022; tagged once render's GPU passes draw with the parameters.
#[test]
fn weather_and_grading_changes_reach_the_next_frame() {
    let mut scene = Scene::new();
    let s = GraphicsSettings::default();
    assert_eq!(scene.prepare(1.0, &s).weather, Weather::default());
    let mut handles = mudwright_core::HandleAllocator::new();
    let wet = Weather {
        cloud_cover: 0.8,
        fog_density: 0.02,
        haze: 0.5,
        wind_direction: Vec3::Z,
        wind_strength: 12.0,
        wetness: 1.0,
        grading: ColorGrading {
            from: None,
            to: Some(handles.allocate()),
            blend: 0.25,
        },
    };
    scene.weather = wet;
    assert_eq!(scene.prepare(1.0, &s).weather, wet);
    scene.time = at(0, hours(12.0));
    let noon = scene.prepare(1.0, &s).sky;
    assert_eq!(noon.light.unwrap().body, Body::Sun);
    scene.sky = SkyParams {
        sun_azimuth: 0.0,
        ..SkyParams::default()
    };
    let turned = scene.prepare(1.0, &s).sky;
    assert!(angle_deg(turned.sun, noon.sun) > 30.0);
}

#[test]
fn stars_turn_once_a_day_about_a_fixed_pole_the_way_the_sun_moves() {
    for sky in [SkyParams::default(), test_region()] {
        let rise = sky.sun(sky.sunrise);
        let top = sky.on_circle(PI / 2.0);
        let pole = rise.cross(top).normalize();
        // The star at the sunrise direction at midnight, in the star sphere's coordinates.
        let star = sky.star_rotation(0.0) * rise;
        for (fraction, turned) in [(0.25, top), (0.5, -rise), (1.0, rise)] {
            let world = sky.star_rotation(fraction).transpose() * star;
            assert!(angle_deg(world, turned) < 0.01, "{fraction}: {world}");
            // The star sphere's pole stays on the axis.
            let axis = sky.star_rotation(fraction).transpose() * Vec3::Y;
            assert!(angle_deg(axis, pole) < 0.01, "{fraction}: {axis}");
        }
    }
}
