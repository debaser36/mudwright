//! The skinned test character drawn on the GPU with TAA, its instance and poses from the world
//! layer's models and render-extract (ENG-REN-007).

use std::f32::consts::FRAC_PI_2;
use std::sync::Arc;

use mudwright_assets::CookedAsset;
use mudwright_core::math::{Affine3A, Quat, Vec2, Vec3, Vec4};
use mudwright_render::testkit::{read_coverage, read_output};
use mudwright_render::{
    AntiAliasing, Gpu, GpuOptions, GraphicsSettings, Level, Material, MaterialHandle, MeshData,
    MeshInstance, MeshNode, Passes, Primitive, Scene, Vertex, bone_globals,
};

use super::skin_tests::{BODY, FRAME, Walker, bones, skinned};
use crate::extract::Extracted;

/// The output size.
const OUTPUT: (u32, u32) = (640, 360);
/// The character's walking speed in meters per second.
const SPEED: f32 = 3.0;
/// The camera's distance from the character's path, and from the background.
const SIDE: f32 = 4.0;
const BACKGROUND: f32 = 10.0;
/// Half the thickness of the character's limbs.
const LIMB: f32 = 0.06;
/// The frames drawn with TAA; the last 10 are checked.
const FRAMES: usize = 20;

fn settings(anti_aliasing: AntiAliasing) -> GraphicsSettings {
    GraphicsSettings {
        render_scale: 100,
        anti_aliasing,
        ..GraphicsSettings::default()
    }
}

fn glowing(level: f32) -> Material {
    Material {
        base_color: Vec4::new(0.0, 0.0, 0.0, 1.0),
        metallic: 0.0,
        emissive: Vec3::splat(level),
        ..Material::default()
    }
}

/// The 36 vertices of a box from `min` to `max`, two triangles per face wound counterclockwise
/// seen from outside, each vertex bound to `joint` alone.
fn cuboid(min: Vec3, max: Vec3, joint: u16) -> Vec<Vertex> {
    let (center, half) = ((min + max) * 0.5, (max - min) * 0.5);
    let faces = [
        (Vec3::X, Vec3::Y, Vec3::Z),
        (Vec3::NEG_X, Vec3::Z, Vec3::Y),
        (Vec3::Y, Vec3::Z, Vec3::X),
        (Vec3::NEG_Y, Vec3::X, Vec3::Z),
        (Vec3::Z, Vec3::X, Vec3::Y),
        (Vec3::NEG_Z, Vec3::Y, Vec3::X),
    ];
    faces
        .into_iter()
        .flat_map(|(normal, u, v)| {
            let (c, u, v) = (center + normal * half, u * half, v * half);
            let corners = [c - u - v, c + u - v, c + u + v, c - u + v];
            [0, 1, 2, 0, 2, 3].map(|i| Vertex {
                position: corners[i],
                normal,
                uv: Vec2::ZERO,
                joints: [joint, 0, 0, 0],
                weights: [1.0, 0.0, 0.0, 0.0],
                sway: 0.0,
            })
        })
        .collect()
}

/// The test character's body: a limb from each bone to its first child, bound to the bone.
fn body() -> CookedAsset {
    let bones = bones();
    let bind = bone_globals(&bones, &[]);
    let at = |i: usize| bind[i].w_axis.truncate();
    let vertices = (0..bones.len())
        .filter_map(|i| {
            let child = bones
                .iter()
                .position(|b| b.parent.map(usize::from) == Some(i))?;
            let (a, b) = (at(i), at(child));
            Some(cuboid(
                a.min(b) - Vec3::splat(LIMB),
                a.max(b) + Vec3::splat(LIMB),
                u16::try_from(i).unwrap(),
            ))
        })
        .flatten()
        .collect();
    skinned(BODY, bones, vertices)
}

