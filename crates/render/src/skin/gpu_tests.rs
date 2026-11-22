//! The skinning pass recorded in the frame, fed from the prepared skinned instances, and the
//! passes drawing its output.

use std::sync::Arc;

use mudwright_core::math::{Affine3A, Mat4, Quat, Vec2, Vec3, Vec4};

use super::tests::{
    CHARACTER, HAND, assert_equal_steps, bones, coat, frames, hand_angle, skeleton,
    skinned_as_character, tick_poses, walk,
};
use super::*;
use crate::draw2d::{DrawList2d, Rect2d, Texture2d};
use crate::frame::{PreviewInstance, PreviewLight, PreviewView};
use crate::gpu::Gpu;
use crate::material::{AlphaMode, Material, MaterialHandle};
use crate::mesh::{Level, MeshData, MeshNode, Primitive};
use crate::passes::Passes;
use crate::scene::{InstanceHandle, MeshHandle, MeshInstance, Scene};
use crate::settings::{AntiAliasing, GraphicsSettings};
use crate::sky::TimeOfDay;
use crate::testing::{assert_no_gpu_errors, gpu, read_f16, read_f32, read_rgba8};
use crate::view::Camera;

const OUTPUT: (u32, u32) = (320, 180);
/// The floats of a skinned vertex.
const FLOATS: usize = 9;

fn settings() -> GraphicsSettings {
    GraphicsSettings {
        render_scale: 100,
        anti_aliasing: AntiAliasing::Off,
        ..GraphicsSettings::default()
    }
}

/// A mesh of one primitive whose vertices form triangles in order; skinned with `bones`
/// unless they are empty.
fn mesh_data(vertices: Vec<Vertex>, bones: Vec<Bone>) -> MeshData {
    let count = u32::try_from(vertices.len() / 3 * 3).unwrap();
    let points = vertices.iter().map(|v| v.position);
    let bounds_min = points.clone().fold(Vec3::INFINITY, Vec3::min);
    let bounds_max = points.fold(Vec3::NEG_INFINITY, Vec3::max);
    MeshData {
        nodes: vec![MeshNode {
            name: String::new(),
            parent: None,
            // A skinned primitive's node doesn't place it.
            translation: Vec3::new(0.0, if bones.is_empty() { 0.0 } else { 5.0 }, 0.0),
            rotation: Quat::IDENTITY,
            scale: 1.0,
        }],
        primitives: vec![Primitive {
            name: "body".into(),
            node: 0,
            skinned: !bones.is_empty(),
            material: None,
            levels: vec![Level {
                vertices,
                indices: (0..count).collect(),
            }],
        }],
        bones,
        bounds_min,
        bounds_max,
        ..MeshData::default()
    }
}

fn add_mesh(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene, data: &MeshData) -> MeshHandle {
    let mesh = scene.add_mesh(data.info());
    passes.upload_mesh(gpu, mesh, data);
    mesh
}

fn skinned_instance(
    mesh: MeshHandle,
    at: Vec3,
    wears: Option<InstanceHandle>,
    material: Option<MaterialHandle>,
) -> MeshInstance {
    MeshInstance {
        mesh,
        transform: Affine3A::from_translation(at),
        max_draw_distance: None,
        casts_shadows: true,
        skinned: true,
        wears,
        hidden: Arc::from([]),
        materials: material.map_or(Arc::from([]), |m| Arc::from([m])),
    }
}

/// Prepares and draws a frame of `scene`.
fn draw(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene) {
    let s = settings();
    let prepared = scene.prepare(OUTPUT.0 as f32 / OUTPUT.1 as f32, &s);
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, OUTPUT, &s, 0);
}

/// The positions of `count` skinned vertices from `first` in `buffer`.
fn positions(gpu: &mut Gpu, buffer: &wgpu::Buffer, first: u32, count: usize) -> Vec<Vec3> {
    let first = first as usize;
    let floats = read_f32(gpu, buffer, (first + count) * FLOATS);
    floats.as_chunks::<FLOATS>().0[first..]
        .iter()
        .map(|v| Vec3::new(v[0], v[1], v[2]))
        .collect()
}

