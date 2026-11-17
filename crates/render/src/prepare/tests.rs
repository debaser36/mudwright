use std::sync::Arc;

use mudwright_core::math::{Affine3A, Quat, Vec3, Vec4};

use super::*;
use crate::frame::{Particle, PreviewInstance, PreviewLight, RibbonPoint};
use crate::scene::{Decal, InteriorVolume, LightShape, LocalLight, MeshInfo, MeshInstance};
use crate::view::Camera;
use crate::{LOD_THRESHOLDS, MeshHandle, PreviewRefused};

const ASPECT: f32 = 16.0 / 9.0;

fn cube(scene: &mut Scene, side: f32, levels: u8) -> MeshHandle {
    scene.add_mesh(MeshInfo {
        bounds: Sphere {
            center: Vec3::ZERO,
            radius: side * 3f32.sqrt() * 0.5,
        },
        levels,
    })
}

fn instance(mesh: MeshHandle, at: Vec3) -> MeshInstance {
    MeshInstance {
        mesh,
        transform: Affine3A::from_translation(at),
        max_draw_distance: None,
        casts_shadows: true,
        skinned: false,
    }
}

/// In front of the default camera, `d` meters away.
fn ahead(d: f32) -> Vec3 {
    Vec3::new(0.0, 0.0, -d)
}

fn prepare(scene: &mut Scene) -> Prepared {
    scene.prepare(ASPECT, &GraphicsSettings::default())
}

fn drawn(scene: &mut Scene, settings: &GraphicsSettings) -> bool {
    !scene.prepare(ASPECT, settings).main.is_empty()
}

/// The distance at which a single instance stops being drawn, searched in 1 cm steps.
fn stop_distance(scene: &mut Scene, h: InstanceHandle, settings: &GraphicsSettings) -> f32 {
    let mut desc = *scene.instance(h).unwrap();
    let mut d = 1.0;
    loop {
        desc.transform = Affine3A::from_translation(ahead(d));
        scene.update_instance(h, desc);
        if !drawn(scene, settings) {
            return d;
        }
        d += 0.01;
    }
}

// Main-view part of ENG-REN-012; tagged once scenery clusters exist.
#[test]
fn objects_behind_the_camera_get_no_main_view_draw() {
    let mut scene = Scene::new();
    let mesh = cube(&mut scene, 1.0, 1);
    for i in 0..100u8 {
        let x = f32::from(i % 10) * 2.0 - 9.0;
        let z = 5.0 + f32::from(i / 10) * 2.0;
        scene.add_instance(instance(mesh, Vec3::new(x, 0.0, z)));
    }
    assert_eq!(prepare(&mut scene).stats.main_view_draws, 0);
    let front = scene.add_instance(instance(mesh, ahead(10.0)));
    let p = prepare(&mut scene);
    assert_eq!(p.stats.main_view_draws, 1);
    assert_eq!(p.main[0].instance, front);
}

// Main-view part of ENG-REN-055; tagged once shadow passes exist.
#[test]
fn nothing_is_drawn_beyond_the_scaled_maximum_draw_distance() {
    let mut scene = Scene::new();
    let mesh = cube(&mut scene, 1.0, 1);
    let mut desc = instance(mesh, Vec3::ZERO);
    desc.max_draw_distance = Some(50.0);
    let h = scene.add_instance(desc);
    for (scale, max) in [(100, 50.0), (60, 30.0)] {
        let settings = GraphicsSettings {
            draw_distance: scale,
            ..GraphicsSettings::default()
        };
        for (d, expected) in [(max - 1.0, true), (max + 1.0, false)] {
            desc.transform = Affine3A::from_translation(ahead(d));
            scene.update_instance(h, desc);
            assert_eq!(
                drawn(&mut scene, &settings),
                expected,
                "scale {scale}, {d} m"
            );
        }
    }
}