/// A `width` × `height` quad facing +z, centered on its origin.
fn quad(width: f32, height: f32) -> MeshData {
    let (x, y) = (width * 0.5, height * 0.5);
    let vertices = [(-x, -y), (x, -y), (x, y), (-x, y)]
        .map(|(x, y)| Vertex {
            position: Vec3::new(x, y, 0.0),
            normal: Vec3::Z,
            ..Vertex::default()
        })
        .to_vec();
    MeshData {
        nodes: vec![MeshNode {
            name: String::new(),
            parent: None,
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: 1.0,
        }],
        primitives: vec![Primitive {
            name: "quad".to_owned(),
            node: 0,
            skinned: false,
            material: None,
            levels: vec![Level {
                vertices,
                indices: vec![0, 1, 2, 0, 2, 3],
            }],
        }],
        bounds_min: Vec3::new(-x, -y, 0.0),
        bounds_max: Vec3::new(x, y, 0.0),
        uv_density: 1.0,
        ..MeshData::default()
    }
}

/// A high-contrast background facing +x at `center`: black 4 m squares in a checkerboard on a
/// white backdrop, with the edges between four squares at `center`. A camera level with
/// `center` sees those edges along pixel boundaries; the other edges stay away from the pixels
/// the character leaves, where anti-aliasing, not a trail, would set them apart from the
/// reference.
fn background(scene: &mut Scene, passes: &mut [&mut Passes], gpu: &mut Gpu, center: Vec3) {
    let facing = Quat::from_rotation_y(FRAC_PI_2);
    let mut add = |scene: &mut Scene, data: &MeshData, at: Vec3, material: MaterialHandle| {
        let mesh = scene.add_mesh(data.info());
        for p in passes.iter_mut() {
            p.upload_mesh(gpu, mesh, data);
        }
        scene.add_instance(MeshInstance {
            mesh,
            transform: Affine3A::from_rotation_translation(facing, at),
            max_draw_distance: None,
            casts_shadows: false,
            skinned: false,
            wears: None,
            hidden: Arc::from([]),
            materials: Arc::from([material]),
        });
    };
    let (white, black) = (
        scene.add_material(glowing(1.0)),
        scene.add_material(glowing(0.0)),
    );
    add(scene, &quad(40.0, 40.0), center - Vec3::X * 0.01, white);
    let square = quad(4.0, 4.0);
    for y in -2..2 {
        for x in -3..3 {
            if (x + y) % 2 == 0 {
                let local = Vec3::new(4.0 * x as f32 + 2.0, 4.0 * y as f32 + 2.0, 0.0);
                add(scene, &square, center + facing * local, black);
            }
        }
    }
}

fn luminance(p: [u8; 4]) -> f64 {
    let linear = |c: u8| {
        let c = f64::from(c) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(p[0]) + 0.7152 * linear(p[1]) + 0.0722 * linear(p[2])
}

/// `covered` grown by a pixel in each direction: the pixels a surface covers in part, since
/// TAA's jitter moves its edges by up to half a pixel.
fn grow(covered: &[bool]) -> Vec<bool> {
    let (w, h) = (OUTPUT.0 as usize, OUTPUT.1 as usize);
    (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            (y.saturating_sub(1)..(y + 2).min(h))
                .any(|v| (x.saturating_sub(1)..(x + 2).min(w)).any(|u| covered[v * w + u]))
        })
        .collect()
}

