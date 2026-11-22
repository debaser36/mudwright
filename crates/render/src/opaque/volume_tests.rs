//! Interior volumes and placed lights in opaque shading, seen from above a floor.

use std::f32::consts::FRAC_PI_2;
use std::sync::Arc;

use mudwright_core::math::{Affine3A, Quat, Vec3, Vec4};

use super::tests::{ASPECT, OUTPUT, instance, point, quad, settings, with_mesh};
use crate::gpu::Gpu;
use crate::material::{Material, MaterialHandle};
use crate::mesh::{MeshLight, MeshNode};
use crate::passes::Passes;
use crate::prepare::Prepared;
use crate::scene::{Decal, InteriorVolume, LightShape, MeshHandle, Scene};
use crate::scenery::{SceneryBlock, SceneryObject};
use crate::sky::{Body, TimeOfDay};
use crate::testing::{assert_no_gpu_errors, gpu, read_f16};

const RED: Vec3 = Vec3::new(1.0, 0.0, 0.0);
const BLUE: Vec3 = Vec3::new(0.0, 0.0, 1.0);

/// A grey floor of `width` × `depth` meters at y = 0, seen straight down from `height` meters
/// above the origin, with the screen's x along the world's x.
fn floor_scene(
    gpu: &mut Gpu,
    passes: &mut Passes,
    width: f32,
    depth: f32,
    height: f32,
) -> (Scene, MaterialHandle) {
    let (mut scene, floor) = with_mesh(gpu, passes, &quad(width, depth));
    let grey = scene.add_material(Material {
        base_color: Vec4::new(0.8, 0.8, 0.8, 1.0),
        metallic: 0.0,
        roughness: 0.6,
        ..Material::default()
    });
    let mut desc = instance(floor, Vec3::ZERO, grey);
    desc.transform = Affine3A::from_quat(Quat::from_rotation_x(-FRAC_PI_2));
    scene.add_instance(desc);
    scene.camera.position = Vec3::new(0.0, height, 0.0);
    scene.camera.rotation = Quat::from_rotation_x(-FRAC_PI_2);
    (scene, grey)
}

/// Sets the in-game time to noon and checks the sun is up.
fn noon(scene: &mut Scene) {
    scene.time = TimeOfDay {
        day: 0,
        fraction: 0.5,
    };
    let light = scene.prepare(ASPECT, &settings()).sky.light;
    assert!(
        light.is_some_and(|l| l.body == Body::Sun),
        "the sun is up at noon"
    );
}

/// Draws one frame and returns the 3D image's RGB values before exposure. Without `sun`, the
/// frame has no directional light and so no sky ambient.
fn draw(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene, sun: bool) -> Vec<[f32; 3]> {
    let mut prepared: Prepared = scene.prepare(ASPECT, &settings());
    if !sun {
        prepared.sky.light = None;
    }
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, OUTPUT, &settings(), 0);
    let image = passes.image().unwrap().clone();
    let rgba = read_f16(gpu, &image, 4);
    rgba.as_chunks::<4>()
        .0
        .iter()
        .map(|p| [p[0], p[1], p[2]])
        .collect()
}

/// The pixel of the 3D image that shows the floor point `(x, 0, z)`.
fn at(scene: &Scene, x: f32, z: f32) -> usize {
    let clip = super::view_proj(&scene.camera, ASPECT) * Vec4::new(x, 0.0, z, 1.0);
    let (u, v) = (clip.x / clip.w * 0.5 + 0.5, 0.5 - clip.y / clip.w * 0.5);
    let (w, h) = OUTPUT;
    let px = ((u * w as f32) as usize).min(w as usize - 1);
    let py = ((v * h as f32) as usize).min(h as usize - 1);
    py * w as usize + px
}

fn luminance(p: [f32; 3]) -> f32 {
    0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
}

fn mean_luminance(image: &[[f32; 3]]) -> f32 {
    image.iter().map(|&p| luminance(p)).sum::<f32>() / image.len() as f32
}

fn volume(position: Vec3, size: Vec3, ambient: Vec3, directional_off: bool) -> InteriorVolume {
    InteriorVolume {
        position,
        rotation: Quat::IDENTITY,
        size,
        ambient_color: ambient,
        ambient_intensity: if ambient == Vec3::ZERO { 0.0 } else { 100.0 },
        exposure_bias: 0.0,
        directional_off,
        entry: Arc::from("place"),
        index: 0,
    }
}

