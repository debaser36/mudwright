use std::sync::Arc;

use mudwright_core::math::{Affine3A, Quat, Vec2, Vec3, Vec4};

use super::tests::{ASPECT, OUTPUT, instance, point, settings, with_mesh};
use crate::draw2d::{DrawList2d, Rect2d, Texture2d};
use crate::frame::{PreviewInstance, PreviewLight, PreviewView};
use crate::gpu::Gpu;
use crate::material::{AlphaMode, Material, MaterialHandle};
use crate::mesh::MeshData;
use crate::passes::Passes;
use crate::scene::{MeshHandle, Scene};
use crate::settings::GraphicsSettings;
use crate::testing::{assert_no_gpu_errors, gpu, read_rgba8};
use crate::view::Camera;

/// Each preview's side in pixels.
const SIDE: u32 = 64;
/// Previews are shown side by side from the output's top-left corner, this far apart.
const STEP: u32 = 80;
const PANEL: [u8; 4] = [40, 40, 40, 255];

/// The four light setups: red, green, blue, and white.
const LIGHTS: [Vec3; 4] = [
    Vec3::new(2.0, 0.0, 0.0),
    Vec3::new(0.0, 2.0, 0.0),
    Vec3::new(0.0, 0.0, 2.0),
    Vec3::new(1.5, 1.5, 1.5),
];

/// The world: a white cube in front of the camera, casting shadows.
fn world(gpu: &mut Gpu, passes: &mut Passes) -> (Scene, MeshHandle, MaterialHandle) {
    let (mut scene, mesh) = with_mesh(gpu, passes, &MeshData::placeholder());
    let white = scene.add_material(Material {
        metallic: 0.0,
        roughness: 0.6,
        ..Material::default()
    });
    let mut cube = instance(mesh, Vec3::new(0.0, 0.0, -3.0), white);
    cube.casts_shadows = true;
    scene.add_instance(cube);
    (scene, mesh, white)
}

/// An item preview: the cube turned by `angle` about the vertical, seen from 1.2 m.
fn item(mesh: MeshHandle, material: MaterialHandle, light: Vec3, angle: f32) -> PreviewView {
    PreviewView {
        camera: Camera {
            position: Vec3::new(0.0, 0.0, 1.2),
            ..Camera::default()
        },
        light: PreviewLight {
            direction: Vec3::new(-0.5, -1.0, -0.8),
            color: light,
            ambient: light * 0.1,
        },
        instances: vec![PreviewInstance {
            mesh,
            transform: Affine3A::from_quat(
                Quat::from_rotation_y(angle) * Quat::from_rotation_x(0.4),
            ),
            materials: Arc::from([material]),
        }],
        size: [SIDE, SIDE],
    }
}

/// A screen showing preview `i` of `shown` on a gray panel in the i-th place from the left.
fn screen(shown: &[usize]) -> DrawList2d {
    let mut list = DrawList2d::new();
    for &i in shown {
        let x = (i as u32 * STEP) as f32;
        let place = Rect2d::new(Vec2::new(x, 0.0), Vec2::new(x + SIDE as f32, SIDE as f32));
        list.quad(place, Rect2d::UNIT, PANEL, Texture2d::None);
        list.quad(place, Rect2d::UNIT, [255; 4], Texture2d::Preview(i));
    }
    list
}

/// Requests `previews`, shows those in `shown`, and draws a frame of the world, with its
/// directional light unless `sun` is false.
#[expect(
    clippy::too_many_arguments,
    reason = "a frame's inputs, each varied by a test"
)]
fn frame(
    gpu: &mut Gpu,
    passes: &mut Passes,
    scene: &mut Scene,
    previews: &[PreviewView],
    shown: &[usize],
    sun: bool,
    settings: &GraphicsSettings,
    with_world: bool,
) -> Vec<[u8; 4]> {
    for p in previews {
        scene.request_preview(p.clone()).unwrap();
    }
    let mut prepared = scene.prepare(ASPECT, settings);
    if !sun {
        prepared.sky.light = None;
    }
    passes.submit_2d(screen(shown));
    gpu.begin_frame();
    if with_world {
        passes.draw_world(gpu, scene, &prepared, OUTPUT, settings, 0);
    } else {
        passes.draw(gpu, OUTPUT, settings, 0);
    }
    let output = passes.output(0).unwrap().clone();
    read_rgba8(gpu, &output)
}

/// The pixels of the i-th place, row by row.
fn place(image: &[[u8; 4]], i: u32) -> Vec<[u8; 4]> {
    (0..SIDE)
        .flat_map(|y| (0..SIDE).map(move |x| (i * STEP + x, y)))
        .map(|(x, y)| image[(y * OUTPUT.0 + x) as usize])
        .collect()
}

fn center(image: &[[u8; 4]], i: u32) -> [u8; 4] {
    image[((SIDE / 2) * OUTPUT.0 + i * STEP + SIDE / 2) as usize]
}

