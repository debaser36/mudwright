//! Shadow maps drawn on the GPU and sampled by opaque shading.

use std::sync::Arc;

use mudwright_core::math::{Affine3A, Quat, Vec2, Vec3, Vec4};

use crate::gpu::Gpu;
use crate::material::{Material, MaterialHandle};
use crate::mesh::{Level, MeshData, MeshNode, Primitive, Vertex};
use crate::opaque::view_proj;
use crate::passes::Passes;
use crate::prepare::Prepared;
use crate::scene::{LightShape, LocalLight, MeshInstance, Scene};
use crate::settings::GraphicsSettings;
use crate::sky::{SkyParams, TimeOfDay};
use crate::testing::{assert_no_gpu_errors, gpu, read_f16};

const OUTPUT: (u32, u32) = (640, 360);
const ASPECT: f32 = 640.0 / 360.0;
/// How far a shadow's outline may lie from the expected one, in meters.
const TOLERANCE: f32 = 0.05;

fn settings(local: u8) -> GraphicsSettings {
    GraphicsSettings {
        render_scale: 100,
        shadowed_local_lights: local,
        ..GraphicsSettings::default()
    }
}

/// A mesh of one primitive from quads, each facing the side its corners turn
/// counterclockwise toward.
fn mesh(quads: &[[Vec3; 4]]) -> MeshData {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for q in quads {
        let normal = (q[1] - q[0]).cross(q[2] - q[0]).normalize();
        let first = u32::try_from(vertices.len()).unwrap();
        for p in q {
            vertices.push(Vertex {
                position: *p,
                normal,
                uv: Vec2::ZERO,
                ..Vertex::default()
            });
        }
        indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
    }
    let points = quads.iter().flatten();
    let bounds_min = points.clone().fold(Vec3::INFINITY, |a, &p| a.min(p));
    let bounds_max = points.fold(Vec3::NEG_INFINITY, |a, &p| a.max(p));
    MeshData {
        nodes: vec![MeshNode {
            name: String::new(),
            parent: None,
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: 1.0,
        }],
        primitives: vec![Primitive {
            name: "shape".into(),
            node: 0,
            skinned: false,
            material: None,
            levels: vec![Level { vertices, indices }],
        }],
        bounds_min,
        bounds_max,
        ..MeshData::default()
    }
}

/// The 6 outward faces of a box.
fn box_quads(min: Vec3, max: Vec3) -> Vec<[Vec3; 4]> {
    let center = (min + max) * 0.5;
    let corner = |x: bool, y: bool, z: bool| {
        Vec3::new(
            if x { max.x } else { min.x },
            if y { max.y } else { min.y },
            if z { max.z } else { min.z },
        )
    };
    let faces = [
        [(1, 0, 0), (1, 1, 0), (1, 1, 1), (1, 0, 1)],
        [(0, 0, 0), (0, 1, 0), (0, 1, 1), (0, 0, 1)],
        [(0, 1, 0), (1, 1, 0), (1, 1, 1), (0, 1, 1)],
        [(0, 0, 0), (1, 0, 0), (1, 0, 1), (0, 0, 1)],
        [(0, 0, 1), (1, 0, 1), (1, 1, 1), (0, 1, 1)],
        [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)],
    ];
    faces
        .iter()
        .map(|f| {
            let mut q = f.map(|(x, y, z)| corner(x == 1, y == 1, z == 1));
            let normal = (q[1] - q[0]).cross(q[2] - q[0]);
            let mid = (q[0] + q[2]) * 0.5;
            if normal.dot(mid - center) < 0.0 {
                q.reverse();
            }
            q
        })
        .collect()
}

/// A square floor of side `side` at height 0, facing up.
fn floor_quad(side: f32) -> [Vec3; 4] {
    let s = side * 0.5;
    [
        Vec3::new(-s, 0.0, -s),
        Vec3::new(-s, 0.0, s),
        Vec3::new(s, 0.0, s),
        Vec3::new(s, 0.0, -s),
    ]
}

struct World {
    gpu: Gpu,
    passes: Passes,
    scene: Scene,
    grey: MaterialHandle,
}

impl World {
    fn new() -> Self {
        let mut gpu = gpu();
        let passes = Passes::new(&mut gpu);
        let mut scene = Scene::new();
        let grey = scene.add_material(Material {
            base_color: Vec4::new(0.5, 0.5, 0.5, 1.0),
            metallic: 0.0,
            roughness: 1.0,
            ..Material::default()
        });
        Self {
            gpu,
            passes,
            scene,
            grey,
        }
    }