// req: ENG-REN-003
#[test]
#[ignore = "device: GPU"]
fn a_floor_inside_a_volume_with_zero_ambient_gets_no_sky_ambient() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    // Seen from 2.5 m above the floor, under the room's roof at 3 m.
    let (mut scene, grey) = floor_scene(&mut gpu, &mut passes, 60.0, 60.0, 2.5);
    noon(&mut scene);
    let outside = mean_luminance(&draw(&mut gpu, &mut passes, &mut scene, true));

    // The sealed room: a shadow-casting roof, facing up toward the sun, wide enough that no
    // noon sun reaches the floor in view, and a volume with zero ambient reaching beyond the
    // floor and roof by more than the margin. The directional light stays on inside.
    let roof = scene.add_mesh(quad(40.0, 40.0).info());
    passes.upload_mesh(&mut gpu, roof, &quad(40.0, 40.0));
    let mut desc = instance(roof, Vec3::new(0.0, 3.0, 0.0), grey);
    desc.transform = Affine3A::from_rotation_translation(
        Quat::from_rotation_x(-FRAC_PI_2),
        Vec3::new(0.0, 3.0, 0.0),
    );
    desc.casts_shadows = true;
    scene.add_instance(desc);
    let room = scene.add_volume(volume(
        Vec3::new(0.0, 1.5, 0.0),
        Vec3::new(30.0, 6.0, 30.0),
        Vec3::ZERO,
        false,
    ));
    let inside = mean_luminance(&draw(&mut gpu, &mut passes, &mut scene, true));
    assert_no_gpu_errors(&gpu);
    assert!(outside > 0.0);
    assert!(
        inside < 0.01 * outside,
        "inside {inside}, outside {outside}"
    );

    // Without the volume, sky ambient lights the floor under the roof far above that.
    assert!(scene.remove_volume(room));
    let shaded = mean_luminance(&draw(&mut gpu, &mut passes, &mut scene, true));
    assert!(
        shaded > 0.01 * outside,
        "shaded {shaded}, outside {outside}"
    );
}

// req: ENG-REN-073
#[test]
#[ignore = "device: GPU"]
fn a_small_red_volume_inside_a_large_blue_one_blends_at_its_margin() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let (mut scene, _) = floor_scene(&mut gpu, &mut passes, 60.0, 60.0, 10.0);
    noon(&mut scene);
    let open = draw(&mut gpu, &mut passes, &mut scene, true);
    assert!(
        open[at(&scene, 4.0, 0.0)][1] > 1.0,
        "sky ambient and the sun light the floor outside every volume"
    );

    // The small volume is listed after the large one, so it wins by its size alone.
    scene.add_volume(volume(Vec3::ZERO, Vec3::new(40.0, 10.0, 40.0), BLUE, true));
    scene.add_volume(volume(Vec3::ZERO, Vec3::splat(4.0), RED, true));
    let image = draw(&mut gpu, &mut passes, &mut scene, true);
    assert_no_gpu_errors(&gpu);

    let center = image[at(&scene, 0.0, 0.0)];
    assert!(
        center[0] > 1.0 && center[2] < 0.01 * center[0],
        "{center:?}"
    );
    let outer = image[at(&scene, 4.0, 0.0)];
    assert!(outer[2] > 1.0 && outer[0] < 0.01 * outer[2], "{outer:?}");
    // Halfway through the small volume's margin, both apply equally.
    let half = image[at(&scene, 1.5, 0.0)];
    assert!(
        (half[0] / half[2] - 1.0).abs() < 0.15,
        "{half:?} at the margin's middle"
    );
    // Across the margin, red falls and blue rises.
    let mut last = center;
    for step in 0..=20 {
        let p = image[at(&scene, 0.9 + step as f32 * 0.1, 0.0)];
        assert!(
            p[0] <= last[0] + 1e-3 && p[2] >= last[2] - 1e-3,
            "{p:?} after {last:?}"
        );
        last = p;
    }
    // No sky ambient, which is white, anywhere inside the large volume: no green at all.
    let green = image.iter().map(|p| p[1]).fold(0.0, f32::max);
    assert!(green < 1e-3, "green {green}");
}

/// A torch: a thin upright card, invisible from above, with one orange point light 1 m above
/// its origin, as importing a torch glTF gives it.
fn torch_light() -> MeshLight {
    MeshLight {
        node: 1,
        shape: LightShape::Point,
        color: Vec3::new(1.0, 0.6, 0.2),
        intensity: 40.0,
        range: 6.0,
    }
}

fn torch(
    gpu: &mut Gpu,
    passes: &mut Passes,
    scene: &mut Scene,
) -> (MeshHandle, crate::mesh::MeshData) {
    let mut data = quad(0.05, 0.05);
    data.nodes.push(MeshNode {
        name: "flame".into(),
        parent: Some(0),
        translation: Vec3::new(0.0, 1.0, 0.0),
        rotation: Quat::IDENTITY,
        scale: 1.0,
    });
    data.lights.push(torch_light());
    let mesh = scene.add_mesh(data.info());
    passes.upload_mesh(gpu, mesh, &data);
    (mesh, data)
}

