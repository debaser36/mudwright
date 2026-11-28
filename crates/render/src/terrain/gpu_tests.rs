//! The terrain drawn on the GPU: hole cells, gaps between levels of detail, the drawn surface
//! against the collision surface, lighting, and decals.

use std::f32::consts::FRAC_PI_2;
use std::sync::{Arc, OnceLock};

use mudwright_core::math::{Affine3A, Mat4, Quat, Vec3, Vec4};
use mudwright_terrain::Terrain;
use mudwright_terrain::testkit::{fractal, shaped};

use crate::gpu::Gpu;
use crate::material::Material;
use crate::opaque::tests::{instance, point, quad, settings, with_mesh};
use crate::opaque::view_proj;
use crate::passes::Passes;
use crate::scene::{Decal, InteriorVolume, Scene};
use crate::sky::{Body, TimeOfDay};
use crate::terrain::TerrainBlocks;
use crate::testing::{assert_no_gpu_errors, gpu, read_f16, read_texels};

const OUTPUT: (u32, u32) = (320, 180);

/// A flat terrain of 256 × 256 cells at 1 m spacing, centered on the origin, whose cells
/// (x, z) for which `hole` holds are holes.
fn flat(hole: impl Fn(u32, u32) -> bool) -> Terrain {
    let mut t = shaped(257, 1.0, |_, _| 0.0);
    let (cx, cz) = (t.cells_x(), t.cells_z());
    let mut bits = vec![0u8; (cx * cz).div_ceil(8) as usize];
    for z in 0..cz {
        for x in 0..cx {
            if hole(x, z) {
                let i = (z * cx + x) as usize;
                bits[i / 8] |= 1 << (i % 8);
            }
        }
    }
    if bits.iter().any(|&b| b != 0) {
        t.holes = bits;
    }
    t
}

/// ENG-TER-008's test terrain: 1 m spacing, heights from fractal noise of 50 m amplitude,
/// 1,600 cells per side.
fn noise() -> Arc<Terrain> {
    static T: OnceLock<Arc<Terrain>> = OnceLock::new();
    T.get_or_init(|| Arc::new(shaped(1601, 1.0, |c, r| fractal(c as f32, r as f32, 50.0))))
        .clone()
}

/// The ground's height under region-space (x, z): the collision surface, whose triangles
/// physics' height field shares (ENG-TER, Collision).
fn ground_y(t: &Terrain, x: f32, z: f32) -> f32 {
    t.ground_height((x - t.origin[0]) / t.spacing, (z - t.origin[1]) / t.spacing)
}

/// What a frame drew: the 3D image's RGB values before exposure, the prepass's depth, and
/// the view-projection it was drawn with.
struct Frame {
    image: Vec<[f32; 3]>,
    depth: Vec<f32>,
    view_proj: Mat4,
    size: (u32, u32),
    /// The terrain blocks it drew.
    blocks: TerrainBlocks,
}

impl Frame {
    /// The normalized device coordinates of pixel (px, py)'s center.
    fn ndc(&self, px: u32, py: u32) -> (f32, f32) {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        (
            (px as f32 + 0.5) / w * 2.0 - 1.0,
            1.0 - (py as f32 + 0.5) / h * 2.0,
        )
    }

    /// The unit direction of the view ray through pixel (px, py)'s center from `eye`.
    fn ray(&self, eye: Vec3, px: u32, py: u32) -> Vec3 {
        let (x, y) = self.ndc(px, py);
        let p = self
            .view_proj
            .inverse()
            .project_point3(Vec3::new(x, y, 0.5));
        (p - eye).normalize()
    }

    /// The point that pixel (px, py)'s depth puts on its view ray.
    fn surface(&self, px: u32, py: u32) -> Vec3 {
        let (x, y) = self.ndc(px, py);
        let d = self.depth[(py * self.size.0 + px) as usize];
        self.view_proj.inverse().project_point3(Vec3::new(x, y, d))
    }

    /// Each pixel with the point where its view ray meets the flat ground at height `y`.
    fn on_plane(&self, eye: Vec3, y: f32) -> impl Iterator<Item = (usize, Vec3)> + '_ {
        let (w, h) = self.size;
        (0..h)
            .flat_map(move |py| (0..w).map(move |px| (px, py)))
            .map(move |(px, py)| {
                let dir = self.ray(eye, px, py);
                let p = eye + dir * ((y - eye.y) / dir.y);
                ((py * w + px) as usize, p)
            })
    }
}