    /// Adds a shadow-casting instance of new geometry at `at`.
    fn add(&mut self, data: &MeshData, at: Vec3) {
        let mesh = self.scene.add_mesh(data.info());
        self.passes.upload_mesh(&mut self.gpu, mesh, data);
        self.scene.add_instance(MeshInstance {
            mesh,
            transform: Affine3A::from_translation(at),
            max_draw_distance: None,
            casts_shadows: true,
            skinned: false,
            wears: None,
            hidden: Arc::from([]),
            materials: Arc::from([self.grey]),
        });
    }

    /// Prepares a frame, lets `adjust` change it, draws it, and returns the 3D image's red
    /// channel before post-processing.
    fn draw(
        &mut self,
        settings: &GraphicsSettings,
        adjust: impl FnOnce(&mut Prepared),
    ) -> Vec<f32> {
        let mut prepared = self.scene.prepare(ASPECT, settings);
        adjust(&mut prepared);
        self.gpu.begin_frame();
        self.passes
            .draw_world(&mut self.gpu, &self.scene, &prepared, OUTPUT, settings, 0);
        let image = self.passes.image().unwrap().clone();
        let rgba = read_f16(&mut self.gpu, &image, 4);
        assert_no_gpu_errors(&self.gpu);
        rgba.chunks(4).map(|p| p[0]).collect()
    }

    /// The world ray through the center of pixel `(x, y)`.
    fn ray(&self, x: u32, y: u32) -> (Vec3, Vec3) {
        let c = &self.scene.camera;
        let t = (c.fov_y * 0.5).tan();
        let u = ((x as f32 + 0.5) / OUTPUT.0 as f32 * 2.0 - 1.0) * t * ASPECT;
        let v = (1.0 - (y as f32 + 0.5) / OUTPUT.1 as f32 * 2.0) * t;
        (c.position, (c.rotation * Vec3::new(u, v, -1.0)).normalize())
    }

    /// The pixel that shows world point `p`.
    fn pixel(&self, p: Vec3) -> usize {
        let clip = view_proj(&self.scene.camera, ASPECT) * p.extend(1.0);
        let ndc = clip.truncate() / clip.w;
        let x = ((ndc.x * 0.5 + 0.5) * OUTPUT.0 as f32) as usize;
        let y = ((0.5 - ndc.y * 0.5) * OUTPUT.1 as f32) as usize;
        y * OUTPUT.0 as usize + x
    }
}

/// Where a ray enters a box, if it hits it.
fn hits(origin: Vec3, dir: Vec3, min: Vec3, max: Vec3) -> Option<f32> {
    let inv = dir.recip();
    let a = (min - origin) * inv;
    let b = (max - origin) * inv;
    let enter = a.min(b).max_element();
    let exit = a.max(b).min_element();
    (exit >= enter.max(0.0)).then_some(enter.max(0.0))
}

/// Checks the directional light's shadow on the ground within 10 m of the camera against the
/// boxes that cast it: every pixel that shows shadow lies in the shadow of the boxes grown by
/// [`TOLERANCE`], and every lit one outside the shadow of the boxes shrunk by it. Returns the
/// shadowed and lit pixels counted.
fn check_outline(world: &World, image: &[f32], boxes: &[(Vec3, Vec3)], toward: Vec3) -> (u32, u32) {
    let grow = Vec3::splat(TOLERANCE);
    let shadowed_by = |p: Vec3, d: f32| {
        boxes
            .iter()
            .any(|&(min, max)| hits(p, toward, min - grow * d, max + grow * d).is_some())
    };
    let (lit_level, dark_level) = levels(image);
    let threshold = (lit_level + dark_level) * 0.5;
    let (mut shadowed, mut lit) = (0, 0);
    for y in 0..OUTPUT.1 {
        for x in 0..OUTPUT.0 {
            let (origin, dir) = world.ray(x, y);
            if dir.y >= 0.0 {
                continue;
            }
            let t = -origin.y / dir.y;
            let ground = origin + dir * t;
            let on_box = boxes.iter().any(|&(min, max)| {
                hits(origin, dir, min - grow, max + grow).is_some_and(|b| b < t)
            });
            if on_box || ground.distance(origin) > 10.0 {
                continue;
            }
            let value = image[(y * OUTPUT.0 + x) as usize];
            if value < threshold {
                assert!(
                    shadowed_by(ground, 1.0),
                    "shadow at {ground} lies outside the outline"
                );
                shadowed += 1;
            } else {
                assert!(
                    !shadowed_by(ground, -1.0),
                    "light at {ground} lies inside the outline"
                );
                lit += 1;
            }
        }
    }
    (shadowed, lit)
}