/// The bone transforms the last frame's skinning pass built.
fn gpu_globals(gpu: &mut Gpu, passes: &Passes, bones: usize) -> Vec<Mat4> {
    let buffer = passes.opaque().skinning().globals().unwrap().clone();
    read_f32(gpu, &buffer, bones * 16)
        .as_chunks::<16>()
        .0
        .iter()
        .map(Mat4::from_cols_array)
        .collect()
}

// req: ENG-REN-028, ENG-REN-059
#[test]
#[ignore = "device: GPU"]
fn each_frame_skins_a_character_and_its_worn_coat_with_the_blended_pose() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let character = bones(&CHARACTER);
    let (coat_bones, vertices) = coat(&character);
    let map = bind_worn(
        &skeleton("coat.glb", coat_bones.clone()),
        &skeleton("character.glb", character.clone()),
    )
    .unwrap();
    // The character's own mesh: the coat's geometry, skinned to the character's bones.
    let body_vertices: Vec<Vertex> = vertices
        .iter()
        .map(|v| Vertex {
            joints: v.joints.map(|j| map[usize::from(j)]),
            ..*v
        })
        .collect();
    let mut scene = Scene::new();
    let body_data = mesh_data(body_vertices, character.clone());
    let coat_data = mesh_data(vertices.clone(), coat_bones.clone());
    let body_mesh = add_mesh(&mut gpu, &mut passes, &mut scene, &body_data);
    let coat_mesh = add_mesh(&mut gpu, &mut passes, &mut scene, &coat_data);
    scene.set_skeleton(body_mesh, skeleton("character.glb", character.clone()));
    scene.set_skeleton(coat_mesh, skeleton("coat.glb", coat_bones));
    // A character in its bind pose first, so the worn coat's bones and vertices don't start
    // at 0.
    let other = scene.add_instance(skinned_instance(
        body_mesh,
        Vec3::new(1.5, 0.0, -5.0),
        None,
        None,
    ));
    let at = Vec3::new(0.0, 0.0, -5.0);
    let body = scene.add_instance(skinned_instance(body_mesh, at, None, None));
    let worn = scene.add_instance(skinned_instance(coat_mesh, at, Some(body), None));

    let bones_in_frame = 2 * CHARACTER.len();
    let mut angles = Vec::new();
    let mut last: Option<Vec<Vec3>> = None;
    for (tick, alpha) in frames(150) {
        let poses = tick_poses(&character, tick);
        scene.set_poses(body, poses.clone());
        scene.interpolation = alpha;
        draw(&mut gpu, &mut passes, &mut scene);

        // The wearer's skeleton: the frame's second, after the other character's.
        let globals = gpu_globals(&mut gpu, &passes, bones_in_frame);
        let blended = bone_globals(&character, &poses.blended(alpha));
        let body_globals = &globals[CHARACTER.len()..];
        for (g, e) in body_globals.iter().zip(&blended) {
            assert!(g.abs_diff_eq(*e, 1e-4), "{g} against {e}");
        }
        angles.push(hand_angle(&body_globals[HAND], &body_globals[HAND - 1]));

        // Every coat vertex within 1 mm of skinning it as part of the wearer.
        let opaque = passes.opaque();
        let range = opaque.skin_range(worn, 0).unwrap();
        let output = opaque.skinning().output().unwrap().clone();
        let previous = opaque.skinning().previous().cloned();
        let coat_now = positions(&mut gpu, &output, range.first, vertices.len());
        for (i, (v, got)) in vertices.iter().zip(&coat_now).enumerate() {
            let expected = skinned_as_character(v, &map, &character, &blended);
            assert!(
                got.distance(expected) < 0.001,
                "vertex {i}: {got} against {expected}"
            );
        }
        // The previous frame's skinned positions stay readable for motion vectors.
        if let Some(last) = &last {
            let at = range
                .previous
                .expect("the previous frame deformed the coat too");
            let kept = positions(&mut gpu, &previous.unwrap(), at, vertices.len());
            assert_eq!(&kept, last);
        }
        last = Some(coat_now);
    }
    assert_equal_steps(&angles);

    // A teleported character shows its current pose, and its worn coat starts its motion
    // vectors afresh, while the other character keeps them.
    let mut poses = tick_poses(&character, 40);
    poses.previous = walk(&character, -5.0);
    poses.teleported = true;
    scene.set_poses(body, poses.clone());
    scene.interpolation = 0.5;
    scene.teleport_instance(body);
    draw(&mut gpu, &mut passes, &mut scene);
    let globals = gpu_globals(&mut gpu, &passes, bones_in_frame);
    let expected = bone_globals(&character, &poses.current);
    for (g, e) in globals[CHARACTER.len()..].iter().zip(&expected) {
        assert!(g.abs_diff_eq(*e, 1e-4), "{g} against {e}");
    }
    let opaque = passes.opaque();
    assert_eq!(opaque.skin_range(worn, 0).unwrap().previous, None);
    assert_eq!(opaque.skin_range(body, 0).unwrap().previous, None);
    assert!(opaque.skin_range(other, 0).unwrap().previous.is_some());
    assert_no_gpu_errors(&gpu);
}

