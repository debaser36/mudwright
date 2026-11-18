use std::sync::Arc;

use mudwright_core::math::{Quat, Vec3};

use super::*;
use crate::exposure::Exposure;

const RED: Vec3 = Vec3::new(1.0, 0.0, 0.0);
const BLUE: Vec3 = Vec3::new(0.0, 0.0, 1.0);

fn volume(position: Vec3, size: Vec3, ambient: Vec3) -> InteriorVolume {
    InteriorVolume {
        position,
        rotation: Quat::IDENTITY,
        size,
        ambient_color: ambient,
        ambient_intensity: 1.0,
        exposure_bias: 0.0,
        directional_off: false,
        entry: Arc::from("place"),
        index: 0,
    }
}

/// Indirect light at a point: sky ambient or reflections of luminance `sky` and every probe
/// of luminance `probe`.
fn indirect(b: &InteriorBlend, sky: f32, probe: f32) -> f32 {
    b.sky * sky + b.probes.iter().map(|&(_, w)| w).sum::<f32>() * probe
}

// Groundwork for ENG-REN-003: tagged once the GPU passes draw it.
#[test]
fn a_volume_with_zero_ambient_leaves_its_floor_under_one_percent_of_outside() {
    // A sealed 6 x 3 x 6 m room; its volume reaches the margin beyond walls, floor, and ceiling.
    let mut scene = Scene::new();
    scene.add_volume(volume(
        Vec3::new(0.0, 1.5, 0.0),
        Vec3::new(8.0, 5.0, 8.0),
        Vec3::ZERO,
    ));
    let sky_ambient = 2_000.0;
    let inside = scene.interior_at(Vec3::ZERO);
    let outside = scene.interior_at(Vec3::new(20.0, 0.0, 0.0));
    let lit = |b: &InteriorBlend| b.sky * sky_ambient + b.ambient.max_element();
    assert!(lit(&inside) < 0.01 * lit(&outside), "{inside:?}");
}

// Groundwork for ENG-REN-072: tagged once the GPU passes draw it.
#[test]
fn reflections_fade_monotonically_over_the_margin_to_the_probe_alone() {
    // A door in the volume's wall at x = 5; a chrome sphere walks in along -x.
    let mut scene = Scene::new();
    scene.add_volume(volume(Vec3::ZERO, Vec3::splat(10.0), Vec3::ONE));
    let (sky, probe) = (5_000.0, 40.0);
    let mut last = f32::INFINITY;
    for step in 0..=60 {
        let x = 5.5 - step as f32 * 0.025;
        let r = indirect(&scene.interior_at(Vec3::new(x, 0.0, 0.0)), sky, probe);
        assert!(r <= last, "rises at x = {x}");
        last = r;
    }
    let deep = indirect(&scene.interior_at(Vec3::new(4.0, 0.0, 0.0)), sky, probe);
    assert!((deep - probe).abs() <= 0.01 * probe, "{deep}");
    let ambient = scene.interior_at(Vec3::new(4.5, 0.0, 0.0));
    assert!(ambient.sky > 0.0 && ambient.sky < 1.0, "ambient fades too");
}

// Groundwork for ENG-REN-073: tagged once the GPU passes draw it.
#[test]
fn the_smaller_of_overlapping_volumes_applies_and_fades_toward_the_larger() {
    let mut scene = Scene::new();
    scene.add_volume(volume(Vec3::ZERO, Vec3::splat(20.0), BLUE));
    scene.add_volume(volume(Vec3::ZERO, Vec3::splat(6.0), RED));
    let at = |x: f32| scene.interior_at(Vec3::new(x, 0.0, 0.0));
    assert_eq!(at(0.0).ambient, RED);
    assert_eq!(at(5.0).ambient, BLUE);
    let margin = at(2.5).ambient;
    assert!(
        margin.x > 0.0 && margin.z > 0.0 && margin.y == 0.0,
        "{margin}"
    );
    // No sky anywhere inside the large volume, its own margin aside.
    for step in 0..=80 {
        let x = -8.5 + step as f32 * 0.2125;
        assert_eq!(at(x).sky, 0.0, "sky at x = {x}");
    }
}

