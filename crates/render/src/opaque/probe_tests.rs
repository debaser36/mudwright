use std::sync::Arc;

use mudwright_core::math::{Affine3A, Quat, Vec3, Vec4};

use super::reflection_tests::{OUTPUT, chrome_scene, draw, hit, pixel_ray, reflected_luminance};
use super::tests::{point, quad};
use crate::gpu::Gpu;
use crate::material::{Material, MaterialHandle};
use crate::passes::Passes;
use crate::scene::{InteriorVolume, LocalLight, Scene};
use crate::scenery::{SceneryBlock, SceneryObject};
use crate::testing::{assert_no_gpu_errors, gpu};
use crate::view::Camera;

/// The room's center and side: a closed cube, 6 m wide, standing on y = 0.
const CENTER: Vec3 = Vec3::new(0.0, 3.0, 0.0);
const SIDE: f32 = 6.0;
/// The chrome sphere at the room's center, which its probe is captured from.
const RADIUS: f32 = 0.4;
/// The camera, inside the room in front of the sphere, looking along −Z.
const CAMERA: Vec3 = Vec3::new(0.0, 3.0, 1.5);
/// A red torch's color.
const RED: Vec3 = Vec3::new(1.0, 0.2, 0.05);

/// A room's scenery block: six white walls facing inward and the interior volume that fills
/// it, with no ambient and no directional light, so only its lights light it.
fn room_block(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene) -> SceneryBlock {
    let white = scene.add_material(Material {
        base_color: Vec4::new(0.8, 0.8, 0.8, 1.0),
        metallic: 0.0,
        roughness: 1.0,
        ..Material::default()
    });
    walled_room(gpu, passes, scene, [white; 6])
}

/// [`room_block`] with a material for each wall, in the order +X, −X, +Y, −Y, +Z, −Z of the
/// direction from the room's center to it.
fn walled_room(
    gpu: &mut Gpu,
    passes: &mut Passes,
    scene: &mut Scene,
    materials: [MaterialHandle; 6],
) -> SceneryBlock {
    let data = quad(SIDE, SIDE);
    let mesh = scene.add_mesh(data.info());
    passes.upload_mesh(gpu, mesh, &data);
    let wall = |outward: Vec3, material: MaterialHandle| SceneryObject {
        mesh,
        transform: Affine3A::from_rotation_translation(
            Quat::from_rotation_arc(Vec3::Z, -outward),
            CENTER + outward * SIDE * 0.5,
        ),
        max_draw_distance: None,
        materials: Arc::from([material]),
    };
    let walls = [
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Y,
        Vec3::NEG_Y,
        Vec3::Z,
        Vec3::NEG_Z,
    ];
    SceneryBlock {
        clusters: vec![
            walls
                .into_iter()
                .zip(materials)
                .map(|(w, m)| wall(w, m))
                .collect(),
        ],
        lights: Vec::new(),
        decals: Vec::new(),
        volumes: vec![InteriorVolume {
            position: CENTER,
            rotation: Quat::IDENTITY,
            size: Vec3::splat(SIDE),
            ambient_color: Vec3::ONE,
            ambient_intensity: 0.0,
            exposure_bias: 0.0,
            directional_off: true,
            entry: Arc::from("room"),
            index: 0,
        }],
    }
}

/// A scene at noon with a chrome sphere at the room's center and the camera in front of it.
fn sphere_in_room(gpu: &mut Gpu, passes: &mut Passes) -> Scene {
    chrome_scene(gpu, passes, RADIUS, CENTER, CAMERA).0
}

/// A torch near a corner of the room, at `offset` from its center.
fn torch(offset: Vec3) -> LocalLight {
    point(CENTER + offset, RED, 400.0, 12.0)
}

/// The sphere's mean color in a frame, leaving out its edge and the highlights of lights at
/// `lights`, so it measures the sphere's reflections alone.
fn reflected(image: &[Vec3], camera: &Camera, lights: &[Vec3]) -> Vec3 {
    let (mut sum, mut count) = (Vec3::ZERO, 0u32);
    for y in 0..OUTPUT.1 {
        for x in 0..OUTPUT.0 {
            let d = pixel_ray(camera, OUTPUT, x, y);
            let Some(n) = hit(camera.position, d, CENTER, RADIUS) else {
                continue;
            };
            let r = d - 2.0 * d.dot(n) * n;
            let p = CENTER + n * RADIUS;
            let near_light = lights
                .iter()
                .any(|&l| r.dot((l - p).normalize()) > 15f32.to_radians().cos());
            if n.dot(-d) < 0.3 || near_light {
                continue;
            }
            sum += image[(y * OUTPUT.0 + x) as usize];
            count += 1;
        }
    }
    assert!(count > 1000, "the sphere covers {count} pixels");
    sum / count as f32
}