/// The outward faces of a box as triangles, each vertex weighted to bones by `weights`.
fn weighted_box(
    min: Vec3,
    max: Vec3,
    weights: impl Fn(Vec3) -> ([u16; 4], [f32; 4]),
) -> Vec<Vertex> {
    let center = (min + max) * 0.5;
    let mut out = Vec::new();
    for axis in 0..3 {
        for side in [-1.0f32, 1.0] {
            let mut normal = Vec3::ZERO;
            normal[axis] = side;
            let mut u = Vec3::ZERO;
            u[(axis + 1) % 3] = 1.0;
            // Counterclockwise seen from outside.
            let v = normal.cross(u);
            let corner = |a: f32, b: f32| {
                let p = center + (normal + u * a + v * b) * (max - min) * 0.5;
                let (joints, weights) = weights(p);
                Vertex {
                    position: p,
                    normal,
                    uv: Vec2::ZERO,
                    joints,
                    weights,
                    sway: 0.0,
                }
            };
            let quad = [
                corner(-1.0, -1.0),
                corner(1.0, -1.0),
                corner(1.0, 1.0),
                corner(-1.0, 1.0),
            ];
            out.extend([0, 1, 2, 0, 2, 3].map(|i| quad[i]));
        }
    }
    out
}

/// A posed figure: a skinned body box bending between its root and arm bones, and a worn,
/// see-through coat box on top, whose bones come in another order than the body's.
struct Figure {
    body: MeshData,
    coat: MeshData,
    body_bones: Vec<Bone>,
    map: Vec<u16>,
    poses: TickPoses,
}

impl Figure {
    fn new() -> Self {
        let body_bones = bones(&[("root", None, [0.0; 3]), ("arm", Some(0), [0.0, 1.0, 0.0])]);
        let coat_bones: Vec<Bone> = [1, 0]
            .map(|i| Bone {
                parent: None,
                ..body_bones[i].clone()
            })
            .to_vec();
        let body = weighted_box(Vec3::new(-0.3, 0.0, -0.3), Vec3::new(0.3, 1.0, 0.3), |p| {
            if p.y > 0.5 {
                ([0, 1, 0, 0], [0.5, 0.5, 0.0, 0.0])
            } else {
                ([0; 4], [1.0, 0.0, 0.0, 0.0])
            }
        });
        let coat = weighted_box(Vec3::new(-0.2, 1.0, -0.2), Vec3::new(0.2, 1.6, 0.2), |p| {
            if p.y > 1.3 {
                ([0; 4], [1.0, 0.0, 0.0, 0.0])
            } else {
                ([0, 1, 0, 0], [0.5, 0.5, 0.0, 0.0])
            }
        });
        let mut posed: Vec<BonePose> = body_bones.iter().map(BonePose::bind).collect();
        posed[0].translation += Vec3::new(0.6, 0.0, 0.0);
        posed[0].rotation *= Quat::from_rotation_y(0.8);
        posed[1].rotation *= Quat::from_rotation_z(0.7);
        let bind: Vec<BonePose> = body_bones.iter().map(BonePose::bind).collect();
        Self {
            body: mesh_data(body, body_bones.clone()),
            coat: mesh_data(coat, coat_bones),
            body_bones,
            map: vec![1, 0],
            poses: TickPoses {
                previous: bind.into(),
                current: posed.into(),
                teleported: false,
            },
        }
    }