// Groundwork for ENG-REN-073: tagged once the GPU passes draw it.
#[test]
fn a_partial_overlap_and_equal_boxes_pick_the_winner_by_size_then_entry_then_index() {
    let mut scene = Scene::new();
    // Partly overlapping: the smaller wins in the overlap, whether or not it is contained.
    scene.add_volume(volume(Vec3::ZERO, Vec3::splat(10.0), BLUE));
    scene.add_volume(volume(Vec3::new(5.0, 0.0, 0.0), Vec3::splat(6.0), RED));
    assert_eq!(scene.interior_at(Vec3::new(3.0, 0.0, 0.0)).ambient, RED);

    let p = Vec3::new(100.0, 0.0, 0.0);
    let equal = |entry: &str, index: u32, ambient: Vec3| InteriorVolume {
        entry: Arc::from(entry),
        index,
        ..volume(p, Vec3::splat(4.0), ambient)
    };
    let mut scene = Scene::new();
    scene.add_volume(equal("b", 0, BLUE));
    scene.add_volume(equal("a", 1, RED));
    assert_eq!(
        scene.interior_at(p).ambient,
        RED,
        "entry ID first by code point"
    );
    let mut scene = Scene::new();
    scene.add_volume(equal("a", 1, BLUE));
    scene.add_volume(equal("a", 0, RED));
    assert_eq!(
        scene.interior_at(p).ambient,
        RED,
        "listed first within one entry"
    );
}

#[test]
fn a_rotated_volume_measures_its_margin_along_its_own_axes() {
    let v = InteriorVolume {
        rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
        ..volume(Vec3::ZERO, Vec3::new(10.0, 4.0, 2.0), Vec3::ONE)
    };
    // Its 10 m axis now runs along world z.
    assert_eq!(volume_weight(&v, Vec3::new(0.0, 0.0, 4.0)), 1.0);
    assert_eq!(volume_weight(&v, Vec3::new(4.0, 0.0, 0.0)), 0.0);
}

#[test]
fn a_volume_can_switch_the_directional_light_off() {
    let mut scene = Scene::new();
    scene.add_volume(InteriorVolume {
        directional_off: true,
        ..volume(Vec3::ZERO, Vec3::splat(10.0), Vec3::ONE)
    });
    assert_eq!(scene.interior_at(Vec3::ZERO).directional, 0.0);
    assert_eq!(scene.interior_at(Vec3::new(4.5, 0.0, 0.0)).directional, 0.5);
    assert_eq!(scene.interior_at(Vec3::new(9.0, 0.0, 0.0)).directional, 1.0);
}

// Groundwork for ENG-REN-077: tagged once the GPU passes draw it.
#[test]
fn surfaces_inside_a_volume_stay_dry_at_any_wetness() {
    let mut scene = Scene::new();
    scene.add_volume(volume(Vec3::ZERO, Vec3::splat(10.0), Vec3::ONE));
    scene.weather.wetness = 1.0;
    let wet = |x: f32| {
        scene
            .interior_at(Vec3::new(x, 0.0, 0.0))
            .wetness(scene.weather.wetness)
    };
    assert_eq!(wet(20.0), 1.0);
    assert_eq!(wet(0.0), 0.0);
    assert_eq!(wet(4.5), 0.5, "fades at the edge like the ambient");
}

/// The settled mean exposed luminance of a uniform image of this scene luminance, with the
/// scene's exposure bias at the camera.
fn settled(scene: &Scene, luminance: f32) -> f32 {
    let mut e = Exposure::default();
    for _ in 0..600 {
        e.update(
            Some(luminance.log2()),
            scene.camera_exposure_bias(),
            1.0 / 60.0,
        );
    }
    luminance * e.multiplier()
}

// Groundwork for ENG-REN-020: tagged once the GPU passes draw it.
#[test]
fn a_volume_bias_of_minus_two_stops_quarters_the_settled_image_and_fades_at_the_edge() {
    // The test cellar: lit by one torch, about 3 cd/m².
    let cellar = 3.0;
    let mut scene = Scene::new();
    scene.add_volume(InteriorVolume {
        exposure_bias: -2.0,
        ..volume(Vec3::ZERO, Vec3::new(8.0, 4.0, 8.0), Vec3::ZERO)
    });
    let mut unbiased = Scene::new();
    unbiased.add_volume(volume(Vec3::ZERO, Vec3::new(8.0, 4.0, 8.0), Vec3::ZERO));

    let none = settled(&unbiased, cellar);
    let biased = settled(&scene, cellar);
    assert!((biased / none - 0.25).abs() <= 0.025, "{biased} vs {none}");

    scene.camera.position = Vec3::new(3.5, 0.0, 0.0);
    let edge = settled(&scene, cellar);
    assert!(biased < edge && edge < none, "{biased} < {edge} < {none}");

    // The game's bias adds to the volume's.
    scene.camera.position = Vec3::ZERO;
    scene.exposure_bias = -1.0;
    assert!((settled(&scene, cellar) / none - 0.125).abs() <= 0.0125);
}
