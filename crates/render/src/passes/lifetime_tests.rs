//! GPU resource lifetime, hot reload, and the placeholder mesh (ENG-REN, Render API: GPU
//! resource lifetime and hot reload; Asset kinds).

use std::sync::Arc;

use mudwright_core::math::{Affine3A, Vec3, Vec4};

use super::*;
use crate::gpu::FRAMES_IN_FLIGHT;
use crate::material::{Material, MaterialHandle};
use crate::mesh::{MeshData, PLACEHOLDER_SIDE, mesh_kind};
use crate::scene::{InstanceHandle, MeshHandle, MeshInstance, Scene};
use crate::testing::{assert_no_gpu_errors, gpu, read_rgba8, read_texels};
use crate::view::Camera;

const OUTPUT: (u32, u32) = (64, 64);

fn settings() -> GraphicsSettings {
    GraphicsSettings {
        render_scale: 100,
        ..GraphicsSettings::default()
    }
}

fn instance(mesh: MeshHandle, at: Vec3, materials: &[MaterialHandle]) -> MeshInstance {
    MeshInstance {
        mesh,
        transform: Affine3A::from_translation(at),
        max_draw_distance: None,
        casts_shadows: false,
        skinned: false,
        wears: None,
        hidden: Arc::from([]),
        materials: Arc::from(materials),
    }
}

/// Draws one frame of `scene` with the default camera, without the directional light.
fn frame(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene) -> FrameStats {
    let mut prepared = scene.prepare(1.0, &settings());
    prepared.sky.light = None;
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, OUTPUT, &settings(), 0)
}

fn add_mesh(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene, data: &MeshData) -> MeshHandle {
    let mesh = scene.add_mesh(data.info());
    passes.upload_mesh(gpu, mesh, data);
    mesh
}

/// The prepass depth, reversed, of a point at view distance `d` with the default camera.
fn depth_at(d: f32) -> f32 {
    let Camera { near, far, .. } = Camera::default();
    near * (far - d) / ((far - near) * d)
}

fn read_depth(gpu: &mut Gpu, passes: &Passes) -> Vec<f32> {
    let depth = passes.depth().unwrap().clone();
    read_texels(gpu, &depth, 4)
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect()
}

/// The pixels the prepass covered.
fn covered(gpu: &mut Gpu, passes: &Passes) -> usize {
    read_depth(gpu, passes).iter().filter(|&&d| d > 0.0).count()
}

/// The placeholder cube with every position scaled by `scale`.
fn scaled_cube(scale: f32) -> MeshData {
    let mut mesh = MeshData::placeholder();
    for v in &mut mesh.primitives[0].levels[0].vertices {
        v.position *= scale;
    }
    mesh.bounds_min *= scale;
    mesh.bounds_max *= scale;
    mesh
}

fn emissive(color: Vec3) -> Material {
    Material {
        base_color: Vec4::new(0.0, 0.0, 0.0, 1.0),
        emissive: color,
        ..Material::default()
    }
}

#[test]
fn the_placeholder_is_a_closed_half_meter_cube_facing_outward() {
    let mesh = MeshData::placeholder();
    assert_eq!(mesh.primitives.len(), 1);
    let level = &mesh.primitives[0].levels[0];
    assert_eq!(level.triangles(), 12);
    for v in &level.vertices {
        assert_eq!(v.position.abs().max_element(), PLACEHOLDER_SIDE / 2.0);
        assert_eq!(
            v.position.dot(v.normal),
            PLACEHOLDER_SIDE / 2.0,
            "on its face"
        );
    }
    for t in level.indices.chunks(3) {
        let [a, b, c] = [0, 1, 2].map(|i| level.vertices[t[i] as usize]);
        let winding = (b.position - a.position).cross(c.position - a.position);
        assert!(winding.dot(a.normal) > 0.0, "counterclockwise from outside");
    }
    assert!((mesh.info().bounds.radius - 0.25 * 3f32.sqrt()).abs() < 1e-6);
    assert_eq!(MeshData::decode(&mesh.encode()).unwrap(), mesh);
}

#[test]
fn an_updated_mesh_keeps_its_handle_and_instances_and_a_removed_one_goes_stale() {
    let mut scene = Scene::new();
    let mesh = scene.add_mesh(MeshData::placeholder().info());
    let inst = scene.add_instance(instance(mesh, Vec3::ZERO, &[]));
    assert!(scene.update_mesh(mesh, scaled_cube(2.0).info()));
    assert_eq!(scene.instance(inst).unwrap().mesh, mesh);
    assert!((scene.meshes.get(mesh).unwrap().bounds.radius - 3f32.sqrt() / 2.0).abs() < 1e-6);
    assert!(scene.remove_mesh(mesh));
    assert!(!scene.remove_mesh(mesh));
    assert!(!scene.update_mesh(mesh, MeshData::placeholder().info()));
    assert!(
        scene.prepare(1.0, &settings()).main.is_empty(),
        "no draw of a removed mesh"
    );
}