    /// The body and coat skinned on the CPU with the pose a frame at interpolation factor 0.5
    /// shows of `poses`, as static meshes.
    fn static_meshes(&self, poses: &TickPoses) -> (MeshData, MeshData) {
        let globals = bone_globals(&self.body_bones, &poses.blended(0.5));
        let skin = |data: &MeshData, map: Option<&[u16]>| {
            let matrices = skin_matrices(&globals, &data.bones, map);
            let vertices = data.primitives[0].levels[0]
                .vertices
                .iter()
                .map(|v| {
                    let (position, normal) = skin_vertex(v, &matrices);
                    Vertex {
                        position,
                        normal,
                        ..Vertex::default()
                    }
                })
                .collect();
            mesh_data(vertices, Vec::new())
        };
        (skin(&self.body, None), skin(&self.coat, Some(&self.map)))
    }
}

/// How the scene draws the figure.
#[derive(Clone, Copy, PartialEq)]
enum Draw {
    /// Skinned, at interpolation factor 0.5.
    Skinned,
    /// Skinned, without poses: its bind pose.
    BindPose,
    /// The CPU's skinned meshes as static meshes.
    Static,
}

/// Draws the figure on a floor in the noon sun and returns the 3D image's RGBA values.
fn draw_figure(gpu: &mut Gpu, figure: &Figure, how: Draw) -> Vec<f32> {
    let mut passes = Passes::new(gpu);
    let mut scene = Scene::new();
    scene.time = TimeOfDay {
        day: 0,
        fraction: 0.55,
    };
    scene.camera.position = Vec3::new(0.0, 2.5, 0.0);
    scene.camera.rotation = Quat::from_rotation_x(-0.45);
    let grey = scene.add_material(Material {
        base_color: Vec4::new(0.5, 0.5, 0.5, 1.0),
        metallic: 0.0,
        roughness: 1.0,
        ..Material::default()
    });
    let glass = scene.add_material(Material {
        base_color: Vec4::new(0.8, 0.2, 0.1, 0.5),
        metallic: 0.0,
        roughness: 0.5,
        alpha: AlphaMode::Blend,
        ..Material::default()
    });
    let floor = weighted_box(
        Vec3::new(-20.0, -0.1, -30.0),
        Vec3::new(20.0, 0.0, 5.0),
        |_| ([0; 4], [0.0; 4]),
    );
    let floor = add_mesh(gpu, &mut passes, &mut scene, &mesh_data(floor, Vec::new()));
    let at = Vec3::new(0.0, 0.0, -4.0);
    scene.add_instance(MeshInstance {
        skinned: false,
        ..skinned_instance(floor, Vec3::ZERO, None, Some(grey))
    });
    if how == Draw::Static {
        let (body, coat) = figure.static_meshes(&figure.poses);
        for (data, material) in [(body, grey), (coat, glass)] {
            let mesh = add_mesh(gpu, &mut passes, &mut scene, &data);
            scene.add_instance(MeshInstance {
                skinned: false,
                ..skinned_instance(mesh, at, None, Some(material))
            });
        }
    } else {
        let body_mesh = add_mesh(gpu, &mut passes, &mut scene, &figure.body);
        let coat_mesh = add_mesh(gpu, &mut passes, &mut scene, &figure.coat);
        scene.set_skeleton(body_mesh, skeleton("figure.glb", figure.body.bones.clone()));
        scene.set_skeleton(coat_mesh, skeleton("coat.glb", figure.coat.bones.clone()));
        let body = scene.add_instance(skinned_instance(body_mesh, at, None, Some(grey)));
        scene.add_instance(skinned_instance(coat_mesh, at, Some(body), Some(glass)));
        if how == Draw::Skinned {
            scene.set_poses(body, figure.poses.clone());
        }
    }
    scene.interpolation = 0.5;
    draw(gpu, &mut passes, &mut scene);
    let image = passes.image().unwrap().clone();
    let rgba = read_f16(gpu, &image, 4);
    assert_no_gpu_errors(gpu);
    rgba
}