// req: ENG-REN-011
#[test]
#[ignore = "device: GPU"]
fn four_turning_item_previews_take_their_own_lights_and_not_the_worlds() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let (mut scene, mesh, white) = world(&mut gpu, &mut passes);
    let items = |angle: f32| LIGHTS.map(|light| item(mesh, white, light, angle)).to_vec();
    let all = [0, 1, 2, 3];
    let s = settings();

    let lit = frame(
        &mut gpu,
        &mut passes,
        &mut scene,
        &items(0.0),
        &all,
        true,
        &s,
        true,
    );
    assert_eq!(passes.previews_drawn(), 4);
    // The world changes: no sun, and a bright point light with shadows where the previews'
    // objects are in their own space.
    let mut torch = point(Vec3::new(0.0, 0.0, 0.8), Vec3::ONE, 2000.0, 20.0);
    torch.casts_shadows = true;
    scene.add_light(torch);
    let dark = frame(
        &mut gpu,
        &mut passes,
        &mut scene,
        &items(0.0),
        &all,
        false,
        &s,
        true,
    );
    let turned = frame(
        &mut gpu,
        &mut passes,
        &mut scene,
        &items(0.6),
        &all,
        false,
        &s,
        true,
    );
    assert_eq!(passes.previews_drawn(), 4);

    let below = |image: &[[u8; 4]]| image[(SIDE * OUTPUT.0) as usize..].to_vec();
    let changed = below(&lit)
        .iter()
        .zip(below(&dark))
        .filter(|(a, b)| **a != *b)
        .count();
    assert!(changed > 1000, "the world's image changes with its lights");

    for i in 0..4 {
        assert_eq!(
            place(&lit, i),
            place(&dark, i),
            "the world's lights and shadows leave preview {i}'s pixels as they are"
        );
        let differ = place(&dark, i)
            .iter()
            .zip(place(&turned, i))
            .filter(|(a, b)| **a != *b)
            .count();
        assert!(differ > 50, "preview {i} turns: {differ} pixels changed");
        let corner = place(&lit, i)[0];
        assert_eq!(
            corner, PANEL,
            "preview {i} is transparent where it shows nothing"
        );
    }
    // Each preview takes its own light's color.
    for (i, channel) in [(0, 0), (1, 1), (2, 2)] {
        let c = center(&lit, i);
        let others = (0..3).filter(|&k| k != channel).map(|k| c[k]);
        assert!(c[channel] > 100, "preview {i} is lit: {c:?}");
        assert!(others.into_iter().all(|o| o < c[channel] / 3), "{c:?}");
    }
    let c = center(&lit, 3);
    let (lo, hi) = (c[..3].iter().min().unwrap(), c[..3].iter().max().unwrap());
    assert!(
        *hi > 60 && hi - lo < 10,
        "the white preview is neutral: {c:?}"
    );
    assert_no_gpu_errors(&gpu);
}

#[test]
#[ignore = "device: GPU"]
fn only_shown_previews_are_drawn_at_their_own_size_whatever_the_render_scale() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let (mut scene, mesh, white) = world(&mut gpu, &mut passes);
    let glass = scene.add_material(Material {
        base_color: Vec4::new(1.0, 1.0, 1.0, 0.5),
        metallic: 0.0,
        roughness: 0.6,
        alpha: AlphaMode::Blend,
        ..Material::default()
    });
    let light = Vec3::splat(1.5);
    let previews = [
        item(mesh, white, light, 0.3),
        item(mesh, white, light, 0.3),
        item(mesh, glass, light, 0.3),
    ];
    let mut half = settings();
    half.render_scale = 50;
    let s = settings();

    let full = frame(
        &mut gpu,
        &mut passes,
        &mut scene,
        &previews,
        &[1, 2],
        true,
        &s,
        true,
    );
    assert_eq!(passes.previews_drawn(), 2, "only the previews a list shows");
    assert_eq!(passes.preview_texture(0).map(|t| t.width()), None);
    let scaled = frame(
        &mut gpu,
        &mut passes,
        &mut scene,
        &previews,
        &[1, 2],
        true,
        &half,
        true,
    );
    assert_eq!(passes.stats().image, (160, 90));
    assert_eq!(passes.preview_texture(1).unwrap().width(), SIDE);
    assert_eq!(
        place(&full, 1),
        place(&scaled, 1),
        "previews ignore the render scale"
    );

    // The glass cube blends over the panel: lighter than it, darker than the white one.
    let (solid, glassy) = (center(&full, 1), center(&full, 2));
    for k in 0..3 {
        assert!(
            PANEL[k] < glassy[k] && glassy[k] < solid[k],
            "{glassy:?} {solid:?}"
        );
    }

    // A smaller preview makes its texture again at its size.
    let mut small = previews[1].clone();
    small.size = [32, 32];
    frame(
        &mut gpu,
        &mut passes,
        &mut scene,
        &[previews[0].clone(), small],
        &[1],
        true,
        &s,
        true,
    );
    assert_eq!(passes.preview_texture(1).unwrap().width(), 32);

    // A frame without the world draws no preview, and its place shows the panel.
    let bare = frame(
        &mut gpu,
        &mut passes,
        &mut scene,
        &previews,
        &[1],
        true,
        &s,
        false,
    );
    assert_eq!(passes.previews_drawn(), 0);
    assert!(place(&bare, 1).iter().all(|&p| p == PANEL));
    // A preview the frame didn't request draws nothing.
    let unrequested = frame(&mut gpu, &mut passes, &mut scene, &[], &[3], true, &s, true);
    assert_eq!(passes.previews_drawn(), 0);
    assert!(place(&unrequested, 3).iter().all(|&p| p == PANEL));
    assert_no_gpu_errors(&gpu);
}
