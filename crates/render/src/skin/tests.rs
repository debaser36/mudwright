use std::sync::Arc;

use mudwright_core::math::{Affine3A, Mat4, Quat, Vec2, Vec3};

use super::*;
use crate::scene::{MeshInfo, MeshInstance, Scene};
use crate::settings::{GraphicsSettings, Preset};
use crate::testing::{assert_no_gpu_errors, gpu, read_f32};
use crate::view::Sphere;

const FRAME: f64 = 1.0 / 144.0;
const TICK: f64 = 1.0 / 60.0;
/// The hand's rotation rate in its animation, in radians per second.
const HAND_RATE: f32 = 2.0;

/// The test character's bones: name, parent, translation from the parent.
const CHARACTER: [(&str, Option<u16>, [f32; 3]); 9] = [
    ("hips", None, [0.0, 1.0, 0.0]),
    ("spine", Some(0), [0.0, 0.3, 0.0]),
    ("upper_arm", Some(1), [0.2, 0.25, 0.0]),
    ("forearm", Some(2), [0.3, 0.0, 0.0]),
    ("hand", Some(3), [0.25, 0.0, 0.0]),
    ("thigh_l", Some(0), [0.1, -0.05, 0.0]),
    ("shin_l", Some(5), [0.0, -0.45, 0.0]),
    ("thigh_r", Some(0), [-0.1, -0.05, 0.0]),
    ("shin_r", Some(7), [0.0, -0.45, 0.0]),
];
const HAND: usize = 4;

/// Bones with the given parents and offsets, a slight bind rotation each, and inverse bind
/// matrices of their bind pose.
fn bones(list: &[(&str, Option<u16>, [f32; 3])]) -> Vec<Bone> {
    let mut bones: Vec<Bone> = list
        .iter()
        .enumerate()
        .map(|(i, &(name, parent, t))| Bone {
            name: name.into(),
            parent,
            translation: Vec3::from(t),
            rotation: Quat::from_rotation_y(0.1 * i as f32),
            scale: Vec3::ONE,
            inverse_bind: Mat4::IDENTITY,
        })
        .collect();
    let bind: Vec<BonePose> = bones.iter().map(BonePose::bind).collect();
    let globals = bone_globals(&bones, &bind);
    for (b, g) in bones.iter_mut().zip(globals) {
        b.inverse_bind = g.inverse();
    }
    bones
}

fn skeleton(name: &str, bones: Vec<Bone>) -> Skeleton {
    Skeleton {
        mesh: name.into(),
        bones: bones.into(),
    }
}

/// The test character's walk at a time in seconds: legs and arm swing, the hand turns at
/// [`HAND_RATE`] about its own z axis.
fn walk(bones: &[Bone], t: f32) -> Arc<[BonePose]> {
    bones
        .iter()
        .map(|b| {
            let mut p = BonePose::bind(b);
            let swing = match b.name.as_str() {
                "thigh_l" | "upper_arm" => 0.6 * (6.0 * t).sin(),
                "thigh_r" => -0.6 * (6.0 * t).sin(),
                "shin_l" | "shin_r" => 0.4 * (6.0 * t).cos().abs(),
                "hips" => {
                    p.translation += Vec3::new(0.0, 0.03 * (12.0 * t).sin(), 1.4 * t);
                    0.0
                }
                _ => 0.0,
            };
            p.rotation *= Quat::from_rotation_x(swing);
            if b.name == "hand" {
                p.rotation *= Quat::from_rotation_z(HAND_RATE * t);
            }
            p
        })
        .collect()
}

/// The poses render holds in a frame after `tick` ticks.
fn tick_poses(bones: &[Bone], tick: u64) -> TickPoses {
    let at = |n: u64| walk(bones, (n as f64 * TICK) as f32);
    TickPoses {
        previous: at(tick.saturating_sub(1)),
        current: at(tick),
        teleported: false,
    }
}