fn luminance(c: Vec3) -> f32 {
    0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z
}

fn relative_error(a: Vec3, b: Vec3) -> f32 {
    ((a - b).abs() / b.max(Vec3::splat(1e-6))).max_element()
}

/// The sphere's reflections in each of `frames` frames.
fn frames(
    gpu: &mut Gpu,
    passes: &mut Passes,
    scene: &mut Scene,
    frames: usize,
    lights: &[Vec3],
) -> Vec<Vec3> {
    (0..frames)
        .map(|_| {
            let (image, _) = draw(gpu, passes, scene, OUTPUT, false);
            reflected(&image, &scene.camera, lights)
        })
        .collect()
}

// The frames' GPU time for reflections needs the reference machine (impl/deferred.toml).
// req: ENG-REN-058
#[test]
#[ignore = "device: GPU"]
fn loading_an_area_with_a_volume_completes_its_probe_within_6_frames() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = sphere_in_room(&mut gpu, &mut passes);
    let at = Vec3::new(-2.0, 2.0, 2.2);
    let mut block = room_block(&mut gpu, &mut passes, &mut scene);
    block.lights.push(torch(at));
    scene.add_scenery(block);
    let seen = frames(&mut gpu, &mut passes, &mut scene, 10, &[CENTER + at]);
    assert_no_gpu_errors(&gpu);

    // Until the probe completes, the volume dims the sky's reflections by its ambient, which
    // is 0, so the sphere reflects nothing.
    let complete = seen[9];
    for (i, c) in seen[..5].iter().enumerate() {
        assert!(
            luminance(*c) < 0.01 * luminance(complete),
            "frame {}: {c} before the probe completes, against {complete}",
            i + 1
        );
    }
    let sixth = seen[5];
    assert!(
        relative_error(sixth, complete) < 0.01,
        "the sixth frame reflects {sixth}, the complete probe {complete}"
    );
}

// req: ENG-REN-057
#[test]
#[ignore = "device: GPU"]
fn a_chrome_sphere_in_a_room_lit_by_a_red_torch_reflects_a_red_room() {
    let mut gpu = gpu();
    // Outdoors, after the frames that fill the sky cubemap.
    let mut passes = Passes::new(&mut gpu);
    let (mut outdoors, _) = chrome_scene(&mut gpu, &mut passes, RADIUS, CENTER, CAMERA);
    let mut sky = 0.0;
    for _ in 0..7 {
        let (image, prepared) = draw(&mut gpu, &mut passes, &mut outdoors, OUTPUT, true);
        let sun = prepared.sky.light.unwrap().toward;
        sky = reflected_luminance(&image, &outdoors.camera, CENTER, RADIUS, sun);
    }

    let room = |gpu: &mut Gpu, lit: bool| {
        let mut passes = Passes::new(gpu);
        let mut scene = sphere_in_room(gpu, &mut passes);
        let at = Vec3::new(-2.0, 2.0, 2.2);
        let mut block = room_block(gpu, &mut passes, &mut scene);
        if lit {
            block.lights.push(torch(at));
        }
        scene.add_scenery(block);
        frames(gpu, &mut passes, &mut scene, 7, &[CENTER + at])[6]
    };
    let red = room(&mut gpu, true);
    let dark = room(&mut gpu, false);
    assert_no_gpu_errors(&gpu);

    assert!(
        red.x > 3.0 * red.y && red.x > 3.0 * red.z,
        "the sphere reflects a red room: {red}"
    );
    assert!(
        luminance(dark) < 0.01 * sky,
        "the sky's share of the reflection: {} against {sky} outdoors",
        luminance(dark)
    );
}