// req: ENG-REN-086
#[test]
fn the_default_draw_distance_follows_the_bounding_radius() {
    let s = GraphicsSettings::default();
    let mut scene = Scene::new();
    scene.view_distance = 1_000.0;
    let crate_mesh = cube(&mut scene, 1.0, 1);
    let h = scene.add_instance(instance(crate_mesh, Vec3::ZERO));
    let d = stop_distance(&mut scene, h, &s);
    assert!((d - 130.0).abs() <= 1.0, "1 m cube stops at {d} m");
    scene.remove_instance(h);

    let small = cube(&mut scene, 0.1, 1);
    let h = scene.add_instance(instance(small, Vec3::ZERO));
    let d = stop_distance(&mut scene, h, &s);
    assert!((d - 30.0).abs() <= 1.0, "0.1 m cube stops at {d} m");
    scene.remove_instance(h);

    // A house of 20 m: the rule gives about 2,600 m, beyond the view distance.
    let house = cube(&mut scene, 20.0, 1);
    let h = scene.add_instance(instance(house, Vec3::ZERO));
    let d = stop_distance(&mut scene, h, &s);
    assert!((d - 1_000.0).abs() <= 1.0, "house stops at {d} m");
}

/// Moves a 4-level mesh from `from` to `to` meters in 1 cm steps and returns the screen
/// fractions at which its level changed, with the new level.
fn sweep(scene: &mut Scene, h: InstanceHandle, from: f32, to: f32) -> Vec<(f32, u8)> {
    let mut desc = *scene.instance(h).unwrap();
    let radius = 3f32.sqrt() * 0.5;
    let steps = ((to - from).abs() * 100.0) as u32;
    let mut level = None;
    let mut switches = Vec::new();
    for i in 0..=steps {
        let d = from + (to - from) * i as f32 / steps as f32;
        desc.transform = Affine3A::from_translation(ahead(d));
        scene.update_instance(h, desc);
        let lod = prepare(scene).main[0].lod;
        if level.is_some_and(|l| l != lod) {
            switches.push((lod::screen_fraction(radius, d, scene.camera.fov_y), lod));
        }
        level = Some(lod);
    }
    switches
}

// req: ENG-REN-085, ENG-REN-015
#[test]
fn levels_switch_at_their_screen_fractions_with_hysteresis() {
    let mut scene = Scene::new();
    let mesh = cube(&mut scene, 1.0, 4);
    let mut desc = instance(mesh, ahead(1.0));
    desc.max_draw_distance = Some(1_000.0);
    let h = scene.add_instance(desc);
    let close = |got: f32, want: f32| (got - want).abs() <= want * 0.05;

    let away = sweep(&mut scene, h, 1.0, 40.0);
    let levels: Vec<u8> = away.iter().map(|s| s.1).collect();
    assert_eq!(levels, [1, 2, 3], "each coarser level in turn");
    for ((f, _), want) in away.iter().zip([0.25, 0.12, 0.06]) {
        assert!(close(*f, want), "switched away at {f}, want {want}");
    }
    let back = sweep(&mut scene, h, 40.0, 1.0);
    let levels: Vec<u8> = back.iter().map(|s| s.1).collect();
    assert_eq!(levels, [2, 1, 0]);
    for ((f, _), want) in back.iter().zip([0.066, 0.132, 0.275]) {
        assert!(close(*f, want), "switched back at {f}, want {want}");
    }
}

// req: ENG-REN-015
#[test]
fn a_mesh_held_at_a_switching_distance_changes_level_at_most_once() {
    let mut scene = Scene::new();
    let mesh = cube(&mut scene, 1.0, 4);
    let mut desc = instance(mesh, Vec3::ZERO);
    desc.max_draw_distance = Some(1_000.0);
    let h = scene.add_instance(desc);
    let radius = 3f32.sqrt() * 0.5;
    let half = (scene.camera.fov_y * 0.5).tan();
    for threshold in LOD_THRESHOLDS {
        let d = radius / (threshold * half);
        desc.transform = Affine3A::from_translation(ahead(d));
        scene.update_instance(h, desc);
        let mut level = prepare(&mut scene).main[0].lod;
        let mut changes = 0;
        // Seeded jitter of the camera within ±1 cm.
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        for _ in 0..600 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let j = (seed % 2001) as f32 / 1000.0 - 1.0;
            scene.camera.position = Vec3::new(0.0, 0.0, j * 0.01);
            let lod = prepare(&mut scene).main[0].lod;
            changes += u32::from(lod != level);
            level = lod;
        }
        assert!(
            changes <= 1,
            "{changes} changes at the {threshold} threshold"
        );
    }
}