// req: ENG-REN-007
#[test]
#[ignore = "device: GPU"]
fn a_skinned_character_walking_at_3_m_s_leaves_no_trail_with_taa() {
    let mut gpu = Gpu::new(GpuOptions {
        validation: true,
        ..GpuOptions::default()
    })
    .unwrap();
    let body_asset = body();
    let body_mesh = MeshData::decode(&body_asset.parts[0]).unwrap();
    let mut k = Walker::with(vec![body_asset], SPEED);
    k.settle();
    // Into the walk, past its crossfade.
    let mut alpha = 0.0;
    for _ in 0..144 {
        alpha = k.frame();
    }
    let body =
        k.s.f
            .world
            .resource::<Extracted>()
            .instance(k.p)
            .expect("the character is drawn");
    // Side on, a meter up, where the character is halfway through the checked frames.
    let start = k.drawn(alpha).translation;
    let middle = start - Vec3::Z * (SPEED * FRAME * 15.0);
    let eye = Vec3::new(start.x + SIDE, 1.0, middle.z);
    let mut taa = Passes::new(&mut gpu);
    let mut plain = Passes::new(&mut gpu);
    {
        let mut scene = k.s.f.world.resource_mut::<Scene>();
        scene.camera.position = eye;
        scene.camera.rotation = Quat::from_rotation_y(FRAC_PI_2);
        let center = eye - Vec3::X * BACKGROUND;
        background(&mut scene, &mut [&mut taa, &mut plain], &mut gpu, center);
        let desc = scene.instance(body).unwrap().clone();
        assert!(desc.skinned);
        // Mid-grey, between the background's colors, so clipping TAA's history to the colors
        // around a pixel can't hide a trail.
        scene.update_material(desc.materials[0], glowing(0.3));
        plain.upload_mesh(&mut gpu, desc.mesh, &body_mesh);
    }
    for p in [&mut taa, &mut plain] {
        p.fix_exposure(Some(1.0));
    }
    let aspect = OUTPUT.0 as f32 / OUTPUT.1 as f32;
    let mut images = Vec::new();
    let mut coverage = Vec::new();
    for _ in 0..FRAMES {
        alpha = k.frame();
        // The character's mesh, from the world's models, reaches the TAA passes.
        k.models
            .upload(&mut gpu, &mut taa, &mut k.s.f.assets, f64::from(k.time));
        let mut scene = k.s.f.world.resource_mut::<Scene>();
        let mut prepared = scene.prepare(aspect, &settings(AntiAliasing::Taa));
        prepared.sky.light = None;
        assert!(prepared.skinned.iter().any(|s| s.instance == body));
        gpu.begin_frame();
        taa.draw_world(
            &mut gpu,
            &scene,
            &prepared,
            OUTPUT,
            &settings(AntiAliasing::Taa),
            0,
        );
        images.push(read_output(&mut gpu, &taa, 0).unwrap());
        // Where the character alone covers pixels, without anti-aliasing.
        prepared.main.retain(|d| d.instance == body);
        gpu.begin_frame();
        plain.draw_world(
            &mut gpu,
            &scene,
            &prepared,
            OUTPUT,
            &settings(AntiAliasing::Off),
            0,
        );
        coverage.push(read_coverage(&mut gpu, &plain).unwrap());
    }
    // The background alone, with anti-aliasing Off.
    let reference = {
        let mut scene = k.s.f.world.resource_mut::<Scene>();
        let mut prepared = scene.prepare(aspect, &settings(AntiAliasing::Off));
        prepared.sky.light = None;
        prepared.main.retain(|d| d.instance != body);
        prepared.skinned.retain(|s| s.instance != body);
        gpu.begin_frame();
        plain.draw_world(
            &mut gpu,
            &scene,
            &prepared,
            OUTPUT,
            &settings(AntiAliasing::Off),
            0,
        );
        read_output(&mut gpu, &plain, 0).unwrap()
    };
    let walked = start.distance(k.drawn(alpha).translation);
    let expected = SPEED * FRAME * FRAMES as f32;
    assert!(
        (walked - expected).abs() < 0.02,
        "the character walks {walked} m in {FRAMES} frames"
    );

    // The 10 frames after the character has passed pixels it covered 3 frames before.
    for frame in FRAMES - 10..FRAMES {
        let (then, now) = (&coverage[frame - 3], grow(&coverage[frame]));
        let left: Vec<usize> = (0..then.len()).filter(|&i| then[i] && !now[i]).collect();
        assert!(left.len() > 50, "frame {frame}: {} pixels left", left.len());
        let drawn: f64 = left.iter().map(|&i| luminance(images[frame][i])).sum();
        let alone: f64 = left.iter().map(|&i| luminance(reference[i])).sum();
        assert!(alone > 0.0, "the compared pixels are black");
        let difference = (drawn - alone).abs() / alone;
        assert!(
            difference < 0.02,
            "frame {frame}: {:.2} % over {} pixels",
            difference * 100.0,
            left.len()
        );
    }
    assert_eq!(gpu.validation_errors(), 0);
    assert_eq!(gpu.failure(), None);
}