// req: ENG-REN-058
#[test]
#[ignore = "device: GPU"]
fn in_edit_moving_a_light_in_the_volume_completes_a_new_probe_within_6_frames() {
    let mut gpu = gpu();
    let (from, to) = (Vec3::new(-2.0, 2.0, 2.2), Vec3::new(2.0, -2.0, -2.2));
    let lights = [CENTER + from, CENTER + to];
    let room_with = |gpu: &mut Gpu, passes: &mut Passes, at: Vec3, edit: bool| {
        let mut scene = sphere_in_room(gpu, passes);
        scene.edit_mode = edit;
        let block = room_block(gpu, passes, &mut scene);
        scene.add_scenery(block);
        let light = scene.add_light(torch(at));
        (scene, light)
    };

    // The probe as captured with the torch where it is moved to.
    let mut passes = Passes::new(&mut gpu);
    let (mut scene, _) = room_with(&mut gpu, &mut passes, to, false);
    let moved = frames(&mut gpu, &mut passes, &mut scene, 7, &lights)[6];

    for edit in [true, false] {
        let mut passes = Passes::new(&mut gpu);
        let (mut scene, light) = room_with(&mut gpu, &mut passes, from, edit);
        let before = frames(&mut gpu, &mut passes, &mut scene, 7, &lights)[6];
        assert!(
            relative_error(before, moved) > 0.1,
            "the torch's place shows in the probe: {before} against {moved}"
        );
        scene.remove_light(light);
        scene.add_light(torch(to));
        let after = frames(&mut gpu, &mut passes, &mut scene, 8, &lights);
        if edit {
            assert!(
                relative_error(after[5], moved) < 0.01,
                "in Edit, the sixth frame after the move reflects {}, the new probe {moved}",
                after[5]
            );
        } else {
            assert!(
                relative_error(after[7], before) < 0.01,
                "outside Edit, the probe keeps the torch where it was: {} against {before}",
                after[7]
            );
        }
    }
    assert_no_gpu_errors(&gpu);
}

// req: ENG-REN-057
#[test]
#[ignore = "device: GPU"]
fn the_sphere_reflects_each_wall_of_the_probe_in_its_direction() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = sphere_in_room(&mut gpu, &mut passes);
    let colors = [
        Vec3::X,
        Vec3::Y,
        Vec3::Z,
        Vec3::new(1.0, 1.0, 0.0),
        Vec3::new(0.0, 1.0, 1.0),
        Vec3::new(1.0, 0.0, 1.0),
    ];
    let materials = colors.map(|c| {
        scene.add_material(Material {
            base_color: Vec4::new(0.0, 0.0, 0.0, 1.0),
            emissive: c * 100.0,
            ..Material::default()
        })
    });
    let block = walled_room(&mut gpu, &mut passes, &mut scene, materials);
    scene.add_scenery(block);
    let mut image = Vec::new();
    for _ in 0..7 {
        image = draw(&mut gpu, &mut passes, &mut scene, OUTPUT, false).0;
    }
    assert_no_gpu_errors(&gpu);

    // Each pixel of the sphere shows the wall its reflected ray meets from the room's center,
    // where the probe was captured. Rays near a room's edge are left out.
    let camera = scene.camera;
    let (mut matched, mut counted) = (0u32, 0u32);
    for y in 0..OUTPUT.1 {
        for x in 0..OUTPUT.0 {
            let d = pixel_ray(&camera, OUTPUT, x, y);
            let Some(n) = hit(camera.position, d, CENTER, RADIUS) else {
                continue;
            };
            let r = d - 2.0 * d.dot(n) * n;
            let axis = (0..3)
                .max_by(|&a, &b| r[a].abs().total_cmp(&r[b].abs()))
                .unwrap();
            if n.dot(-d) < 0.3 || r[axis].abs() < 0.75 {
                continue;
            }
            let wall = 2 * axis + usize::from(r[axis] < 0.0);
            let c = image[(y * OUTPUT.0 + x) as usize].normalize_or_zero();
            let shown = (0..6)
                .max_by(|&a, &b| {
                    let (ca, cb) = (c.dot(colors[a].normalize()), c.dot(colors[b].normalize()));
                    ca.total_cmp(&cb)
                })
                .unwrap();
            counted += 1;
            matched += u32::from(shown == wall);
        }
    }
    assert!(
        counted > 1000,
        "{counted} pixels away from the room's edges"
    );
    assert!(
        matched as f32 >= 0.99 * counted as f32,
        "{matched} of {counted} pixels show the wall in their direction"
    );
}