/// Draws one frame of `scene` at `size`, with the directional light only if `sun`.
fn draw(
    gpu: &mut Gpu,
    passes: &mut Passes,
    scene: &mut Scene,
    sun: bool,
    size: (u32, u32),
) -> Frame {
    let aspect = size.0 as f32 / size.1 as f32;
    let mut prepared = scene.prepare(aspect, &settings());
    if !sun {
        prepared.sky.light = None;
    }
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, size, &settings(), 0);
    let image = passes.image().unwrap().clone();
    let depth = passes.depth().unwrap().clone();
    let rgba = read_f16(gpu, &image, 4);
    let depth = read_texels(gpu, &depth, 4);
    Frame {
        image: rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| [p[0], p[1], p[2]])
            .collect(),
        depth: depth
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect(),
        view_proj: view_proj(&scene.camera, aspect),
        size,
        blocks: prepared.terrain,
    }
}

/// A camera at `position` looking straight down.
fn look_down(scene: &mut Scene, position: Vec3) {
    scene.camera.position = position;
    scene.camera.rotation = Quat::from_rotation_x(-FRAC_PI_2);
}

/// A camera at `position` looking along the horizontal direction `along`, pitched down by
/// `pitch` radians.
fn look_along(scene: &mut Scene, position: Vec3, along: Vec3, pitch: f32) {
    scene.camera.position = position;
    scene.camera.rotation =
        Quat::from_rotation_y((-along.x).atan2(-along.z)) * Quat::from_rotation_x(-pitch);
}

/// Sets the in-game time to noon and checks the sun is up.
fn noon(scene: &mut Scene) {
    scene.time = TimeOfDay {
        day: 0,
        fraction: 0.5,
    };
    let light = scene.prepare(1.0, &settings()).sky.light;
    assert!(
        light.is_some_and(|l| l.body == Body::Sun),
        "the sun is up at noon"
    );
}

fn changed(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter()
        .zip(b)
        .any(|(x, y)| (x - y).abs() > 1e-4 * x.abs().max(y.abs()).max(1e-3))
}

/// Checks that from `before` to `after`, every pixel whose ground point `inside` holds changed
/// and every one whose ground point `outside` holds didn't, and that both kinds exist.
fn changes_only_inside(
    before: &Frame,
    after: &Frame,
    eye: Vec3,
    ground: f32,
    inside: impl Fn(Vec3) -> bool,
    outside: impl Fn(Vec3) -> bool,
) {
    let (mut ins, mut outs) = (0, 0);
    for (i, p) in before.on_plane(eye, ground) {
        let c = changed(before.image[i], after.image[i]);
        if inside(p) {
            ins += 1;
            assert!(c, "the pixel at {p} didn't change: {:?}", before.image[i]);
        } else if outside(p) {
            outs += 1;
            assert!(
                !c,
                "the pixel at {p} changed: {:?} to {:?}",
                before.image[i], after.image[i]
            );
        }
    }
    assert!(
        ins > 100 && outs > 100,
        "{ins} pixels inside, {outs} outside"
    );
}

// req: ENG-TER-004
#[test]
#[ignore = "device: GPU"]
fn every_pixel_inside_a_hole_shows_the_mesh_beneath_it_from_10_m_and_200_m() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    // A 4 × 4 cell hole: cells 126 to 129 along each axis, from -2 m to 2 m.
    let hole = |x: u32, z: u32| (126..130).contains(&x) && (126..130).contains(&z);
    let terrain = Arc::new(flat(hole));
    let ground = terrain.sample_height(0, 0).unwrap();
    let (mut scene, mesh) = with_mesh(&mut gpu, &mut passes, &quad(10.0, 10.0));
    let green = scene.add_material(Material {
        base_color: Vec4::new(0.0, 0.0, 0.0, 1.0),
        emissive: Vec3::new(0.0, 50.0, 0.0),
        ..Material::default()
    });
    let mut desc = instance(mesh, Vec3::ZERO, green);
    desc.transform = Affine3A::from_rotation_translation(
        Quat::from_rotation_x(-FRAC_PI_2),
        Vec3::new(0.0, ground - 2.0, 0.0),
    );
    scene.add_instance(desc);
    scene.terrain = Some(terrain);
    let is_mesh = |p: [f32; 3]| p[1] > 1.0 && p[1] > 10.0 * p[0] && p[1] > 10.0 * p[2];
    for height in [10.0, 200.0] {
        let eye = Vec3::new(0.3, ground + height, -0.2);
        look_down(&mut scene, eye);
        let frame = draw(&mut gpu, &mut passes, &mut scene, false, OUTPUT);
        let (mut holes, mut ground_pixels) = (0, 0);
        for (i, p) in frame.on_plane(eye, ground) {
            let (x, z) = (p.x.abs(), p.z.abs());
            if x < 1.99 && z < 1.99 {
                holes += 1;
                assert!(
                    is_mesh(frame.image[i]),
                    "from {height} m, {p} in the hole doesn't show the mesh"
                );
            } else if x.max(z) > 2.01 && x.max(z) < 4.0 {
                ground_pixels += 1;
                assert!(
                    !is_mesh(frame.image[i]),
                    "from {height} m, {p} beside the hole shows the mesh"
                );
            }
        }
        assert!(
            holes > 0 && ground_pixels > 0,
            "from {height} m: {holes} and {ground_pixels}"
        );
    }
    assert_no_gpu_errors(&gpu);
}

