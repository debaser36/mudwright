use std::sync::Arc;

use mudwright_core::math::{Affine3A, Quat, Vec3};

use super::*;
use crate::scene::{LightShape, MeshInfo};
use crate::settings::GraphicsSettings;
use crate::sky::TimeOfDay;
use crate::{Prepared, Scene};

const ASPECT: f32 = 16.0 / 9.0;

fn cube(scene: &mut Scene) -> MeshHandle {
    scene.add_mesh(MeshInfo {
        bounds: Sphere {
            center: Vec3::ZERO,
            radius: 3f32.sqrt() * 0.5,
        },
        levels: 1,
        parts: 1,
    })
}

fn object(mesh: MeshHandle, at: Vec3) -> SceneryObject {
    SceneryObject {
        mesh,
        transform: Affine3A::from_translation(at),
        max_draw_distance: None,
        materials: Arc::from([]),
    }
}

fn prepare(scene: &mut Scene) -> Prepared {
    scene.prepare(
        ASPECT,
        &GraphicsSettings {
            shadowed_local_lights: 0,
            ..GraphicsSettings::default()
        },
    )
}

/// A 10 × 10 grid of positions, 2 m apart, from `z` meters on along +Z.
fn grid(z: f32) -> impl Iterator<Item = Vec3> {
    (0..100u8).map(move |i| {
        Vec3::new(
            f32::from(i % 10) * 2.0 - 9.0,
            0.0,
            z + f32::from(i / 10) * 2.0,
        )
    })
}

fn light(at: Vec3) -> LocalLight {
    LocalLight {
        position: at,
        shape: LightShape::Point,
        color: Vec3::ONE,
        intensity: 100.0,
        range: 10.0,
        casts_shadows: false,
        area: Arc::from("test area"),
    }
}

fn volume(at: Vec3) -> InteriorVolume {
    InteriorVolume {
        position: at,
        rotation: Quat::IDENTITY,
        size: Vec3::splat(4.0),
        ambient_color: Vec3::ONE,
        ambient_intensity: 1.0,
        exposure_bias: 0.0,
        directional_off: true,
        entry: Arc::from("test_place"),
        index: 0,
    }
}

// req: ENG-REN-012
#[test]
fn objects_and_scenery_behind_the_camera_get_no_main_view_draw() {
    let mut scene = Scene::new();
    scene.time = TimeOfDay {
        day: 0,
        fraction: 0.0,
    };
    let mesh = cube(&mut scene);
    // 100 objects behind the camera, which looks down -Z: 100 instances and 100 scenery items.
    for at in grid(5.0) {
        scene.add_instance(MeshInstance {
            mesh,
            transform: Affine3A::from_translation(at),
            max_draw_distance: None,
            casts_shadows: true,
            skinned: false,
            wears: None,
            hidden: Arc::from([]),
            materials: Arc::from([]),
        });
    }
    let items: Vec<_> = grid(30.0).map(|at| object(mesh, at)).collect();
    let spheres: Vec<_> = items
        .iter()
        .map(|o| Sphere {
            center: o.transform.translation.into(),
            radius: 1.0,
        })
        .collect();
    let clusters = split_clusters(&spheres)
        .into_iter()
        .map(|c| c.into_iter().map(|i| items[i as usize].clone()).collect())
        .collect();
    scene.add_scenery(SceneryBlock {
        clusters,
        ..SceneryBlock::default()
    });

    let p = prepare(&mut scene);
    assert_eq!(p.stats.main_view_draws, 0);
    assert!(p.shadowed_lights.is_empty());
    assert_eq!(
        p.stats.clusters_culled, 2,
        "both clusters lie behind the camera"
    );

    let front = scene.add_scenery(SceneryBlock {
        clusters: vec![vec![object(mesh, Vec3::new(0.0, 0.0, -10.0))]],
        ..SceneryBlock::default()
    });
    let p = prepare(&mut scene);
    assert_eq!(p.stats.main_view_draws, 1);
    assert_eq!(p.stats.clusters_culled, 2);
    assert!(scene.remove_scenery(front));
    assert_eq!(prepare(&mut scene).stats.main_view_draws, 0);
}

#[test]
fn a_cluster_in_view_culls_its_objects_one_by_one() {
    let mut scene = Scene::new();
    let mesh = cube(&mut scene);
    // One cluster reaching from in front of the camera to behind it.
    scene.add_scenery(SceneryBlock {
        clusters: vec![vec![
            object(mesh, Vec3::new(0.0, 0.0, -10.0)),
            object(mesh, Vec3::new(0.0, 0.0, 10.0)),
        ]],
        ..SceneryBlock::default()
    });
    let p = prepare(&mut scene);
    assert_eq!(p.stats.clusters_culled, 0);
    assert_eq!(p.stats.main_view_draws, 1);
}

#[test]
fn a_culled_cluster_still_casts_shadows() {
    let mut scene = Scene::new();
    scene.time = TimeOfDay {
        day: 0,
        fraction: 0.5,
    };
    let mesh = cube(&mut scene);
    // Just behind the camera, inside the first cascade's volume.
    scene.add_scenery(SceneryBlock {
        clusters: vec![vec![object(mesh, Vec3::new(0.0, 0.0, 2.0))]],
        ..SceneryBlock::default()
    });
    let p = prepare(&mut scene);
    assert_eq!(p.stats.clusters_culled, 1);
    assert_eq!(p.stats.main_view_draws, 0);
    assert!(p.stats.shadow_draws > 0, "a caster outside the view casts");
}