/// The share of pixels whose color differs by more than 2 %.
fn differing(a: &[f32], b: &[f32]) -> f64 {
    let pixels = a.len() / 4;
    let off = a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .filter(|(p, q)| {
            (0..3).any(|c| (p[c] - q[c]).abs() > 0.02 * p[c].abs().max(q[c].abs()) + 1e-3)
        })
        .count();
    off as f64 / pixels as f64
}

// req: ENG-REN-028, ENG-REN-059
#[test]
#[ignore = "device: GPU"]
fn every_pass_draws_a_posed_figure_and_its_worn_coat_where_the_pose_puts_them() {
    let mut gpu = gpu();
    let figure = Figure::new();
    let skinned = draw_figure(&mut gpu, &figure, Draw::Skinned);
    let reference = draw_figure(&mut gpu, &figure, Draw::Static);
    let bind_pose = draw_figure(&mut gpu, &figure, Draw::BindPose);
    // The pose moves the figure, its shadow, and the see-through coat a long way.
    let moved = differing(&bind_pose, &reference);
    assert!(
        moved > 0.02,
        "the pose changes {:.2} % of the image",
        moved * 100.0
    );
    // Prepass, shading, shadows, and the transparent pass draw the skinned vertices.
    let off = differing(&skinned, &reference);
    assert!(
        off < 0.002,
        "{:.3} % of the pixels differ from the static figure",
        off * 100.0
    );
}

/// The side of the figure's preview in pixels.
const PREVIEW: u32 = 128;

/// The share of pixels of which a channel differs by more than 3 steps of 255.
fn differing8(a: &[[u8; 4]], b: &[[u8; 4]]) -> f64 {
    let off = a
        .iter()
        .zip(b)
        .filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 3))
        .count();
    off as f64 / a.len() as f64
}

/// A frame drawing the figure in the world, posed and wearing its coat, and showing a preview
/// of `instances`; returns the preview's pixels.
fn preview_frame(
    gpu: &mut Gpu,
    passes: &mut Passes,
    scene: &mut Scene,
    instances: Vec<PreviewInstance>,
) -> Vec<[u8; 4]> {
    let view = PreviewView {
        camera: Camera {
            position: Vec3::new(0.5, 0.9, 3.0),
            ..Camera::default()
        },
        light: PreviewLight {
            direction: Vec3::new(-0.5, -1.0, -0.8),
            color: Vec3::splat(1.5),
            ambient: Vec3::splat(0.15),
        },
        instances,
        size: [PREVIEW, PREVIEW],
    };
    assert_eq!(scene.request_preview(view), Ok(0));
    let mut list = DrawList2d::new();
    let place = Rect2d::new(Vec2::ZERO, Vec2::splat(PREVIEW as f32));
    list.quad(place, Rect2d::UNIT, [255; 4], Texture2d::Preview(0));
    passes.submit_2d(list);
    draw(gpu, passes, scene);
    assert_eq!(passes.previews_drawn(), 1);
    let texture = passes.preview_texture(0).unwrap().clone();
    read_rgba8(gpu, &texture)
}