// req: ENG-TER-008
#[test]
#[ignore = "device: GPU"]
fn no_pixel_along_a_60_s_path_at_12_m_s_lacks_terrain() {
    // The CPU model of the draw is checked at every frame at 60 fps (mudwright_terrain::lod);
    // the GPU draws the same path at 30 fps, every 40 cm.
    const FPS: f32 = 30.0;
    const SPEED: f32 = 12.0;
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let terrain = noise();
    let mut scene = Scene::new();
    scene.terrain = Some(terrain.clone());
    scene.view_distance = 1_000.0;
    // 40 m above the ground, pitched 55° down, so terrain fills the view from about 40 m to
    // 100 m away and more on slopes: across the finest level's range and the next.
    let yaw = 30f32.to_radians();
    let along = Vec3::new(yaw.cos(), 0.0, yaw.sin());
    let start = Vec3::new(-312.0, 0.0, -180.0);
    let mut levels = std::collections::BTreeSet::new();
    let size = (160, 90);
    for frame in 0..(60.0 * FPS) as u32 {
        let flat = start + along * (SPEED * frame as f32 / FPS);
        let eye = Vec3::new(flat.x, ground_y(&terrain, flat.x, flat.z) + 40.0, flat.z);
        look_along(&mut scene, eye, along, 55f32.to_radians());
        let drawn = draw(&mut gpu, &mut passes, &mut scene, false, size);
        // The sky draws where the prepass left the cleared depth, 0, so a pixel there is one
        // where a red clear color would show without the sky.
        let gaps = drawn.depth.iter().filter(|&&d| d <= 0.0).count();
        assert_eq!(
            gaps, 0,
            "frame {frame} at {eye} has {gaps} pixels without terrain"
        );
        let (main, _) = passes.opaque().terrain().drawn();
        assert_eq!(main.len(), drawn.blocks.main.len());
        levels.extend(drawn.blocks.main.iter().map(|b| b.level));
    }
    assert!(levels.len() >= 3, "the path drew levels {levels:?}");
    assert_no_gpu_errors(&gpu);
}

/// The distance along the ray from `eye` along unit `dir` to where it first meets the
/// collision surface, within `max` meters: marched in 2 cm steps, then bisected.
fn ray_cast(t: &Terrain, eye: Vec3, dir: Vec3, max: f32) -> Option<f32> {
    let above = |d: f32| {
        let p = eye + dir * d;
        p.y - ground_y(t, p.x, p.z)
    };
    let mut d = 0.0;
    while d < max {
        let next = d + 0.02;
        if above(next) <= 0.0 {
            let (mut lo, mut hi) = (d, next);
            for _ in 0..40 {
                let mid = 0.5 * (lo + hi);
                if above(mid) > 0.0 {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            return Some(0.5 * (lo + hi));
        }
        d = next;
    }
    None
}

// req: ENG-TER-010
#[test]
#[ignore = "device: GPU"]
fn the_drawn_surface_within_40_cells_lies_within_1_cm_of_the_collision_surface() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let terrain = noise();
    let mut scene = Scene::new();
    scene.terrain = Some(terrain.clone());
    let (x, z) = (20.0, 30.0);
    let eye = Vec3::new(x, ground_y(&terrain, x, z) + 2.0, z);
    look_along(
        &mut scene,
        eye,
        Vec3::new(0.6, 0.0, 0.8),
        35f32.to_radians(),
    );
    let frame = draw(&mut gpu, &mut passes, &mut scene, false, OUTPUT);
    let (w, h) = OUTPUT;
    let mut seed = 0x2545_f491_u32;
    let mut random = |n: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed % n
    };
    let (mut points, mut inside_cells) = (0, 0);
    for _ in 0..100_000 {
        let (px, py) = (random(w), random(h));
        let dir = frame.ray(eye, px, py);
        let Some(hit) = ray_cast(&terrain, eye, dir, 45.0) else {
            continue;
        };
        if hit > 40.0 * terrain.spacing {
            continue;
        }
        let drawn = frame.surface(px, py).distance(eye);
        assert!(
            (drawn - hit).abs() <= 0.01,
            "pixel ({px}, {py}): drawn at {drawn} m, the ray cast hits at {hit} m"
        );
        let p = eye + dir * hit;
        let g = [
            (p.x - terrain.origin[0]) / terrain.spacing,
            (p.z - terrain.origin[1]) / terrain.spacing,
        ];
        if g.iter().all(|c| (0.2..0.8).contains(&c.fract())) {
            inside_cells += 1;
        }
        points += 1;
        if points == 100 {
            break;
        }
    }
    assert_eq!(points, 100);
    assert!(
        inside_cells >= 10,
        "{inside_cells} points lie inside cells, away from samples"
    );
    assert_no_gpu_errors(&gpu);
}