fn light(at: Vec3, intensity: f32, area: &str) -> LocalLight {
    LocalLight {
        position: at,
        shape: LightShape::Point,
        color: Vec3::ONE,
        intensity,
        range: 5.0,
        casts_shadows: false,
        area: Arc::from(area),
    }
}

// req: ENG-REN-044
#[test]
fn beyond_256_lights_in_view_the_lowest_reach_is_left_out() {
    let mut scene = Scene::new();
    let mut lights = Vec::new();
    for i in 0..300u16 {
        let at = Vec3::new(f32::from(i % 20) - 10.0, 0.0, -10.0 - f32::from(i / 20));
        let intensity = 100.0 + f32::from(i * 7 % 300);
        lights.push((
            scene.add_light(light(at, intensity, "village")),
            reach(intensity, at, Vec3::ZERO),
        ));
    }
    let p = prepare(&mut scene);
    lights.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut want: Vec<_> = lights[..256].iter().map(|l| l.0).collect();
    let mut got = p.lights.clone();
    want.sort();
    got.sort();
    assert_eq!(got, want);
    assert_eq!(p.stats.lights_left_out, 44);
    assert_eq!(p.warnings.len(), 1);
    assert!(p.warnings[0].contains("village"), "{}", p.warnings[0]);
    assert!(prepare(&mut scene).warnings.is_empty(), "once per area");
}

fn decal(at: Vec3) -> Decal {
    Decal {
        position: at,
        rotation: Quat::IDENTITY,
        size: Vec3::splat(0.5),
    }
}

/// Spots in view, farther with each index.
fn spot(i: usize) -> Vec3 {
    ahead(10.0 + i as f32 * 0.1)
}

// req: ENG-REN-046
#[test]
fn the_decal_limit_removes_early_run_time_decals_then_leaves_out_far_placed_ones() {
    let mut scene = Scene::new();
    for i in 0..500 {
        scene.add_decal(decal(spot(i)));
    }
    let runtime: Vec<_> = (0..12)
        .map(|i| scene.spawn_decal(decal(spot(i)), 10.0))
        .collect();
    let p = prepare(&mut scene);
    assert_eq!(p.decals.len(), 512);
    assert!(p.warnings.is_empty());
    let late = scene.spawn_decal(decal(spot(3)), 10.0);
    let p = prepare(&mut scene);
    assert_eq!(p.decals.len(), 512);
    assert_eq!(p.stats.decals_removed, 1);
    assert!(
        !scene.has_decal(runtime[0]),
        "the earliest run-time decal is removed"
    );
    assert!(runtime[1..].iter().all(|&h| scene.has_decal(h)) && scene.has_decal(late));

    let mut scene = Scene::new();
    let placed: Vec<_> = (0..520).map(|i| scene.add_decal(decal(spot(i)))).collect();
    let p = prepare(&mut scene);
    assert_eq!(p.decals.len(), 512);
    assert_eq!(p.stats.decals_left_out, 8);
    assert!(placed[512..].iter().all(|h| !p.decals.contains(h)));
    assert_eq!(p.warnings.len(), 1);
    assert!(
        prepare(&mut scene).warnings.is_empty(),
        "one warning while it lasts"
    );
}

fn volume(at: Vec3) -> InteriorVolume {
    InteriorVolume {
        position: at,
        rotation: Quat::IDENTITY,
        size: Vec3::splat(1.0),
        ambient_color: Vec3::ONE,
        ambient_intensity: 1.0,
        exposure_bias: 0.0,
        directional_off: false,
    }
}

// req: ENG-REN-074
#[test]
fn beyond_64_volumes_in_view_the_farthest_are_left_out() {
    let mut scene = Scene::new();
    let volumes: Vec<_> = (0..70).map(|i| scene.add_volume(volume(spot(i)))).collect();
    let p = prepare(&mut scene);
    let mut got = p.volumes.clone();
    got.sort();
    assert_eq!(got, volumes[..64]);
    assert_eq!(p.stats.volumes_left_out, 6);
    assert_eq!(p.warnings.len(), 1);
}

