use std::sync::Arc;
use std::sync::atomic::Ordering;

use mudwright_core::math::{Quat, Vec3};

use super::*;
use crate::scene::{Decal, InteriorVolume, LightShape, LocalLight};
use crate::settings::GraphicsSettings;
use crate::testing::{assert_no_gpu_errors, gpu};

const ASPECT: f32 = 16.0 / 9.0;

/// One cluster's assignment as the GPU wrote it.
#[derive(Debug, Default)]
struct Assigned {
    lights: Vec<u32>,
    decals: Vec<u32>,
    volumes: Vec<u32>,
}

fn linear(c: ClusterId) -> usize {
    (c[0] + CLUSTER_TILES_X * (c[1] + CLUSTER_TILES_Y * c[2])) as usize
}

fn read(gpu: &Gpu, buffer: &wgpu::Buffer) -> Vec<u8> {
    buffer.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    gpu.device()
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    let bytes = buffer.get_mapped_range(..).unwrap().to_vec();
    buffer.unmap();
    bytes
}

/// Prepares the scene, runs the assignment for one frame, and returns the prepared frame, every
/// cluster's assignment, and the overflows the pass read back.
fn assign(scene: &mut Scene) -> (Prepared, Vec<Assigned>, Vec<ClusterOverflow>) {
    let prepared = scene.prepare(ASPECT, &GraphicsSettings::default());
    let inputs = ClusterInputs::gather(scene, &prepared, ASPECT);
    let mut gpu = gpu();
    let mut pass = ClusterPass::new(&mut gpu, true);
    let staging = |gpu: &mut Gpu, size: u64| {
        gpu.create_buffer(&wgpu::BufferDescriptor {
            label: Some("test staging"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    };
    let headers = staging(&mut gpu, pass.headers.buffer.size());
    let indices = staging(&mut gpu, pass.indices.buffer.size());

    gpu.begin_frame();
    let mut encoder = gpu
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    pass.record(&gpu, &mut encoder, &inputs);
    encoder.copy_buffer_to_buffer(&pass.headers.buffer, 0, &headers.buffer, 0, None);
    encoder.copy_buffer_to_buffer(&pass.indices.buffer, 0, &indices.buffer, 0, None);
    gpu.submit_frame([encoder.finish()]);
    gpu.wait_idle();
    pass.collect();
    assert!(
        pass.readbacks
            .iter()
            .all(|r| r.state.load(Ordering::Acquire) == IDLE)
    );

    let h = read(&gpu, &headers.buffer);
    let ix = read(&gpu, &indices.buffer);
    let assigned = (0..CLUSTERS)
        .map(|n| {
            let count = |k: usize| read_u32(&h, n * HEADER_BYTES as usize + 4 * k) as usize;
            let list = |at: usize, k: usize| {
                (0..count(k))
                    .map(|s| read_u32(&ix, (n * STRIDE + at + s) * 4))
                    .collect()
            };
            Assigned {
                lights: list(0, 0),
                decals: list(MAX_LIGHTS_PER_CLUSTER, 1),
                volumes: list(MAX_LIGHTS_PER_CLUSTER + MAX_DECALS_PER_CLUSTER, 2),
            }
        })
        .collect();
    let overflow = pass.overflow().to_vec();
    gpu.release_buffer(headers);
    gpu.release_buffer(indices);
    pass.release(&mut gpu);
    // Releases wait for the frame being recorded, so one more frame frees them.
    gpu.submit_frame([]);
    gpu.wait_idle();
    assert_eq!(gpu.memory().total(), 0);
    assert_no_gpu_errors(&gpu);
    (prepared, assigned, overflow)
}

/// A camera away from the origin and turned, so the tests cover the view transform.
fn camera() -> Camera {
    Camera {
        position: Vec3::new(3.0, 1.5, -2.0),
        rotation: Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.1),
        ..Camera::default()
    }
}

/// The world position of a point in the camera's view space.
fn world(camera: &Camera, view: Vec3) -> Vec3 {
    camera.position + camera.rotation * view
}

/// The `n`-th of a set of directions spread over the sphere.
fn direction(n: usize) -> Vec3 {
    let y = 1.0 - 2.0 * (n as f32 + 0.5) / 97.0;
    let r = (1.0 - y * y).sqrt();
    let a = n as f32 * 2.399_963;
    Vec3::new(r * a.cos(), y, r * a.sin())
}

fn light(position: Vec3, intensity: f32, range: f32) -> LocalLight {
    LocalLight {
        position,
        shape: LightShape::Point,
        color: Vec3::ONE,
        intensity,
        range,
        casts_shadows: false,
        area: Arc::from("test area"),
    }
}

/// The handles of the `n` boxes nearest the center: those numbered below `n`.
fn nearest<K>(
    list: &[(mudwright_core::Handle<K>, usize)],
    n: usize,
) -> Vec<mudwright_core::Handle<K>> {
    list.iter().filter(|x| x.1 < n).map(|x| x.0).collect()
}

/// The positions in `prepared`'s list of handles, which the cluster indices point into.
fn positions<K>(
    list: &[mudwright_core::Handle<K>],
    handles: &[mudwright_core::Handle<K>],
) -> Vec<u32> {
    handles
        .iter()
        .map(|h| list.iter().position(|x| x == h).unwrap() as u32)
        .collect()
}

fn sorted(mut v: Vec<u32>) -> Vec<u32> {
    v.sort_unstable();
    v
}

#[test]
fn grid_covers_the_view_from_near_to_far() {
    let grid = ClusterGrid::new(&Camera::default(), ASPECT);
    assert_eq!(grid.slice_depth(0), 0.1);
    assert!((grid.slice_depth(CLUSTER_SLICES) - 5_000.0).abs() < 0.1);
    for n in 0..CLUSTERS {
        let c = from_linear(n);
        assert_eq!(linear(c), n);
        let center = grid.center(c);
        assert_eq!(grid.cluster_of(center), Some(c), "cluster {c:?}");
        let (lo, hi) = grid.bounds(c);
        assert!(lo.cmple(center).all() && center.cmple(hi).all());
    }
    assert_eq!(grid.cluster_of(Vec3::new(0.0, 0.0, 1.0)), None);
    assert_eq!(grid.cluster_of(Vec3::new(0.0, 0.0, -6_000.0)), None);
}

// req: ENG-REN-045
#[test]
#[ignore = "device: GPU"]
fn a_cluster_keeps_the_64_lights_of_highest_reach_at_its_center() {
    let mut scene = Scene::new();
    scene.camera = camera();
    let grid = ClusterGrid::new(&scene.camera, ASPECT);
    let c = [8, 4, 12];
    let center = grid.center(c);
    // 80 lights 0.55 to 1.6 m from the cluster's center, with intensities that don't follow
    // their distances, so the reach order is neither the distance nor the intensity order.
    let mut lights = Vec::new();
    for i in 0..80 {
        let view = center + direction(i) * (0.55 + 0.013 * i as f32);
        let intensity = 40.0 + 9.0 * ((i * 7) % 13) as f32;
        let h = scene.add_light(light(world(&scene.camera, view), intensity, 3.0));
        lights.push((h, intensity / view.distance_squared(center)));
    }
    let mut ranked = lights.clone();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    assert!(
        ranked[63].1 / ranked[64].1 > 1.001,
        "the test's 64th and 65th lights are too close in reach"
    );

    let (prepared, assigned, overflow) = assign(&mut scene);
    let expected: Vec<_> = ranked[..64].iter().map(|l| l.0).collect();
    assert_eq!(
        sorted(assigned[linear(c)].lights.clone()),
        sorted(positions(&prepared.lights, &expected))
    );
    let o = overflow.iter().find(|o| o.cluster == c).unwrap();
    assert_eq!(
        *o,
        ClusterOverflow {
            cluster: c,
            lights: 16,
            decals: 0,
            volumes: 0
        }
    );
}

// req: ENG-REN-084
#[test]
#[ignore = "device: GPU"]
fn a_cluster_applies_the_16_decals_and_4_volumes_nearest_its_center() {
    let mut scene = Scene::new();
    scene.camera = camera();
    let grid = ClusterGrid::new(&scene.camera, ASPECT);
    let c = [5, 6, 10];
    let center = grid.center(c);
    let cam = scene.camera;
    let rotation = |i: usize| cam.rotation * Quat::from_rotation_y(0.3 * i as f32);
    // Visit the boxes out of distance order, so the kept ones aren't the first added.
    let mut decals = Vec::new();
    for i in (0..20).map(|n| (n * 7) % 20) {
        let view = center + direction(i) * (0.1 + 0.05 * i as f32);
        let h = scene.add_decal(Decal {
            position: world(&cam, view),
            rotation: rotation(i),
            size: Vec3::splat(2.0),
            ..Decal::default()
        });
        decals.push((h, i));
    }
    let mut volumes = Vec::new();
    for i in [3, 0, 5, 1, 4, 2] {
        let view = center + direction(i + 40) * (0.2 + 0.1 * i as f32);
        let h = scene.add_volume(InteriorVolume {
            position: world(&cam, view),
            rotation: rotation(i),
            size: Vec3::splat(3.0),
            ambient_color: Vec3::ONE,
            ambient_intensity: 1.0,
            exposure_bias: 0.0,
            directional_off: false,
            entry: "place".into(),
            index: u32::try_from(i).unwrap(),
        });
        volumes.push((h, i));
    }

    let (prepared, assigned, overflow) = assign(&mut scene);
    let a = &assigned[linear(c)];
    assert_eq!(
        sorted(a.decals.clone()),
        sorted(positions(&prepared.decals, &nearest(&decals, 16)))
    );
    assert_eq!(
        sorted(a.volumes.clone()),
        sorted(positions(&prepared.volumes, &nearest(&volumes, 4)))
    );
    let o = overflow.iter().find(|o| o.cluster == c).unwrap();
    assert_eq!(
        *o,
        ClusterOverflow {
            cluster: c,
            lights: 0,
            decals: 4,
            volumes: 2
        }
    );
}

/// ENG-REN-002's assignment half: every light in view whose range reaches a cluster is in its
/// list, up to 64. Untagged until the shading pass compares against a reference render.
#[test]
#[ignore = "device: GPU"]
fn every_light_reaching_a_cluster_is_assigned_to_it() {
    let mut scene = Scene::new();
    scene.camera = camera();
    let grid = ClusterGrid::new(&scene.camera, ASPECT);
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % 10_001) as f32 / 10_000.0
    };
    let mut views = Vec::new();
    for _ in 0..256 {
        let z = 2.0 + 58.0 * next();
        let view = Vec3::new(
            (next() * 2.0 - 1.0) * z * 0.9,
            (next() * 2.0 - 1.0) * z * 0.5,
            -z,
        );
        let range = 2.0 + 6.0 * next();
        let h = scene.add_light(light(world(&scene.camera, view), 100.0, range));
        views.push((h, view, range));
    }

    let (prepared, assigned, overflow) = assign(&mut scene);
    assert_eq!(prepared.lights.len(), 256);
    let mut checked = 0;
    for (n, a) in assigned.iter().enumerate() {
        let (lo, hi) = grid.bounds(from_linear(n));
        let d2 = |p: Vec3| (lo - p).max(p - hi).max(Vec3::ZERO).length_squared();
        // Lights within 0.1 % of touching the cluster may go either way in float precision.
        let mut required = Vec::new();
        let mut allowed = Vec::new();
        for (h, view, range) in &views {
            let i = positions(&prepared.lights, &[*h])[0];
            let (d, r) = (d2(*view), range * range);
            if d < r * 0.999 {
                required.push(i);
            }
            if d <= r * 1.001 {
                allowed.push(i);
            }
        }
        let over = overflow
            .iter()
            .find(|o| o.cluster == from_linear(n))
            .map_or(0, |o| o.lights) as usize;
        assert_eq!(a.lights.len(), (a.lights.len() + over).min(64));
        if allowed.len() <= MAX_LIGHTS_PER_CLUSTER {
            assert_eq!(over, 0);
            assert!(required.iter().all(|i| a.lights.contains(i)), "cluster {n}");
            assert!(a.lights.iter().all(|i| allowed.contains(i)), "cluster {n}");
            checked += usize::from(!required.is_empty());
        } else {
            assert!(a.lights.iter().all(|i| allowed.contains(i)));
            assert!(a.lights.len() + over >= required.len());
        }
    }
    assert!(checked > 100, "only {checked} clusters had lights");
}