// Mesh part of ENG-REN-033; tagged once the texture and material kinds draw their placeholders.
#[test]
#[ignore = "device: GPU"]
fn a_mesh_that_fails_to_load_is_drawn_as_the_placeholder_cube() {
    let kind = mesh_kind();
    assert!(kind.placeholder);
    let load = kind.load.unwrap();
    assert!(load(0, vec![0xde, 0xad, 0xbe, 0xef]).is_err());

    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    let mut scene = Scene::new();
    let placeholder = add_mesh(&mut gpu, &mut passes, &mut scene, &MeshData::placeholder());
    // The cube's front face is 1.75 m in front of the camera.
    scene.add_instance(instance(placeholder, Vec3::new(0.0, 0.0, -2.0), &[]));
    let stats = frame(&mut gpu, &mut passes, &mut scene);
    assert_eq!(stats.image, OUTPUT);
    assert_eq!(passes.main_view_draws(), 1);

    let depths = read_depth(&mut gpu, &passes);
    let center = depths[32 * 64 + 32];
    assert!((center - depth_at(1.75)).abs() < 1e-5, "{center}");
    // The front face spans 0.25 / (1.75 tan 30°) of the half image: 15.8 of 64 pixels.
    let row = (0..64).filter(|&x| depths[32 * 64 + x] > 0.0).count();
    assert!((15..=17).contains(&row), "{row} pixels wide");
    assert_no_gpu_errors(&gpu);
}

// req: ENG-REN-062
#[test]
#[ignore = "device: GPU"]
fn a_hot_reloaded_mesh_or_material_is_drawn_in_its_new_version_from_the_next_frame() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    let mut scene = Scene::new();
    let mesh = add_mesh(&mut gpu, &mut passes, &mut scene, &MeshData::placeholder());
    let material = scene.add_material(emissive(Vec3::new(0.5, 0.0, 0.0)));
    let inst = scene.add_instance(instance(mesh, Vec3::new(0.0, 0.0, -2.0), &[material]));
    frame(&mut gpu, &mut passes, &mut scene);
    let small = covered(&mut gpu, &passes);
    let output = passes.output(0).unwrap().clone();
    let [r, g, _, _] = read_rgba8(&mut gpu, &output)[32 * 64 + 32];
    assert!(r > 100 && g < 20, "red before: {r}, {g}");

    // The mesh: the instance draws the new geometry in the next frame.
    let large_cube = scaled_cube(2.0);
    assert!(scene.update_mesh(mesh, large_cube.info()));
    passes.upload_mesh(&mut gpu, mesh, &large_cube);
    // The material: every instance using it draws the new version.
    assert!(scene.update_material(material, emissive(Vec3::new(0.0, 0.5, 0.0))));
    frame(&mut gpu, &mut passes, &mut scene);
    assert_eq!(
        gpu.pending_releases(),
        2,
        "the old buffers wait for their frame"
    );
    let large = covered(&mut gpu, &passes);
    assert!(large > 3 * small, "{small} pixels before, {large} after");
    let [r, g, _, _] = read_rgba8(&mut gpu, &output)[32 * 64 + 32];
    assert!(g > 100 && r < 20, "green after: {r}, {g}");
    assert_eq!(gpu.pending_releases(), 0);
    let kept = scene.instance(inst).unwrap();
    assert_eq!(
        (kept.mesh, kept.materials[0]),
        (mesh, material),
        "same instance and handles"
    );

    // Swapping back and forth frees every old version.
    let memory = gpu.memory();
    for i in 0..10 {
        let data = scaled_cube(if i % 2 == 0 { 1.0 } else { 2.0 });
        scene.update_mesh(mesh, data.info());
        passes.upload_mesh(&mut gpu, mesh, &data);
        frame(&mut gpu, &mut passes, &mut scene);
    }
    gpu.wait_idle();
    assert_eq!(gpu.memory(), memory);
    assert_no_gpu_errors(&gpu);
}

/// A test area: 3 meshes with 3 instances each, in front of the camera.
struct Area {
    meshes: Vec<MeshHandle>,
    instances: Vec<InstanceHandle>,
}

fn load_area(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene) -> Area {
    let mut area = Area {
        meshes: Vec::new(),
        instances: Vec::new(),
    };
    for m in 0..3 {
        let mesh = add_mesh(gpu, passes, scene, &scaled_cube(1.0 + m as f32 * 0.25));
        area.meshes.push(mesh);
        for i in 0..3 {
            let at = Vec3::new(i as f32 - 1.0, m as f32 - 1.0, -4.0);
            area.instances
                .push(scene.add_instance(instance(mesh, at, &[])));
        }
    }
    area
}

fn unload_area(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene, area: Area) {
    for h in area.instances {
        assert!(scene.remove_instance(h));
    }
    for h in area.meshes {
        assert!(scene.remove_mesh(h));
        passes.remove_mesh(gpu, h);
    }
}

// req: ENG-REN-061
#[test]
#[ignore = "device: GPU"]
fn unloading_an_area_every_frame_frees_nothing_the_gpu_still_reads() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    passes.slow_gpu(&mut gpu, 200_000);
    let mut scene = Scene::new();
    let mut area = load_area(&mut gpu, &mut passes, &mut scene);
    frame(&mut gpu, &mut passes, &mut scene);
    assert_eq!(passes.main_view_draws(), 9);
    gpu.wait_idle();
    let memory = gpu.memory();

    for _ in 0..600 {
        unload_area(&mut gpu, &mut passes, &mut scene, area);
        area = load_area(&mut gpu, &mut passes, &mut scene);
        frame(&mut gpu, &mut passes, &mut scene);
        assert_eq!(passes.main_view_draws(), 9);
    }
    assert_eq!(
        gpu.max_in_flight(),
        FRAMES_IN_FLIGHT,
        "the GPU stayed behind"
    );
    gpu.wait_idle();
    assert_eq!(gpu.pending_releases(), 0);
    assert_eq!(
        gpu.memory(),
        memory,
        "every unloaded area's buffers were freed"
    );
    assert_no_gpu_errors(&gpu);
}