/// The image's brightest and darkest values.
fn levels(image: &[f32]) -> (f32, f32) {
    let lit = image.iter().copied().fold(0.0, f32::max);
    let dark = image
        .iter()
        .copied()
        .filter(|&v| v > 0.0)
        .fold(f32::MAX, f32::min);
    (lit, dark)
}

/// A camera at `eye` facing horizontally along `forward`, tilted down by `pitch` radians.
fn facing(forward: Vec3, pitch: f32) -> Quat {
    let yaw = (-forward.x).atan2(-forward.z);
    Quat::from_rotation_y(yaw) * Quat::from_rotation_x(-pitch)
}

// req: ENG-REN-004
#[test]
#[ignore = "device: GPU"]
fn a_cube_at_noon_casts_the_expected_shadow() {
    let mut world = World::new();
    world.scene.time = TimeOfDay {
        day: 0,
        fraction: 0.5,
    };
    world.add(&mesh(&[floor_quad(60.0)]), Vec3::ZERO);
    let (min, max) = (Vec3::new(-0.5, 0.0, -0.5), Vec3::new(0.5, 1.0, 0.5));
    world.add(&mesh(&box_quads(min, max)), Vec3::ZERO);
    let toward = world
        .scene
        .sky
        .state(world.scene.time)
        .light
        .unwrap()
        .toward;
    // Looking down at the cube from the side, across the shadow's direction.
    let along = Vec3::new(-toward.x, 0.0, -toward.z).normalize();
    let side = along.cross(Vec3::Y).normalize();
    world.scene.camera.position = Vec3::new(0.0, 4.0, 0.0) + side * 4.0;
    world.scene.camera.rotation = facing(-side, 45f32.to_radians());

    let image = world.draw(&settings(4), |_| {});
    let (shadowed, lit) = check_outline(&world, &image, &[(min, max)], toward);
    assert!(shadowed > 500, "{shadowed} pixels show the shadow");
    assert!(lit > 10_000, "{lit} pixels show lit ground");
}

// req: ENG-REN-041
#[test]
#[ignore = "device: GPU"]
fn a_tree_behind_the_camera_casts_its_shadow_into_the_view() {
    let mut world = World::new();
    // A region whose noon sun stands 30° high, so a 15 m tree's shadow reaches 26 m.
    world.scene.sky = SkyParams {
        sun_elevation: 30f64.to_radians(),
        ..SkyParams::default()
    };
    world.scene.time = TimeOfDay {
        day: 0,
        fraction: 0.5,
    };
    let toward = world
        .scene
        .sky
        .state(world.scene.time)
        .light
        .unwrap()
        .toward;
    let along = Vec3::new(-toward.x, 0.0, -toward.z).normalize();
    world.scene.camera.position = Vec3::new(0.0, 2.0, 0.0);
    world.scene.camera.rotation = facing(along, 30f32.to_radians());
    world.add(&mesh(&[floor_quad(200.0)]), Vec3::ZERO);
    // A trunk and a canopy, 20 m behind the camera.
    let base = -along * 20.0;
    let trunk = (Vec3::new(-0.2, 0.0, -0.2), Vec3::new(0.2, 12.0, 0.2));
    let canopy = (Vec3::new(-1.5, 12.0, -1.5), Vec3::new(1.5, 15.0, 1.5));
    let mut quads = box_quads(trunk.0, trunk.1);
    quads.extend(box_quads(canopy.0, canopy.1));
    world.add(&mesh(&quads), base);

    let mut main_draws = 0;
    let image = world.draw(&settings(4), |p| main_draws = p.main.len());
    assert_eq!(main_draws, 1, "only the ground is in the main view");
    let boxes = [trunk, canopy].map(|(min, max)| (min + base, max + base));
    let (shadowed, lit) = check_outline(&world, &image, &boxes, toward);
    assert!(
        shadowed > 2_000,
        "{shadowed} pixels show the canopy's shadow"
    );
    assert!(lit > 10_000, "{lit} pixels show lit ground");
}

fn torch(at: Vec3) -> LocalLight {
    LocalLight {
        position: at,
        shape: LightShape::Point,
        color: Vec3::ONE,
        intensity: 100.0,
        range: 3.0,
        casts_shadows: true,
        area: Arc::from("test"),
    }
}