#[test]
fn a_cluster_with_an_unknown_mesh_is_never_culled_whole() {
    let mut scene = Scene::new();
    // A mesh registered with another scene only.
    let unknown = cube(&mut Scene::new());
    scene.add_scenery(SceneryBlock {
        clusters: vec![vec![object(unknown, Vec3::new(0.0, 0.0, 50.0))]],
        ..SceneryBlock::default()
    });
    assert_eq!(prepare(&mut scene).stats.clusters_culled, 0);
}

// Groundwork for ENG-REN-051: tagged once the decal pass draws the block's decal.
#[test]
fn a_blocks_lights_decals_and_volumes_come_and_go_with_it() {
    let mut scene = Scene::new();
    let at = Vec3::new(0.0, 0.0, -10.0);
    let block = scene.add_scenery(SceneryBlock {
        lights: vec![light(at)],
        decals: vec![Decal {
            position: at,
            rotation: Quat::IDENTITY,
            size: Vec3::ONE,
            ..Decal::default()
        }],
        volumes: vec![volume(at)],
        ..SceneryBlock::default()
    });
    let p = prepare(&mut scene);
    assert_eq!(
        (p.lights.len(), p.decals.len(), p.volumes.len()),
        (1, 1, 1),
        "all three take effect once the area has loaded"
    );
    assert!(scene.interior_at(at).ambient.length() > 0.0);

    assert!(scene.remove_scenery(block));
    assert!(!scene.has_scenery(block));
    assert!(!scene.remove_scenery(block), "the handle is stale");
    let p = prepare(&mut scene);
    assert_eq!((p.lights.len(), p.decals.len(), p.volumes.len()), (0, 0, 0));
    assert_eq!(scene.interior_at(at).ambient, Vec3::ZERO);
}

#[test]
fn scenery_instances_change_only_with_their_block() {
    let mut scene = Scene::new();
    let mesh = cube(&mut scene);
    let block = scene.add_scenery(SceneryBlock {
        clusters: vec![vec![object(mesh, Vec3::new(0.0, 0.0, -10.0))]],
        ..SceneryBlock::default()
    });
    let p = prepare(&mut scene);
    let h = p.main[0].instance;
    let desc = scene.instance(h).unwrap().clone();
    assert!(desc.casts_shadows, "scenery casts shadows");
    assert!(!scene.update_instance(h, desc));
    assert!(!scene.remove_instance(h));
    assert!(scene.remove_scenery(block));
    assert!(scene.instance(h).is_none());
}

#[test]
fn an_oversized_cluster_is_split_in_order() {
    let mut scene = Scene::new();
    let mesh = cube(&mut scene);
    let objects: Vec<_> = (0..150u8)
        .map(|i| object(mesh, Vec3::new(0.0, 0.0, -10.0 - f32::from(i))))
        .collect();
    scene.add_scenery(SceneryBlock {
        clusters: vec![objects],
        ..SceneryBlock::default()
    });
    assert_eq!(scene.clusters.iter().count(), 3);
}

#[test]
fn split_clusters_groups_near_objects_into_clusters_of_at_most_64() {
    // Two groups of 100 objects each, 1 km apart, in shuffled order.
    let mut spheres = Vec::new();
    for i in 0..200u32 {
        let group = if i % 2 == 0 { 0.0 } else { 1_000.0 };
        let k = (i * 37) % 100;
        spheres.push(Sphere {
            center: Vec3::new(group + (k % 10) as f32, 0.0, (k / 10) as f32),
            radius: 0.5,
        });
    }
    let clusters = split_clusters(&spheres);
    let mut seen: Vec<u32> = clusters.iter().flatten().copied().collect();
    seen.sort_unstable();
    assert_eq!(seen, (0..200).collect::<Vec<_>>(), "every object once");
    for c in &clusters {
        assert!(!c.is_empty() && c.len() <= MAX_CLUSTER_OBJECTS);
        let far = c.iter().filter(|&&i| i % 2 == 1).count();
        assert!(
            far == 0 || far == c.len(),
            "a cluster never spans both groups"
        );
    }
    assert_eq!(
        split_clusters(&spheres),
        clusters,
        "the same input, the same clusters"
    );
    assert!(split_clusters(&[]).is_empty());
}

#[test]
fn enclosing_sphere_contains_every_sphere() {
    let spheres = [
        Sphere {
            center: Vec3::new(0.0, 0.0, 0.0),
            radius: 1.0,
        },
        Sphere {
            center: Vec3::new(10.0, 0.0, 0.0),
            radius: 2.0,
        },
        Sphere {
            center: Vec3::new(5.0, 7.0, -3.0),
            radius: 0.5,
        },
        Sphere {
            center: Vec3::new(5.0, 1.0, 0.0),
            radius: 0.1,
        },
    ];
    let s = enclosing(&spheres);
    for t in spheres {
        assert!(t.center.distance(s.center) + t.radius <= s.radius + 1e-4);
    }
}