// req: ENG-REN-050
#[test]
#[ignore = "device: GPU"]
fn three_placed_torches_light_three_spots_with_their_lights_color_and_range() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let (mut scene, _) = floor_scene(&mut gpu, &mut passes, 80.0, 40.0, 22.0);
    let (mesh, data) = torch(&mut gpu, &mut passes, &mut scene);
    let area: Arc<str> = Arc::from("village");
    let places = [-14.0, 0.0, 14.0].map(|x| Vec3::new(x, 0.0, 0.0));
    let mut block = SceneryBlock::default();
    let mut objects = Vec::new();
    for at in places {
        let transform = Affine3A::from_translation(at);
        objects.push(SceneryObject {
            mesh,
            transform,
            max_draw_distance: None,
            materials: Arc::from([]),
        });
        block.lights.extend(data.placed_lights(transform, &area));
    }
    block.clusters.push(objects);
    // The floor before the torches are placed, which reflects the night sky.
    let before = draw(&mut gpu, &mut passes, &mut scene, false);
    scene.add_scenery(block);
    let image = draw(&mut gpu, &mut passes, &mut scene, false);
    assert_no_gpu_errors(&gpu);
    let lit = |p: usize| Vec3::from(image[p]) - Vec3::from(before[p]);

    let light = torch_light();
    for place in places {
        let spot = lit(at(&scene, place.x, place.z));
        assert!(spot.x > 0.0, "a lit spot under the torch at {place}");
        // A grey dielectric floor reflects the light's color unchanged.
        let ratio = spot / spot.x;
        assert!(
            (ratio - light.color).abs().max_element() < 0.02,
            "{spot:?} at {place}"
        );
        // Lit within the range, 1 m below the flame, and dark beyond it.
        let near = lit(at(&scene, place.x, 5.0));
        assert!(near.x > 0.0, "{near:?} 5 m from {place}");
        let far = lit(at(&scene, place.x, 6.5));
        assert_eq!(far, Vec3::ZERO, "6.5 m from {place}");
    }
    for x in [-7.0, 7.0] {
        assert_eq!(
            lit(at(&scene, x, 0.0)),
            Vec3::ZERO,
            "between torches, at {x}"
        );
    }
}

// req: ENG-REN-051
#[test]
#[ignore = "device: GPU"]
fn a_blocks_light_decal_and_volume_show_while_its_area_is_loaded() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let (mut scene, _) = floor_scene(&mut gpu, &mut passes, 60.0, 60.0, 10.0);
    let lamp = Vec3::new(5.0, 0.0, 0.0);
    let room = Vec3::new(-5.0, 0.0, 0.0);
    // The decal lies at the origin, projecting down onto the floor, under a light that isn't
    // part of the block, so the floor shows it once the area has loaded and shows the plain
    // floor again once it has unloaded.
    scene.add_light(point(Vec3::Y, Vec3::ONE, 40.0, 3.0));
    let block = SceneryBlock {
        lights: vec![point(lamp + Vec3::Y, Vec3::ONE, 40.0, 3.0)],
        decals: vec![Decal {
            position: Vec3::ZERO,
            rotation: Quat::from_rotation_x(-FRAC_PI_2),
            size: Vec3::ONE,
            base_color: Vec4::new(0.05, 0.05, 0.05, 1.0),
            ..Decal::default()
        }],
        volumes: vec![volume(room, Vec3::new(6.0, 4.0, 6.0), RED, false)],
        ..SceneryBlock::default()
    };
    let unloaded = draw(&mut gpu, &mut passes, &mut scene, false);
    let h = scene.add_scenery(block);
    let loaded = draw(&mut gpu, &mut passes, &mut scene, false);
    assert!(scene.remove_scenery(h));
    let again = draw(&mut gpu, &mut passes, &mut scene, false);
    assert_no_gpu_errors(&gpu);

    let (lit, red) = (at(&scene, lamp.x, lamp.z), at(&scene, room.x, room.z));
    let decal = at(&scene, 0.0, 0.0);
    assert!(
        loaded[lit][0] > 0.0,
        "the light shines once the area has loaded"
    );
    assert!(
        loaded[red][0] > 1.0 && loaded[red][1] == 0.0,
        "the volume's red ambient applies: {:?}",
        loaded[red]
    );
    let plain = luminance(unloaded[decal]);
    assert!(plain > 0.0, "the floor under the decal is lit");
    assert!(
        luminance(loaded[decal]) < 0.5 * plain,
        "the decal darkens the floor once the area has loaded: {:?} against {:?}",
        loaded[decal],
        unloaded[decal]
    );
    // Without the block, those spots show only the night sky's faint light.
    let lamp_lit = luminance(loaded[lit]);
    for image in [&unloaded, &again] {
        assert!(luminance(image[lit]) < 0.01 * lamp_lit, "{:?}", image[lit]);
        assert!(luminance(image[red]) < 0.01 * lamp_lit, "{:?}", image[red]);
    }
    assert!(
        (luminance(again[decal]) - plain).abs() <= 1e-3 * plain,
        "the plain floor returns once the area has unloaded: {:?} against {:?}",
        again[decal],
        unloaded[decal]
    );
}
