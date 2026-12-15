use mudwright_core::math::Vec2;

use super::*;
use crate::testkit::shaped;

/// 33 × 33 samples at 1 m around the origin, flat at 0 m over a height range of −20 to 380 m.
fn flat() -> (Terrain, Vec<u16>) {
    let mut t = shaped(33, 1.0, |_, _| 0.0);
    t.height_range = (-20.0, 380.0);
    let zero = (20.0 / 400.0 * 65535.0_f32).round() as u16;
    let heights = vec![zero; 33 * 33];
    t.grid_mut().heights = heights.clone();
    (t, heights)
}

fn brush(radius: f32, strength: f32) -> Brush {
    Brush {
        radius,
        strength,
        falloff: Falloff::Smooth,
    }
}

/// The height of sample (`sx`, `sz`) in meters after applying `patch`.
fn height(t: &Terrain, heights: &[u16], patch: &HeightPatch, sx: u32, sz: u32) -> f32 {
    let mut h = heights.to_vec();
    patch.apply(&mut h, t.width);
    t.height_of(h[(sz * t.width + sx) as usize])
}

#[test]
fn a_raise_lifts_the_center_by_the_strength_and_leaves_samples_beyond_the_radius() {
    let (t, heights) = flat();
    let p = sculpt(&t, &heights, Sculpt::Raise, &brush(4.0, 2.0), &[Vec2::ZERO]).unwrap();
    // Sample (16, 16) lies at the origin.
    let step = 400.0 / 65535.0;
    assert!((height(&t, &heights, &p, 16, 16) - 2.0).abs() <= step);
    assert!(height(&t, &heights, &p, 18, 16) > 0.0);
    assert!(height(&t, &heights, &p, 18, 16) < 2.0);
    assert_eq!((p.x, p.z, p.width, p.depth), (12, 12, 9, 9));
    assert_eq!(
        p.get(12, 16),
        heights.first().copied(),
        "the radius has no effect"
    );
    // Two stamps raise twice as far.
    let two = sculpt(
        &t,
        &heights,
        Sculpt::Raise,
        &brush(4.0, 2.0),
        &[Vec2::ZERO; 2],
    )
    .unwrap();
    assert!((height(&t, &heights, &two, 16, 16) - 4.0).abs() <= step);
}

#[test]
fn heights_stay_within_the_16_bit_range() {
    let (t, heights) = flat();
    let up = sculpt(
        &t,
        &heights,
        Sculpt::Raise,
        &brush(3.0, 1000.0),
        &[Vec2::ZERO],
    )
    .unwrap();
    assert_eq!(up.get(16, 16), Some(u16::MAX));
    let down = sculpt(
        &t,
        &heights,
        Sculpt::Lower,
        &brush(3.0, 1000.0),
        &[Vec2::ZERO],
    )
    .unwrap();
    assert_eq!(down.get(16, 16), Some(0));
}

#[test]
fn smooth_and_flatten_move_heights_toward_their_targets() {
    let (t, mut heights) = flat();
    let spike = sculpt(
        &t,
        &heights,
        Sculpt::Raise,
        &brush(0.5, 10.0),
        &[Vec2::ZERO],
    )
    .unwrap();
    spike.apply(&mut heights, t.width);
    let smooth = sculpt(
        &t,
        &heights,
        Sculpt::Smooth,
        &brush(2.0, 1.0),
        &[Vec2::ZERO],
    )
    .unwrap();
    let h = height(&t, &heights, &smooth, 16, 16);
    assert!(h < 5.0 && h > -0.01, "{h}");
    let to = sculpt(
        &t,
        &heights,
        Sculpt::Flatten(3.0),
        &brush(6.0, 1.0),
        &[Vec2::ZERO],
    );
    let to = to.unwrap();
    assert!((height(&t, &heights, &to, 16, 16) - 3.0).abs() < 0.01);
    assert!((height(&t, &heights, &to, 15, 16) - 3.0).abs() < 1.0);
}

#[test]
fn a_stroke_off_the_grid_or_without_effect_changes_nothing() {
    let (t, heights) = flat();
    let far = [Vec2::new(500.0, 0.0)];
    assert_eq!(
        sculpt(&t, &heights, Sculpt::Raise, &brush(4.0, 1.0), &far),
        None
    );
    let none = sculpt(
        &t,
        &heights,
        Sculpt::Flatten(0.0),
        &brush(4.0, 1.0),
        &[Vec2::ZERO],
    );
    assert_eq!(none, None);
}

#[test]
fn a_patch_matches_a_terrain_whose_grid_holds_it() {
    let (mut t, mut heights) = flat();
    let p = sculpt(&t, &heights, Sculpt::Raise, &brush(4.0, 2.0), &[Vec2::ZERO]).unwrap();
    assert!(!p.matches(&t));
    p.apply(&mut heights, t.width);
    t.grid_mut().heights = heights.clone();
    assert!(p.matches(&t));
    let back = HeightPatch::read(&heights, t.width, p.x, p.z, p.width, p.depth);
    assert_eq!(back, p);
    t.release_grid();
    assert!(!p.matches(&t));
}

// req: ENG-EDIT-037
#[test]
fn a_weight_patch_matches_a_terrain_whose_weight_points_hold_it() {
    let (mut t, _) = flat();
    let mut w = [0u8; 16];
    w[2] = 255;
    let layer2 = WeightPoint::of_layer_weights(&w, 3);
    assert_eq!(layer2.layers()[0], 2);
    assert_eq!(layer2.raw_weights()[0], 255);
    let patch = WeightPatch {
        x: 1,
        z: 2,
        width: 2,
        depth: 1,
        points: vec![layer2; 2],
    };
    assert_eq!(patch.get(2, 2), Some(layer2));
    assert_eq!(patch.get(3, 2), None);
    // Without weight points, every point is layer 0 alone.
    assert!(!patch.matches(&t));
    let (nx, nz) = t.weight_points();
    let alone = WeightPoint::of_layer_weights(&[0; 16], 3);
    let unpainted = WeightPatch {
        points: vec![alone; 2],
        ..patch.clone()
    };
    assert!(unpainted.matches(&t));
    let mut points = vec![alone; (nx * nz) as usize];
    t.grid_mut().weights = points.clone();
    assert!(!patch.matches(&t));
    for px in 1..3 {
        points[(2 * nx + px) as usize] = layer2;
    }
    t.grid_mut().weights = points;
    assert!(patch.matches(&t));
    t.release_grid();
    assert!(!patch.matches(&t));
}
