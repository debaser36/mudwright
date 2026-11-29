//! Tests of ground cover's scatter on the CPU model that render's compute shader follows.

use std::collections::{HashMap, HashSet};

use mudwright_core::math::Vec3;

use super::{MAX_INSTANCES, layer_weight, scatter};
use crate::cooked::Terrain;
use crate::source::Cover;
use crate::testkit::{Files, fractal, layer, shaped, weight_pngs, with_weights};

/// The camera, at eye height above the flat test terrains' ground.
const EYE: Vec3 = Vec3::new(0.0, 1.7, 0.0);
/// The density at which the scatter would place about 400,000 instances within 60 m.
const DENSE: f32 = 48.5;

fn grass(density: f32, min_weight: f32) -> Cover {
    Cover {
        mesh: "t/grass".to_owned(),
        density,
        size: (0.8, 1.2),
        min_weight,
    }
}

/// A flat terrain of `cells` × `cells` cells at 1 m spacing, centered on the origin, whose one
/// layer grows grass of `density` per square meter, with a 60 m cover distance.
fn grassy(cells: u32, density: f32) -> Terrain {
    let mut t = shaped(cells + 1, 1.0, |_, _| 0.0);
    t.layers[0].cover.push(grass(density, 0.5));
    t.cover_distance = 60.0;
    t
}

fn distances(t: &Terrain, eye: Vec3, d: f32) -> Vec<f32> {
    scatter(t, eye, d, MAX_INSTANCES)
        .instances
        .iter()
        .map(|i| i.position.distance(eye))
        .collect()
}

// req: ENG-TER-015
#[test]
fn no_instance_grows_beyond_60_m_at_full_draw_distance_scale_nor_beyond_36_m_at_60_percent() {
    let t = grassy(256, 4.0);
    for (scale, edge) in [(1.0, 60.0), (0.6, 36.0)] {
        let d = t.cover_distance * scale;
        let s = scatter(&t, EYE, d, MAX_INSTANCES);
        assert!(s.instances.len() < MAX_INSTANCES as usize, "under the cap");
        assert_eq!(s.distance, d, "the cap doesn't lower the distance");
        let far: Vec<f32> = distances(&t, EYE, d);
        let farthest = far.iter().copied().fold(0.0, f32::max);
        assert!(farthest < edge, "an instance {farthest} m away at {scale}");
        assert!(
            farthest > 0.9 * edge,
            "grows out to near the edge: {farthest} m"
        );
        // Every candidate grows within the inner 70 %, about half of them beyond it.
        let ring = |a: f32, b: f32| far.iter().filter(|&&x| x >= a && x < b).count() as f32;
        let area = |a: f32, b: f32| 4.0 * std::f32::consts::PI * (b * b - a * a);
        let inner = ring(0.0, 0.6 * edge) / area(0.0, 0.6 * edge);
        let outer = ring(0.7 * edge, edge) / area(0.7 * edge, edge);
        assert!((0.95..1.05).contains(&inner), "inner share {inner}");
        assert!((0.4..0.6).contains(&outer), "thinning share {outer}");
    }
}

// req: ENG-TER-025
#[test]
fn no_instance_grows_in_an_8_by_8_cell_hole_painted_with_grass() {
    let mut t = grassy(128, 20.0);
    let hole = |cx: u32, cz: u32| (60..68).contains(&cx) && (60..68).contains(&cz);
    let cells = t.cells_x();
    let mut bits = vec![0u8; (cells * cells).div_ceil(8) as usize];
    for cz in 0..cells {
        for cx in (0..cells).filter(|&cx| hole(cx, cz)) {
            let i = (cz * cells + cx) as usize;
            bits[i / 8] |= 1 << (i % 8);
        }
    }
    t.grid_mut().holes = bits;
    let cell_of = |p: Vec3| {
        (
            ((p.x - t.origin[0]) / t.spacing).floor() as u32,
            ((p.z - t.origin[1]) / t.spacing).floor() as u32,
        )
    };
    let s = scatter(&t, EYE, 60.0, MAX_INSTANCES);
    let inside = s
        .instances
        .iter()
        .filter(|i| {
            let (cx, cz) = cell_of(i.position);
            hole(cx, cz)
        })
        .count();
    assert_eq!(inside, 0, "instances in the hole");
    let around = s
        .instances
        .iter()
        .filter(|i| {
            let (cx, cz) = cell_of(i.position);
            (56..72).contains(&cx) && (56..72).contains(&cz) && !hole(cx, cz)
        })
        .count();
    assert!(around > 2000, "grass grows around the hole: {around}");
}