// req: ENG-REN-028, ENG-REN-059, ENG-REN-076
#[test]
#[ignore = "device: GPU"]
fn a_preview_draws_a_posed_figure_and_its_worn_coat_where_the_pose_puts_them() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = Scene::new();
    let figure = Figure::new();
    let grey = scene.add_material(Material {
        base_color: Vec4::new(0.5, 0.5, 0.5, 1.0),
        metallic: 0.0,
        roughness: 1.0,
        ..Material::default()
    });
    let glass = scene.add_material(Material {
        base_color: Vec4::new(0.8, 0.2, 0.1, 0.5),
        metallic: 0.0,
        roughness: 0.5,
        alpha: AlphaMode::Blend,
        ..Material::default()
    });
    let body = add_mesh(&mut gpu, &mut passes, &mut scene, &figure.body);
    let coat = add_mesh(&mut gpu, &mut passes, &mut scene, &figure.coat);
    scene.set_skeleton(body, skeleton("figure.glb", figure.body.bones.clone()));
    scene.set_skeleton(coat, skeleton("coat.glb", figure.coat.bones.clone()));
    // The figure in the world too, so the preview's vertices follow the world's in the frame's
    // skinned vertex buffer.
    let at = Vec3::new(0.0, 0.0, -4.0);
    let wearer = scene.add_instance(skinned_instance(body, at, None, Some(grey)));
    scene.add_instance(skinned_instance(coat, at, Some(wearer), Some(glass)));
    scene.set_poses(wearer, figure.poses.clone());
    scene.interpolation = 0.5;

    // A teleported figure: its current pose only.
    let teleported = TickPoses {
        teleported: true,
        ..figure.poses.clone()
    };
    let mut statics = Vec::new();
    for poses in [&figure.poses, &teleported] {
        let (b, c) = figure.static_meshes(poses);
        statics.push([&b, &c].map(|data| add_mesh(&mut gpu, &mut passes, &mut scene, data)));
    }
    let materials = |m: MaterialHandle| Arc::from([m]);
    let posed = |poses: Option<&TickPoses>, hidden: &[u16]| {
        vec![
            PreviewInstance {
                poses: poses.cloned(),
                hidden: Arc::from(hidden),
                ..PreviewInstance::new(body, Affine3A::IDENTITY, materials(grey))
            },
            PreviewInstance {
                wears: Some(0),
                ..PreviewInstance::new(coat, Affine3A::IDENTITY, materials(glass))
            },
        ]
    };
    let fixed = |[b, c]: [MeshHandle; 2], hidden: &[u16]| {
        vec![
            PreviewInstance {
                hidden: Arc::from(hidden),
                ..PreviewInstance::new(b, Affine3A::IDENTITY, materials(grey))
            },
            PreviewInstance::new(c, Affine3A::IDENTITY, materials(glass)),
        ]
    };
    let mut frame = |instances| preview_frame(&mut gpu, &mut passes, &mut scene, instances);

    let skinned = frame(posed(Some(&figure.poses), &[]));
    let reference = frame(fixed(statics[0], &[]));
    let bind_pose = frame(posed(None, &[]));
    let jumped = frame(posed(Some(&teleported), &[]));
    let jumped_reference = frame(fixed(statics[1], &[]));
    let coat_only = frame(posed(Some(&figure.poses), &[0]));
    let coat_reference = frame(fixed(statics[0], &[0]));

    let covered = reference.iter().filter(|p| p[3] > 0).count();
    assert!(covered > 1000, "the figure covers {covered} pixels");
    // The pose, the teleport, and hiding the body each move a good part of the image.
    for (what, a, b) in [
        ("the pose", &bind_pose, &reference),
        ("the teleport", &jumped_reference, &reference),
        ("hiding the body", &coat_reference, &reference),
    ] {
        let moved = differing8(a, b);
        assert!(
            moved > 0.02,
            "{what} changes {:.2} % of the preview",
            moved * 100.0
        );
    }
    // The skinned figure matches the one skinned on the CPU: blended by the frame's
    // interpolation factor, in its current pose once teleported, and the coat still following
    // the body's skeleton with the body hidden.
    for (what, a, b) in [
        ("the blended pose", &skinned, &reference),
        ("the teleported pose", &jumped, &jumped_reference),
        ("the coat alone", &coat_only, &coat_reference),
    ] {
        let off = differing8(a, b);
        assert!(
            off < 0.002,
            "{what}: {:.3} % of the pixels differ",
            off * 100.0
        );
    }
    assert_no_gpu_errors(&gpu);
}