// Main-view part of ENG-REN-078; tagged once shadow cascades exist.
#[test]
fn beyond_256_skinned_instances_the_farthest_are_drawn_in_their_bind_pose() {
    let mut scene = Scene::new();
    let mesh = cube(&mut scene, 1.0, 1);
    let mut far = Vec::new();
    for i in 0..260 {
        let mut desc = instance(mesh, spot(i));
        desc.skinned = true;
        let h = scene.add_instance(desc);
        if i >= 256 {
            far.push(h);
        }
    }
    let p = prepare(&mut scene);
    assert_eq!(p.main.len(), 260);
    let mut bind: Vec<_> = p
        .main
        .iter()
        .filter(|d| d.bind_pose)
        .map(|d| d.instance)
        .collect();
    bind.sort();
    assert_eq!(bind, far);
    assert_eq!(p.stats.bind_pose, 4);
    assert_eq!(p.warnings.len(), 1);
}

// req: ENG-REN-075
#[test]
fn particle_batches_submitted_last_are_dropped_beyond_the_limit() {
    let mut scene = Scene::new();
    let p = Particle {
        position: Vec3::ZERO,
        size: 0.1,
        color: Vec4::ONE,
    };
    let drawn: Vec<bool> = (0..7)
        .map(|_| {
            scene.submit_particles(ParticleBatch {
                particles: vec![p; 10_000],
            })
        })
        .collect();
    assert_eq!(drawn, [true, true, true, true, true, true, false]);
    let out = prepare(&mut scene);
    assert_eq!(out.particles.len(), 6);
    assert_eq!(out.stats.particle_batches_dropped, 1);
    assert_eq!(out.warnings.len(), 1);
}

// req: ENG-REN-079
#[test]
fn ribbon_batches_submitted_last_are_dropped_beyond_the_limit() {
    let mut scene = Scene::new();
    let p = RibbonPoint {
        position: Vec3::ZERO,
        width: 0.1,
        color: Vec4::ONE,
    };
    for _ in 0..9 {
        scene.submit_ribbons(RibbonBatch {
            strips: vec![vec![p; 500], vec![p; 500]],
        });
    }
    let out = prepare(&mut scene);
    assert_eq!(out.ribbons.len(), 8);
    assert_eq!(out.stats.ribbon_batches_dropped, 1);
    assert_eq!(out.warnings.len(), 1);
    assert!(
        prepare(&mut scene).ribbons.is_empty(),
        "per-frame inputs last one frame"
    );
}

fn preview(mesh: MeshHandle, instances: usize, size: u32) -> PreviewView {
    PreviewView {
        camera: Camera::default(),
        light: PreviewLight {
            direction: Vec3::NEG_Y,
            color: Vec3::ONE,
            ambient: Vec3::splat(0.1),
        },
        instances: (0..instances)
            .map(|i| PreviewInstance {
                mesh,
                transform: Affine3A::from_translation(Vec3::X * i as f32),
            })
            .collect(),
        size: [size, size],
    }
}

// req: ENG-REN-049
#[test]
fn preview_views_beyond_four_are_refused_and_oversized_ones_trimmed() {
    let mut scene = Scene::new();
    let mesh = cube(&mut scene, 1.0, 1);
    let results: Vec<_> = (0..5)
        .map(|_| scene.request_preview(preview(mesh, 1, 256)))
        .collect();
    assert_eq!(results, [Ok(0), Ok(1), Ok(2), Ok(3), Err(PreviewRefused)]);
    let p = prepare(&mut scene);
    assert_eq!(p.previews.len(), 4);
    assert_eq!(p.warnings.len(), 1);

    let many = preview(mesh, 40, 256);
    let first = many.instances[..32].to_vec();
    scene.request_preview(many).unwrap();
    let p = prepare(&mut scene);
    assert_eq!(p.previews[0].instances, first);
    assert_eq!(p.warnings.len(), 1);

    scene.request_preview(preview(mesh, 1, 1024)).unwrap();
    let p = prepare(&mut scene);
    assert_eq!(p.previews[0].size, [512, 512]);
    assert_eq!(p.warnings.len(), 1);
}
