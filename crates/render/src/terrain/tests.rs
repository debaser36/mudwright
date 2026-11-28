//! The culling planes and the blocks the frame's passes draw, on the CPU.

use std::sync::Arc;

use mudwright_core::math::{Quat, Vec3};
use mudwright_terrain::testkit::shaped;

use super::planes;
use crate::opaque::view_proj;
use crate::scene::Scene;
use crate::settings::GraphicsSettings;
use crate::sky::TimeOfDay;
use crate::view::Camera;

fn inside(planes: &[mudwright_core::math::Vec4], p: Vec3) -> bool {
    planes.iter().all(|q| q.truncate().dot(p) + q.w >= 0.0)
}

#[test]
fn a_view_projections_planes_bound_what_it_shows() {
    let camera = Camera {
        position: Vec3::new(10.0, 5.0, -3.0),
        rotation: Quat::from_rotation_y(0.4),
        ..Camera::default()
    };
    let p = planes(view_proj(&camera, 16.0 / 9.0));
    let forward = camera.rotation * Vec3::NEG_Z;
    let at = |d: f32| camera.position + forward * d;
    assert!(inside(&p, at(1.0)) && inside(&p, at(4_000.0)));
    assert!(!inside(&p, at(-1.0)), "behind the camera");
    assert!(!inside(&p, at(0.05)), "before the near plane");
    assert!(!inside(&p, at(5_001.0)), "beyond the far plane");
    let right = camera.rotation * Vec3::X;
    assert!(
        !inside(&p, at(10.0) + right * 20.0),
        "beyond the right edge"
    );
}

#[test]
fn the_main_view_and_each_cascade_select_their_blocks_one_level_apart() {
    let mut scene = Scene::new();
    let aspect = 16.0 / 9.0;
    let settings = GraphicsSettings::default();
    assert!(scene.prepare(aspect, &settings).terrain.main.is_empty());

    scene.terrain = Some(Arc::new(shaped(1025, 1.0, |_, _| 0.0)));
    scene.time = TimeOfDay {
        day: 0,
        fraction: 0.5,
    };
    scene.camera.position = Vec3::new(0.0, 20.0, 0.0);
    scene.camera.rotation = Quat::from_rotation_x(-0.5);
    let prepared = scene.prepare(aspect, &settings);
    let blocks = &prepared.terrain;
    assert!(blocks.main.iter().any(|b| b.level == 0));
    assert_eq!(blocks.cascades.len(), prepared.cascades.len());
    assert!(!blocks.cascades.is_empty(), "the sun is up at noon");
    // A near cascade may hold only air above the ground, and so no block.
    assert!(blocks.cascades.iter().any(|c| !c.is_empty()));
    assert!(blocks.cascades.iter().flatten().all(|b| b.level >= 1));
}