/// The tick count and interpolation factor of each of `n` frames at 144 fps with 60 ticks
/// per second, from the accumulator of ENG-LOOP.
fn frames(n: usize) -> Vec<(u64, f32)> {
    let (mut acc, mut tick) = (0.0f64, 1u64);
    (0..n)
        .map(|_| {
            acc += FRAME;
            while acc >= TICK {
                acc -= TICK;
                tick += 1;
            }
            (tick, (acc / TICK) as f32)
        })
        .collect()
}

/// The hand's angle about its own z axis, relative to its parent and its bind rotation.
fn hand_angle(hand: &Mat4, forearm: &Mat4) -> f64 {
    let local = forearm.inverse() * *hand;
    let bind = Quat::from_rotation_y(0.1 * HAND as f32);
    let x = (bind.inverse() * local.transform_vector3(Vec3::X)).as_dvec3();
    x.y.atan2(x.x)
}

/// Checks that the hand turns by the same angle every frame, within 5 %.
fn assert_equal_steps(angles: &[f64]) {
    let expected = f64::from(HAND_RATE) * FRAME;
    for (i, w) in angles.windows(2).enumerate() {
        let mut step = w[1] - w[0];
        if step < -std::f64::consts::PI {
            step += std::f64::consts::TAU;
        }
        assert!(
            (step - expected).abs() <= 0.05 * expected,
            "frame {}: the hand turned {step} rad, not {expected}",
            i + 1
        );
    }
}

// req: ENG-REN-059
#[test]
fn a_hand_turning_at_a_constant_rate_turns_equally_every_frame_at_144_fps() {
    let bones = bones(&CHARACTER);
    let angles: Vec<f64> = frames(288)
        .into_iter()
        .map(|(tick, alpha)| {
            let globals = bone_globals(&bones, &tick_poses(&bones, tick).blended(alpha));
            hand_angle(&globals[HAND], &globals[HAND - 1])
        })
        .collect();
    assert_equal_steps(&angles);
}

// req: ENG-REN-059
#[test]
fn a_teleported_instance_shows_its_current_pose() {
    let bones = bones(&CHARACTER);
    let mut poses = tick_poses(&bones, 30);
    poses.previous = walk(&bones, -5.0);
    poses.teleported = true;
    for alpha in [0.0, 0.3, 0.99] {
        assert_eq!(poses.fraction(alpha), 1.0);
        assert_eq!(poses.blended(alpha), poses.current.to_vec());
    }
    poses.teleported = false;
    assert_eq!(poses.fraction(0.3), 0.3);
}

#[test]
fn rotations_blend_along_the_shortest_arc() {
    let a = Quat::from_rotation_y(0.2);
    let b = -Quat::from_rotation_y(0.6);
    let mid = slerp_shortest(a, b, 0.5);
    assert!(mid.abs_diff_eq(Quat::from_rotation_y(0.4), 1e-5));
    let far = slerp_shortest(Quat::IDENTITY, Quat::from_rotation_y(2.0), 0.25);
    assert!(far.abs_diff_eq(Quat::from_rotation_y(0.5), 1e-5));
}

/// The test coat: some of the character's bones, in another order, with the character's bind
/// pose, and vertices around the hips and legs, each between two bones.
fn coat(character: &[Bone]) -> (Vec<Bone>, Vec<Vertex>) {
    let names = ["thigh_r", "spine", "hips", "shin_l", "thigh_l", "shin_r"];
    let coat: Vec<Bone> = names
        .iter()
        .map(|n| {
            let mut b = character.iter().find(|b| b.name == *n).unwrap().clone();
            b.parent = None;
            b
        })
        .collect();
    let pairs = [(2u16, 1u16), (4, 2), (0, 2), (3, 4), (5, 0)];
    let mut vertices = Vec::new();
    for (k, &(a, b)) in pairs.iter().enumerate() {
        for i in 0..40 {
            let f = i as f32 / 40.0;
            let angle = f * std::f32::consts::TAU;
            vertices.push(Vertex {
                position: Vec3::new(
                    0.25 * angle.cos(),
                    1.3 - 0.2 * k as f32 - 0.1 * f,
                    0.25 * angle.sin(),
                ),
                normal: Vec3::new(angle.cos(), 0.0, angle.sin()),
                uv: Vec2::ZERO,
                joints: [a, b, 0, 0],
                weights: [1.0 - 0.5 * f, 0.5 * f, 0.0, 0.0],
                sway: 0.0,
            });
        }
    }
    (coat, vertices)
}