/// A 128 × 128 cell terrain painted with layer 0 at 0.4 and layer 1 at 0.6 everywhere, whose
/// layer 0 grows grass of minimum weight `min_weight`.
fn painted_04(min_weight: f32) -> Terrain {
    let mut files = Files::flat(129);
    files.mesh("t/grass", 50);
    let top = with_weights(&mut files, weight_pngs(65, 1, |_, _| vec![102, 153]));
    let cover =
        format!("[[layer.cover]]\nmesh = \"t/grass\"\ndensity = 4\nmin_weight = {min_weight}");
    let text = format!(
        "heightmap = \"t/height\"\nheight_range = [-20.0, 380.0]\n{top}\n{}{}",
        layer(0, &cover),
        layer(1, "")
    );
    files.cook(&text).unwrap().terrain
}

// req: ENG-TER-026
#[test]
fn grass_of_minimum_weight_0_5_doesnt_grow_on_a_patch_painted_at_0_4() {
    let t = painted_04(0.5);
    let w = layer_weight(&t, 40.3, 77.8, 0);
    assert!((w - 0.4).abs() < 0.01, "the grass layer's weight is {w}");
    let eye = Vec3::new(0.0, 1.7 + t.ground_height(64.0, 64.0), 0.0);
    let s = scatter(&t, eye, 60.0, MAX_INSTANCES);
    assert_eq!(s.instances.iter().filter(|i| i.kind == 0).count(), 0);
    // At a minimum of 0.3, the same patch grows it.
    let t = painted_04(0.3);
    assert!(scatter(&t, eye, 60.0, MAX_INSTANCES).instances.len() > 10_000);
}

// req: ENG-TER-032
#[test]
fn a_density_that_would_scatter_400_000_instances_scatters_at_most_200_000_keeping_the_nearest() {
    let t = grassy(256, DENSE);
    let uncapped = scatter(&t, EYE, 60.0, u32::MAX);
    let all = uncapped.instances.len();
    assert!((390_000..=410_000).contains(&all), "uncapped: {all}");
    let capped = scatter(&t, EYE, 60.0, MAX_INSTANCES);
    let n = capped.instances.len();
    assert!((190_000..=200_000).contains(&n), "capped: {n}");
    assert!(capped.distance < 60.0, "the effective distance drops");
    let kept: HashSet<(u32, [u32; 2])> =
        capped.instances.iter().map(|i| (i.kind, i.cell)).collect();
    let near: Vec<_> = uncapped
        .instances
        .iter()
        .filter(|i| i.position.distance(EYE) < 20.0)
        .collect();
    assert!(near.len() > 50_000);
    for i in near {
        assert!(kept.contains(&(i.kind, i.cell)), "{i:?} dropped");
    }
    for i in &capped.instances {
        let d = i.position.distance(EYE);
        assert!(d < capped.distance, "{d} m beyond {} m", capped.distance);
    }
}

// req: ENG-TER-014
#[test]
fn the_scatter_at_a_pose_is_the_same_after_the_camera_moves_500_m_away_and_back() {
    let mut t = shaped(257, 1.0, |c, r| fractal(c as f32, r as f32, 10.0));
    t.layers[0].cover.extend([grass(6.0, 0.5), grass(0.5, 0.5)]);
    let ground = t.ground_height(128.0, 128.0);
    let eye = Vec3::new(0.0, ground + 1.7, 0.0);
    let first = scatter(&t, eye, 60.0, MAX_INSTANCES);
    let away = scatter(&t, eye + Vec3::new(500.0, 0.0, 0.0), 60.0, MAX_INSTANCES);
    assert!(
        away.instances.is_empty(),
        "nothing grows 500 m away, beyond the grid"
    );
    let back = scatter(&t, eye, 60.0, MAX_INSTANCES);
    assert!(first.instances.len() > 50_000);
    assert_eq!(first, back);
    // A tuft stays where it is as the camera moves: what two nearby poses both scatter is the
    // same instance in both.
    let moved = scatter(&t, eye + Vec3::new(25.0, 0.0, -10.0), 60.0, MAX_INSTANCES);
    let at: HashMap<_, _> = moved
        .instances
        .iter()
        .map(|i| ((i.kind, i.cell), i))
        .collect();
    let mut shared = 0;
    for i in &first.instances {
        if let Some(&m) = at.get(&(i.kind, i.cell)) {
            assert_eq!(i, m);
            shared += 1;
        }
    }
    assert!(shared > 20_000, "{shared} shared instances");
}