// req: ENG-REN-005
#[test]
#[ignore = "device: GPU"]
fn the_n_nearest_marked_torches_cast_shadows() {
    let mut world = World::new();
    world.add(&mesh(&[floor_quad(100.0)]), Vec3::new(20.0, 0.0, 0.0));
    // 6 torches 8 m apart, each 1.5 m up beside a 1 m wall that shadows the floor behind it.
    let xs: Vec<f32> = (0..6u8).map(|i| 8.0 * f32::from(i)).collect();
    for &x in &xs {
        world.scene.add_light(torch(Vec3::new(x, 1.5, 0.0)));
        let wall = [
            Vec3::new(-0.5, 0.0, 0.5),
            Vec3::new(0.5, 0.0, 0.5),
            Vec3::new(0.5, 1.0, 0.5),
            Vec3::new(-0.5, 1.0, 0.5),
        ];
        world.add(&mesh(&[wall]), Vec3::new(x, 0.0, 0.0));
    }
    world.scene.camera.rotation = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
    // At night: only the torches light the floor.
    let night = |p: &mut Prepared| {
        p.sky.light = None;
        p.cascades.clear();
    };
    let shadows = |world: &mut World, camera_x: f32, n: u8| -> Vec<bool> {
        world.scene.camera.position = Vec3::new(camera_x, 35.0, 0.0);
        let image = world.draw(&settings(n), night);
        xs.iter()
            .map(|&x| {
                let behind = image[world.pixel(Vec3::new(x, 0.0, 1.0))];
                let front = image[world.pixel(Vec3::new(x, 0.0, -1.0))];
                assert!(front > 0.0, "the torch at {x} m lights the floor");
                assert!(
                    behind < 0.2 * front || behind > 0.7 * front,
                    "a shadow is either there or not: {behind} against {front}"
                );
                behind < 0.2 * front
            })
            .collect()
    };
    // From above x = 10 m, the torches at 8, 16, 0, and 24 m are nearest, in that order.
    let near = [false, true, true, false, false, false];
    assert_eq!(shadows(&mut world, 10.0, 2), near);
    let near = [true, true, true, true, false, false];
    assert_eq!(shadows(&mut world, 10.0, 4), near);
    assert_eq!(shadows(&mut world, 10.0, 0), [false; 6]);
    assert_eq!(shadows(&mut world, 10.0, 4), near);
    // Above x = 30 m, the torches at 32 and 40 m are more than 10 % nearer than those at
    // 0 and 8 m.
    let near = [false, false, true, true, true, true];
    assert_eq!(shadows(&mut world, 30.0, 4), near, "within one frame");
}

// req: ENG-REN-005
#[test]
#[ignore = "device: GPU"]
fn a_shadowed_spot_light_casts_a_shadow() {
    let mut world = World::new();
    world.add(&mesh(&[floor_quad(20.0)]), Vec3::ZERO);
    let block = (Vec3::new(-0.25, 0.0, -0.25), Vec3::new(0.25, 1.5, 0.25));
    world.add(
        &mesh(&box_quads(block.0, block.1)),
        Vec3::new(1.0, 0.0, 0.0),
    );
    world.scene.add_light(LocalLight {
        shape: LightShape::Spot {
            direction: Vec3::NEG_Y,
            inner: 0.6,
            outer: 0.9,
        },
        range: 6.0,
        ..torch(Vec3::new(0.0, 3.0, 0.0))
    });
    world.scene.camera.rotation = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
    world.scene.camera.position = Vec3::new(0.0, 10.0, 0.0);
    let night = |p: &mut Prepared| {
        p.sky.light = None;
        p.cascades.clear();
    };
    // The block, 1 m off the spot's axis and half as high as the light, shadows the floor
    // from 1.25 m to 2.5 m out; its mirror image across the axis is lit.
    let shadowed = world.pixel(Vec3::new(1.8, 0.0, 0.0));
    let mirrored = world.pixel(Vec3::new(-1.8, 0.0, 0.0));
    let image = world.draw(&settings(1), night);
    assert!(image[mirrored] > 0.0);
    assert!(
        image[shadowed] < 0.2 * image[mirrored],
        "shadowed with N = 1"
    );
    let image = world.draw(&settings(0), night);
    assert!(
        (image[shadowed] - image[mirrored]).abs() < 0.05 * image[mirrored],
        "lit with N = 0"
    );
}