/// Where skinning a coat vertex as part of the character's own mesh puts it.
fn skinned_as_character(v: &Vertex, map: &[u16], character: &[Bone], globals: &[Mat4]) -> Vec3 {
    let mut own = *v;
    own.joints = v.joints.map(|j| map[usize::from(j)]);
    skin_vertex(&own, &skin_matrices(globals, character, None)).0
}

// req: ENG-REN-028
#[test]
fn a_worn_coat_with_its_own_bone_order_deforms_with_the_wearers_pose() {
    let character = bones(&CHARACTER);
    let (coat_bones, vertices) = coat(&character);
    let map = bind_worn(
        &skeleton("coat.glb", coat_bones.clone()),
        &skeleton("character.glb", character.clone()),
    )
    .unwrap();
    assert_eq!(&*map, &[7, 1, 0, 6, 5, 8]);
    for (tick, alpha) in frames(144) {
        let globals = bone_globals(&character, &tick_poses(&character, tick).blended(alpha));
        let skin = skin_matrices(&globals, &coat_bones, Some(&map));
        for v in &vertices {
            let worn = skin_vertex(v, &skin).0;
            let own = skinned_as_character(v, &map, &character, &globals);
            assert!(worn.distance(own) < 0.001, "{worn} against {own}");
        }
    }
}

// req: ENG-REN-028, ENG-REN-059
#[test]
#[ignore = "device: GPU"]
fn the_skinning_pass_blends_poses_and_deforms_a_worn_coat_like_the_cpu() {
    let mut gpu = gpu();
    let mut pass = Skinning::new(&mut gpu);
    let character = bones(&CHARACTER);
    let (coat_bones, vertices) = coat(&character);
    let map = bind_worn(
        &skeleton("coat.glb", coat_bones.clone()),
        &skeleton("character.glb", character.clone()),
    )
    .unwrap();
    let mut angles = Vec::new();
    for (tick, alpha) in frames(150) {
        let poses = tick_poses(&character, tick);
        let mut input = SkinInput::default();
        // A static prop first, so the character's bones and vertices don't start at 0.
        let prop = input.add_skeleton(&coat_bones, None, alpha);
        input.add_mesh(&vertices[..7], &coat_bones, prop, None);
        let first = input.add_skeleton(&character, Some(&poses), alpha);
        let out = input.add_mesh(&vertices, &coat_bones, first, Some(&map));
        pass.run(&mut gpu, &input);

        let floats = read_f32(
            &mut gpu,
            pass.globals().unwrap(),
            input.bones() as usize * 16,
        );
        let gpu_globals: Vec<Mat4> = floats
            .as_chunks::<16>()
            .0
            .iter()
            .map(Mat4::from_cols_array)
            .collect();
        let globals = bone_globals(&character, &poses.blended(alpha));
        let first = first as usize;
        angles.push(hand_angle(
            &gpu_globals[first + HAND],
            &gpu_globals[first + HAND - 1],
        ));

        let skin = skin_matrices(&globals, &coat_bones, Some(&map));
        let floats = read_f32(
            &mut gpu,
            pass.skinned().unwrap(),
            input.vertices() as usize * 8,
        );
        let skinned = floats.as_chunks::<8>().0;
        for (i, v) in vertices.iter().enumerate() {
            let s = skinned[out as usize + i];
            let expected = skin_vertex(v, &skin).0;
            let got = Vec3::new(s[0], s[1], s[2]);
            assert!(
                got.distance(expected) < 0.001,
                "vertex {i}: {got} against {expected}"
            );
        }
    }
    assert_equal_steps(&angles);

    // A teleported character shows its current pose.
    let mut poses = tick_poses(&character, 40);
    poses.previous = walk(&character, -5.0);
    poses.teleported = true;
    let mut input = SkinInput::default();
    input.add_skeleton(&character, Some(&poses), 0.5);
    pass.run(&mut gpu, &input);
    let floats = read_f32(&mut gpu, pass.globals().unwrap(), character.len() * 16);
    let expected = bone_globals(&character, &poses.current);
    for (g, e) in floats.as_chunks::<16>().0.iter().zip(&expected) {
        let g = Mat4::from_cols_array(g);
        assert!(g.abs_diff_eq(*e, 1e-4), "{g} against {e}");
    }
    assert_no_gpu_errors(&gpu);
}