// req: ENG-TER-018
#[test]
#[ignore = "device: GPU"]
fn a_point_light_and_an_interior_volume_change_the_terrain_inside_their_extent_only() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let terrain = Arc::new(flat(|_, _| false));
    let ground = terrain.sample_height(0, 0).unwrap();
    let mut scene = Scene::new();
    scene.terrain = Some(terrain);
    let eye = Vec3::new(0.0, ground + 40.0, 0.0);
    look_down(&mut scene, eye);
    let before = draw(&mut gpu, &mut passes, &mut scene, false, OUTPUT);
    // A pixel covers about 0.26 m of ground from 40 m.
    let pixel = 0.3;

    // A point light 1 m above the ground with an 8 m range lights a disk of 7.94 m radius;
    // its falloff reaches zero at the range, so the disk's rim barely changes.
    let center = Vec3::new(5.0, ground, 0.0);
    let light = scene.add_light(point(center + Vec3::Y, Vec3::ONE, 2_000.0, 8.0));
    let lit = draw(&mut gpu, &mut passes, &mut scene, false, OUTPUT);
    let radius = (8.0f32 * 8.0 - 1.0).sqrt();
    let flat_distance = |p: Vec3| Vec3::new(p.x - center.x, 0.0, p.z - center.z).length();
    changes_only_inside(
        &before,
        &lit,
        eye,
        ground,
        |p| flat_distance(p) < 0.8 * radius,
        |p| flat_distance(p) > radius + pixel,
    );
    scene.remove_light(light);

    // A 6 × 4 × 6 m volume around the ground, which reaches its full weight 1 m inside its
    // edge.
    let center = Vec3::new(-8.0, ground, 2.0);
    scene.add_volume(InteriorVolume {
        position: center,
        rotation: Quat::IDENTITY,
        size: Vec3::new(6.0, 4.0, 6.0),
        ambient_color: Vec3::new(1.0, 0.6, 0.3),
        ambient_intensity: 100.0,
        exposure_bias: 0.0,
        directional_off: false,
        entry: Arc::from("place"),
        index: 0,
    });
    let inside = draw(&mut gpu, &mut passes, &mut scene, false, OUTPUT);
    let off = |p: Vec3| (p.x - center.x).abs().max((p.z - center.z).abs());
    changes_only_inside(
        &before,
        &inside,
        eye,
        ground,
        |p| off(p) < 3.0 - pixel,
        |p| off(p) > 3.0 + pixel,
    );
    assert_no_gpu_errors(&gpu);
}

// req: ENG-TER-027
#[test]
#[ignore = "device: GPU"]
fn a_decal_changes_the_terrain_inside_its_box_only() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let terrain = Arc::new(flat(|_, _| false));
    let ground = terrain.sample_height(0, 0).unwrap();
    let mut scene = Scene::new();
    scene.terrain = Some(terrain);
    noon(&mut scene);
    let eye = Vec3::new(0.0, ground + 20.0, 0.0);
    look_down(&mut scene, eye);
    let before = draw(&mut gpu, &mut passes, &mut scene, true, OUTPUT);
    // A red 4 × 4 m decal projected straight down, 2 m deep around the ground.
    scene.add_decal(Decal {
        position: Vec3::new(1.0, ground, -1.0),
        rotation: Quat::from_rotation_x(-FRAC_PI_2),
        size: Vec3::new(4.0, 4.0, 2.0),
        base_color: Vec4::new(1.0, 0.0, 0.0, 1.0),
        ..Decal::default()
    });
    let after = draw(&mut gpu, &mut passes, &mut scene, true, OUTPUT);
    // A pixel covers about 0.13 m of ground from 20 m.
    let pixel = 0.15;
    let off = |p: Vec3| (p.x - 1.0).abs().max((p.z + 1.0).abs());
    changes_only_inside(
        &before,
        &after,
        eye,
        ground,
        |p| off(p) < 2.0 - pixel,
        |p| off(p) > 2.0 + pixel,
    );
    assert_no_gpu_errors(&gpu);
}
