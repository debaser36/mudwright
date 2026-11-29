//! Ground cover drawn: its pixels at a pose after the camera moves away and back.

use std::sync::Arc;

use mudwright_core::math::{Quat, Vec3, Vec4};
use mudwright_terrain::Terrain;
use mudwright_terrain::source::Cover;
use mudwright_terrain::testkit::shaped;

use super::tests::settings;
use crate::gpu::Gpu;
use crate::material::Material;
use crate::mesh::{Level, MeshData, MeshNode, Primitive, Vertex};
use crate::passes::Passes;
use crate::scene::Scene;
use crate::terrain::CoverMesh;
use crate::testing::{assert_no_gpu_errors, gpu, read_f16};

const OUTPUT: (u32, u32) = (320, 180);

/// A tuft: a closed box 0.1 m wide and 0.4 m tall standing on its origin, so it shows from
/// every side with back faces culled.
pub(crate) fn tuft() -> MeshData {
    let e = Vec3::new(0.05, 0.2, 0.05);
    let center = Vec3::new(0.0, e.y, 0.0);
    let (x, y, z) = (Vec3::X * e.x, Vec3::Y * e.y, Vec3::Z * e.z);
    // Each face's outward normal and two half-sides whose cross product is the normal, so its
    // corners wind counterclockwise seen from outside.
    let faces = [(y, z), (z, y), (z, x), (x, z), (x, y), (y, x)];
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for (u, v) in faces {
        let normal = u.cross(v).normalize();
        let c = center + normal * (normal.abs().dot(e));
        let first = vertices.len() as u32;
        for p in [c - u - v, c + u - v, c + u + v, c - u + v] {
            vertices.push(Vertex {
                position: p,
                normal,
                ..Vertex::default()
            });
        }
        indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
    }
    MeshData {
        nodes: vec![MeshNode {
            name: String::new(),
            parent: None,
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: 1.0,
        }],
        primitives: vec![Primitive {
            name: "tuft".into(),
            node: 0,
            skinned: false,
            material: None,
            levels: vec![Level { vertices, indices }],
        }],
        bounds_min: center - e,
        bounds_max: center + e,
        ..MeshData::default()
    }
}

/// A flat terrain of 256 × 256 cells at 1 m spacing centered on the origin, whose one layer
/// grows tufts of `density` per square meter within a 60 m cover distance.
pub(crate) fn tufted(density: f32) -> Terrain {
    let mut t = shaped(257, 1.0, |_, _| 0.0);
    t.layers[0].cover.push(Cover {
        mesh: "t/tuft".to_owned(),
        density,
        size: (0.8, 1.2),
        min_weight: 0.5,
    });
    t.cover_distance = 60.0;
    t
}

/// A scene of `terrain` whose ground cover draws tufts of an emissive green, which the
/// terrain's neutral gray never shows.
pub(crate) fn scene_with_tufts(gpu: &mut Gpu, passes: &mut Passes, terrain: Terrain) -> Scene {
    let mut scene = Scene::new();
    let data = tuft();
    let mesh = scene.add_mesh(data.info());
    passes.upload_mesh(gpu, mesh, &data);
    let green = scene.add_material(Material {
        base_color: Vec4::new(0.0, 0.0, 0.0, 1.0),
        emissive: Vec3::new(0.0, 50.0, 0.0),
        ..Material::default()
    });
    scene.terrain = Some(Arc::new(terrain));
    scene.terrain_cover = vec![Some(CoverMesh {
        mesh,
        materials: Arc::from([green]),
    })];
    scene
}

/// Draws a frame without the directional light and returns the 3D image's RGB values.
fn capture(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene) -> Vec<[f32; 3]> {
    let mut prepared = scene.prepare(OUTPUT.0 as f32 / OUTPUT.1 as f32, &settings());
    prepared.sky.light = None;
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, OUTPUT, &settings(), 0);
    let image = passes.image().unwrap().clone();
    read_f16(gpu, &image, 4)
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| [p[0], p[1], p[2]])
        .collect()
}

fn is_tuft(p: [f32; 3]) -> bool {
    p[1] > 1.0 && p[1] > 10.0 * p[0] && p[1] > 10.0 * p[2]
}

// req: ENG-TER-014
#[test]
#[ignore = "device: GPU"]
fn a_patch_of_grass_captured_again_after_the_camera_moves_500_m_away_and_back_is_identical() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let terrain = tufted(1.0);
    let ground = terrain.sample_height(128, 128).unwrap();
    let mut scene = scene_with_tufts(&mut gpu, &mut passes, terrain);
    scene.weather.wind_strength = 0.0;
    let pose = Vec3::new(0.3, ground + 1.7, 0.2);
    scene.camera.rotation = Quat::from_rotation_y(0.4) * Quat::from_rotation_x(-0.35);
    scene.camera.position = pose;
    let first = capture(&mut gpu, &mut passes, &mut scene);
    let tufts: Vec<usize> = (0..first.len()).filter(|&i| is_tuft(first[i])).collect();
    assert!(tufts.len() > 2_000, "{} pixels of grass", tufts.len());

    scene.camera.position = pose + Vec3::new(500.0, 0.0, 0.0);
    for _ in 0..3 {
        let away = capture(&mut gpu, &mut passes, &mut scene);
        assert!(!away.iter().any(|&p| is_tuft(p)), "no grass 500 m away");
    }
    scene.camera.position = pose;
    let back = capture(&mut gpu, &mut passes, &mut scene);
    assert_eq!(
        back.iter().filter(|&&p| is_tuft(p)).count(),
        tufts.len(),
        "the same pixels show grass"
    );
    for &i in &tufts {
        assert_eq!(first[i], back[i], "pixel {i}");
    }
    assert_no_gpu_errors(&gpu);
}