fn scene_with(character: &[Bone], helmet: Vec<Bone>) -> (Scene, InstanceHandleAndHelmet) {
    let mut scene = Scene::new();
    let info = MeshInfo {
        bounds: Sphere {
            center: Vec3::Y,
            radius: 1.0,
        },
        levels: 1,
        parts: 1,
        uv_density: 1.0,
    };
    let body_mesh = scene.add_mesh(info);
    let helmet_mesh = scene.add_mesh(info);
    assert!(scene.set_skeleton(body_mesh, skeleton("character.glb", character.to_vec())));
    assert!(scene.set_skeleton(helmet_mesh, skeleton("helmet.glb", helmet)));
    let at = Affine3A::from_translation(Vec3::new(0.0, 0.0, -5.0));
    let body = scene.add_instance(MeshInstance {
        mesh: body_mesh,
        transform: at,
        max_draw_distance: None,
        casts_shadows: true,
        skinned: true,
        wears: None,
        hidden: Arc::from([]),
        materials: Arc::from([]),
    });
    let helmet = scene.add_instance(MeshInstance {
        mesh: helmet_mesh,
        wears: Some(body),
        ..scene.instance(body).unwrap().clone()
    });
    (scene, (body, helmet))
}

type InstanceHandleAndHelmet = (crate::InstanceHandle, crate::InstanceHandle);

// req: ENG-REN-047
#[test]
fn a_worn_helmet_with_a_bone_the_wearer_lacks_isnt_drawn_and_one_error_names_it() {
    let character = bones(&CHARACTER);
    let helmet = bones(&[
        ("spine", None, [0.0, 1.3, 0.0]),
        ("visor", Some(0), [0.0, 0.3, 0.1]),
    ]);
    let (mut scene, (body, worn)) = scene_with(&character, helmet);
    let settings = GraphicsSettings::preset_values(Preset::High, true);
    let mut errors = Vec::new();
    for _ in 0..3 {
        let out = scene.prepare(16.0 / 9.0, &settings);
        assert!(out.main.iter().all(|d| d.instance != worn));
        assert!(out.main.iter().any(|d| d.instance == body));
        assert!(out.skinned.iter().all(|s| s.instance != worn));
        errors.extend(out.errors);
    }
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("helmet.glb") && errors[0].contains("visor"));
}

#[test]
fn a_worn_helmet_whose_bones_match_is_drawn_with_the_wearers_skeleton() {
    let character = bones(&CHARACTER);
    let helmet = bones(&[
        ("hand", None, [0.0, 1.3, 0.0]),
        ("spine", Some(0), [0.0, 0.3, 0.1]),
    ]);
    let (mut scene, (body, worn)) = scene_with(&character, helmet);
    let settings = GraphicsSettings::preset_values(Preset::High, true);
    let out = scene.prepare(16.0 / 9.0, &settings);
    assert!(out.errors.is_empty());
    assert!(out.main.iter().any(|d| d.instance == worn));
    let s = out.skinned.iter().find(|s| s.instance == worn).unwrap();
    assert_eq!(s.skeleton, body);
    assert_eq!(s.bones.as_deref(), Some(&[4u16, 1][..]));
}
