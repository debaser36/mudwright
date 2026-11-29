use std::sync::Arc;

use mudwright_core::math::{Affine3A, Mat4, Quat, Vec3, Vec4};

use super::*;
use crate::frame::{
    MAX_PREVIEW_INSTANCES, MAX_PREVIEW_VIEWS, Particle, PreviewInstance, PreviewLight, RibbonPoint,
};
use crate::scene::{
    Decal, DecalState, InteriorVolume, LightShape, LocalLight, MeshInfo, MeshInstance,
};
use crate::sky::TimeOfDay;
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
        parts: 1,
        uv_density: 1.0,
    })
}

fn instance(mesh: MeshHandle, at: Vec3) -> MeshInstance {
    MeshInstance {
        mesh,
        transform: Affine3A::from_translation(at),
        max_draw_distance: None,
        casts_shadows: true,
        skinned: false,
        wears: None,
        hidden: Arc::from([]),
        materials: Arc::from([]),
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
    let mut desc = scene.instance(h).unwrap().clone();
    let mut d = 1.0;
    loop {
        desc.transform = Affine3A::from_translation(ahead(d));
        scene.update_instance(h, desc.clone());
        if !drawn(scene, settings) {
            return d;
        }
        d += 0.01;
    }
}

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

// req: ENG-REN-055
#[test]
fn no_pass_draws_beyond_the_scaled_maximum_draw_distance() {
    let mut scene = noon();
    let mesh = cube(&mut scene, 1.0, 1);
    let mut desc = instance(mesh, Vec3::ZERO);
    desc.max_draw_distance = Some(50.0);
    let h = scene.add_instance(desc.clone());
    for (scale, max) in [(100, 50.0), (60, 30.0)] {
        let settings = GraphicsSettings {
            draw_distance: scale,
            ..GraphicsSettings::default()
        };
        for (d, expected) in [(max - 1.0, 1), (max + 1.0, 0)] {
            desc.transform = Affine3A::from_translation(ahead(d));
            scene.update_instance(h, desc.clone());
            let torch = scene.add_light(torch(ahead(d) + Vec3::Y));
            let p = scene.prepare(ASPECT, &settings);
            let at = format!("scale {scale}, {d} m");
            assert_eq!(p.shadowed_lights.len(), 1, "{at}");
            assert_eq!(p.shadowed_lights[0].light, torch, "{at}");
            assert_eq!(p.stats.main_view_draws, expected, "{at}");
            assert_eq!(p.shadowed_lights[0].draws.len() as u32, expected, "{at}");
            let in_cascades: usize = p.cascades.iter().map(|c| c.draws.len()).sum();
            assert_eq!(in_cascades > 0, expected == 1, "{at}");
            if expected == 0 {
                assert_eq!(p.stats.shadow_draws, 0, "{at}");
            }
            scene.remove_light(torch);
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
    let mut desc = scene.instance(h).unwrap().clone();
    let radius = 3f32.sqrt() * 0.5;
    let steps = ((to - from).abs() * 100.0) as u32;
    let mut level = None;
    let mut switches = Vec::new();
    for i in 0..=steps {
        let d = from + (to - from) * i as f32 / steps as f32;
        desc.transform = Affine3A::from_translation(ahead(d));
        scene.update_instance(h, desc.clone());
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
    let h = scene.add_instance(desc.clone());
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
    let h = scene.add_instance(desc.clone());
    let radius = 3f32.sqrt() * 0.5;
    let half = (scene.camera.fov_y * 0.5).tan();
    for threshold in LOD_THRESHOLDS {
        let d = radius / (threshold * half);
        desc.transform = Affine3A::from_translation(ahead(d));
        scene.update_instance(h, desc.clone());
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
        ..Decal::default()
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

// req: ENG-REN-036
#[test]
fn a_spawned_decal_is_visible_at_once_and_gone_after_its_fade_time() {
    let mut scene = Scene::new();
    let placed = scene.add_decal(decal(ahead(5.0)));
    scene.simulated_seconds = 0.25;
    let hit = scene.spawn_decal(decal(ahead(5.0)), 10.0);
    let fade = |scene: &Scene| scene.decals.get(hit).map(DecalState::fade);

    let p = prepare(&mut scene);
    assert!(p.decals.contains(&hit), "drawn in the frame it is spawned");
    assert_eq!(fade(&scene), Some(1.0), "at full opacity");
    // 10 s in frames of 0.25 s: drawn and fading until the last.
    for frame in 1..40 {
        let p = prepare(&mut scene);
        assert!(p.decals.contains(&hit), "frame {frame}");
        let expected = 1.0 - frame as f32 * 0.025;
        let got = fade(&scene).unwrap();
        assert!(
            (got - expected).abs() < 1e-4,
            "frame {frame}: {got} against {expected}"
        );
    }
    let p = prepare(&mut scene);
    assert!(
        !p.decals.contains(&hit) && !scene.has_decal(hit),
        "gone after 10 s"
    );
    assert!(p.decals.contains(&placed), "placed decals don't fade");

    // Without simulated time, as while paused, it holds.
    let held = scene.spawn_decal(decal(ahead(5.0)), 10.0);
    scene.simulated_seconds = 0.0;
    for _ in 0..100 {
        prepare(&mut scene);
    }
    assert_eq!(scene.decals.get(held).map(DecalState::fade), Some(1.0));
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
        entry: Arc::from("place"),
        index: 0,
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

// req: ENG-REN-078
#[test]
fn beyond_256_skinned_instances_the_farthest_are_drawn_in_their_bind_pose() {
    let mut scene = Scene::new();
    let mesh = cube(&mut scene, 1.0, 1);
    let mut far = Vec::new();
    for i in 0..260 {
        let mut desc = instance(mesh, spot(i));
        desc.skinned = true;
        let h = scene.add_instance(desc.clone());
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
                material: None,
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
            material: None,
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
            .map(|i| {
                PreviewInstance::new(
                    mesh,
                    Affine3A::from_translation(Vec3::X * i as f32),
                    Arc::from([]),
                )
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

/// A scene at in-game noon, when the sun is the directional light.
fn noon() -> Scene {
    let mut scene = Scene::new();
    scene.time = TimeOfDay {
        day: 0,
        fraction: 0.5,
    };
    scene
}

/// A shadow-casting torch with a 5 m range.
fn torch(at: Vec3) -> LocalLight {
    LocalLight {
        casts_shadows: true,
        ..light(at, 100.0, "dungeon")
    }
}

fn skinned(mesh: MeshHandle, at: Vec3) -> MeshInstance {
    MeshInstance {
        skinned: true,
        ..instance(mesh, at)
    }
}

/// The instances drawn in their bind pose in a list of draws, sorted.
fn in_bind_pose(draws: &[Draw]) -> Vec<InstanceHandle> {
    let mut v: Vec<_> = draws
        .iter()
        .filter(|d| d.bind_pose)
        .map(|d| d.instance)
        .collect();
    v.sort();
    v.dedup();
    v
}

// req: ENG-REN-078
#[test]
fn the_skinned_limit_counts_shadow_casters_behind_the_camera() {
    let mut scene = noon();
    let mesh = cube(&mut scene, 1.0, 1);
    for i in 0..250 {
        scene.add_instance(skinned(mesh, spot(i)));
    }
    let mut behind = Vec::new();
    for i in 0..10u8 {
        let at = Vec3::new(0.0, 0.0, 40.0 + f32::from(i));
        behind.push(scene.add_instance(skinned(mesh, at)));
    }
    let p = prepare(&mut scene);
    assert_eq!(p.main.len(), 250);
    assert!(
        in_bind_pose(&p.main).is_empty(),
        "the farthest are behind the camera"
    );
    let far = behind[6..].to_vec();
    let cast: Vec<Draw> = p.cascades.iter().flat_map(|c| c.draws.clone()).collect();
    for &h in &behind {
        assert!(
            cast.iter().any(|d| d.instance == h),
            "behind, inside a cascade"
        );
    }
    assert_eq!(in_bind_pose(&cast), far);
    assert_eq!(p.stats.bind_pose, 4);
    assert_eq!(p.warnings.len(), 1);
}

// req: ENG-REN-076
#[test]
fn hidden_parts_are_drawn_in_no_pass() {
    let mut scene = noon();
    let body = scene.add_mesh(MeshInfo {
        bounds: Sphere {
            center: Vec3::ZERO,
            radius: 1.0,
        },
        levels: 1,
        parts: 3,
        uv_density: 1.0,
    });
    const FOREARM: u16 = 1;
    let mut desc = instance(body, ahead(5.0));
    desc.hidden = Arc::from([FOREARM]);
    let h = scene.add_instance(desc);
    let other = scene.add_instance(instance(body, ahead(5.0) + Vec3::X * 2.0));
    scene.add_light(torch(ahead(5.0) + Vec3::Y * 2.0));
    let p = prepare(&mut scene);
    let parts = |draws: &[Draw], of: InstanceHandle| {
        let mut v: Vec<u16> = draws
            .iter()
            .filter(|d| d.instance == of)
            .map(|d| d.part)
            .collect();
        v.sort_unstable();
        v
    };
    let mut passes = vec![p.main.clone()];
    passes.extend(p.cascades.iter().map(|c| c.draws.clone()));
    passes.extend(p.shadowed_lights.iter().map(|l| l.draws.clone()));
    assert_eq!(passes.len(), 6, "main, 4 cascades, 1 shadowed light");
    let mut shadow_passes_with_it = 0;
    for draws in &passes {
        let mine = parts(draws, h);
        assert!(!mine.contains(&FOREARM), "{mine:?}");
        if !mine.is_empty() {
            assert_eq!(mine, [0, 2]);
            assert_eq!(parts(draws, other), [0, 1, 2]);
            shadow_passes_with_it += 1;
        }
    }
    assert!(shadow_passes_with_it >= 3, "main, a cascade, and the torch");
}

// req: ENG-REN-005
#[test]
fn the_n_nearest_marked_lights_in_view_cast_shadows() {
    let mut scene = Scene::new();
    let mesh = cube(&mut scene, 1.0, 1);
    scene.add_instance(instance(mesh, ahead(9.0)));
    // 6 marked torches at 4, 6, ..., 14 m; one unmarked light nearer than all of them.
    let torches: Vec<_> = (0..6u8)
        .map(|i| scene.add_light(torch(ahead(4.0 + 2.0 * f32::from(i)))))
        .collect();
    scene.add_light(light(ahead(2.0), 100.0, "dungeon"));
    let shadowed = |scene: &mut Scene, n: u8| {
        let s = GraphicsSettings {
            shadowed_local_lights: n,
            ..GraphicsSettings::default()
        };
        let p = scene.prepare(ASPECT, &s);
        for l in &p.shadowed_lights {
            assert!(
                !l.draws.is_empty(),
                "the occluder is in every torch's range"
            );
        }
        let mut v: Vec<_> = p.shadowed_lights.iter().map(|l| l.light).collect();
        v.sort();
        v
    };
    for n in [4u8, 2, 0] {
        assert_eq!(
            shadowed(&mut scene, n),
            torches[..usize::from(n)],
            "N = {n}"
        );
    }
    assert_eq!(shadowed(&mut scene, 4), torches[..4]);
    // Facing the other way from 18 m, the far 4 are nearest, each by more than 10 %.
    scene.camera.position = ahead(18.0);
    scene.camera.rotation = Quat::from_rotation_y(std::f32::consts::PI);
    assert_eq!(shadowed(&mut scene, 4), torches[2..], "within one frame");
}

// req: ENG-REN-005
#[test]
fn a_shadowed_light_keeps_its_shadow_until_another_is_10_percent_nearer() {
    let one = GraphicsSettings {
        shadowed_local_lights: 1,
        ..GraphicsSettings::default()
    };
    let first = |scene: &mut Scene| scene.prepare(ASPECT, &one).shadowed_lights[0].light;
    // Without a light that cast shadows before, the nearest wins.
    let mut scene = Scene::new();
    scene.add_light(torch(ahead(5.0)));
    let c = scene.add_light(torch(ahead(4.6)));
    assert_eq!(first(&mut scene), c);

    let mut scene = Scene::new();
    let b = scene.add_light(torch(ahead(5.0)));
    assert_eq!(first(&mut scene), b);
    let c = scene.add_light(torch(ahead(4.6)));
    assert_eq!(first(&mut scene), b, "8 % nearer");
    assert_eq!(first(&mut scene), b, "and in the next frame");
    scene.remove_light(c);
    let c = scene.add_light(torch(ahead(4.4)));
    assert_eq!(first(&mut scene), c, "12 % nearer");
}

// req: ENG-REN-004, ENG-REN-041
#[test]
fn a_caster_behind_the_camera_casts_into_a_cascade_like_one_in_front() {
    let mut scene = noon();
    let tree = cube(&mut scene, 2.0, 1);
    let behind = scene.add_instance(instance(tree, Vec3::new(0.0, 0.0, 20.0)));
    let front = scene.add_instance(instance(tree, ahead(20.0)));
    let mut far = instance(tree, Vec3::new(0.0, 0.0, 40.0));
    far.max_draw_distance = Some(30.0);
    let far = scene.add_instance(far);
    let p = prepare(&mut scene);
    assert_eq!(p.cascades.len(), 4);
    assert!(p.sky.light.is_some());
    assert_eq!(
        p.main.iter().map(|d| d.instance).collect::<Vec<_>>(),
        [front]
    );
    let cascades_of = |h: InstanceHandle| -> Vec<usize> {
        p.cascades
            .iter()
            .enumerate()
            .filter(|(_, c)| c.draws.iter().any(|d| d.instance == h))
            .map(|(i, _)| i)
            .collect()
    };
    assert!(!cascades_of(behind).is_empty());
    assert!(
        cascades_of(front).contains(&3),
        "20 m lies in the 12-43 m slice"
    );
    assert!(cascades_of(far).is_empty(), "beyond its draw distance");
}

// req: ENG-REN-078
#[test]
fn the_preview_views_posed_instances_count_first_against_the_skinned_limit() {
    let mut scene = Scene::new();
    let mesh = cube(&mut scene, 1.0, 1);
    let root = crate::mesh::Bone {
        name: "root".into(),
        parent: None,
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
        inverse_bind: Mat4::IDENTITY,
    };
    let pose = Arc::from([crate::skin::BonePose::bind(&root)]);
    let skeleton = crate::skin::Skeleton {
        mesh: "figure.glb".into(),
        bones: Arc::from([root]),
        sockets: Arc::from([]),
    };
    assert!(scene.set_skeleton(mesh, skeleton));
    let mut far = Vec::new();
    for i in 0..130 {
        let h = scene.add_instance(skinned(mesh, spot(i)));
        if i >= 128 {
            far.push(h);
        }
    }
    for _ in 0..MAX_PREVIEW_VIEWS {
        let mut view = preview(mesh, MAX_PREVIEW_INSTANCES, 64);
        for p in &mut view.instances {
            p.poses = Some(crate::skin::TickPoses {
                previous: Arc::clone(&pose),
                current: Arc::clone(&pose),
                teleported: false,
            });
        }
        scene.request_preview(view).unwrap();
    }
    let p = prepare(&mut scene);
    let skins = p.preview_skins.iter().flatten();
    assert_eq!(
        skins
            .filter(|s| matches!(s, PreviewSkin::Skinned { .. }))
            .count(),
        128
    );
    assert_eq!(
        in_bind_pose(&p.main),
        far,
        "the 2 farthest of the world's 130"
    );
    assert_eq!(p.stats.bind_pose, 2);
    assert_eq!(p.warnings.len(), 1, "{:?}", p.warnings);
}

// req: ENG-ANIM-051
#[test]
fn the_drawn_report_counts_shadow_maps_and_what_preview_views_show() {
    let mut scene = noon();
    let mesh = cube(&mut scene, 1.0, 1);
    let ahead_of = scene.add_instance(instance(mesh, ahead(10.0)));
    // Behind the camera: one casting into a cascade, one that casts nothing.
    let caster = scene.add_instance(instance(mesh, ahead(-10.0)));
    let unseen = scene.add_instance(MeshInstance {
        casts_shadows: false,
        ..instance(mesh, ahead(-10.0) + Vec3::X * 3.0)
    });
    let shown = scene.add_instance(MeshInstance {
        casts_shadows: false,
        ..instance(mesh, ahead(-10.0) + Vec3::X * 6.0)
    });
    let mut view = preview(mesh, 1, 128);
    view.instances[0].shows = Some(shown);
    scene.request_preview(view).unwrap();
    prepare(&mut scene);
    assert!(scene.was_drawn(ahead_of));
    assert!(scene.was_drawn(caster), "its shadow falls into view");
    assert!(!scene.was_drawn(unseen));
    assert!(scene.was_drawn(shown), "a preview view shows it");
    // The next frame shows no preview: only the views it draws count.
    prepare(&mut scene);
    assert!(!scene.was_drawn(shown));
    assert!(scene.was_drawn(caster));
}
