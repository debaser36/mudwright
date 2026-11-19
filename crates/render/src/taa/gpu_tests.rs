use mudwright_core::math::{Vec3, Vec4};

use crate::gpu::Gpu;
use crate::material::{Material, MaterialHandle};
use crate::mesh::{MeshData, Vertex};
use crate::opaque::tests::{instance, quad};
use crate::passes::Passes;
use crate::scene::{InstanceHandle, MeshHandle, Scene};
use crate::settings::{AntiAliasing, GraphicsSettings};
use crate::testing::{assert_no_gpu_errors, gpu, read_rgba8, read_texels};

/// The output size.
const OUTPUT: (u32, u32) = (640, 360);
/// The frame rate the moving surfaces are drawn at.
const FPS: f32 = 60.0;
/// The moving surfaces' speed in meters per second.
const SPEED: f32 = 3.0;
/// The checkerboard's distance from the camera, and the moving surface's.
const BACKGROUND: f32 = 10.0;
const MOVER: f32 = 2.5;
/// Where the grey tile starts: the pixels it leaves in the 10 checked frames of
/// [`a_moving_surface_leaves_no_trail_with_taa`] lie inside one column of the checkerboard,
/// whose only edge there, at the view's center, runs along pixel boundaries. Edges inside the
/// pixels would differ from the reference by anti-aliasing, not by a trail.
const START: Vec3 = Vec3::new(-0.65, 0.0, -MOVER);

fn settings(anti_aliasing: AntiAliasing) -> GraphicsSettings {
    GraphicsSettings {
        render_scale: 100,
        anti_aliasing,
        ..GraphicsSettings::default()
    }
}

/// A test scene's meshes, the 1 m tile first.
struct Meshes(Vec<(MeshHandle, MeshData)>);

impl Meshes {
    fn upload(&self, gpu: &mut Gpu, passes: &mut Passes) {
        for (h, data) in &self.0 {
            passes.upload_mesh(gpu, *h, data);
        }
    }

    fn tile(&self) -> &MeshData {
        &self.0[0].1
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

fn emissive(scene: &mut Scene, level: f32) -> MaterialHandle {
    scene.add_material(glowing(level))
}

/// Vertical stripes `width` wide every `period` meters, over 22 × 13 m around the origin.
fn stripes(period: f32, width: f32) -> MeshData {
    let mut data = quad(1.0, 1.0);
    let level = &mut data.primitives[0].levels[0];
    level.vertices.clear();
    level.indices.clear();
    let h = 6.5;
    let mut x = -11.0;
    while x < 11.0 {
        let base = level.vertices.len() as u32;
        for (dx, y) in [(0.0, -h), (width, -h), (width, h), (0.0, h)] {
            level.vertices.push(Vertex {
                position: Vec3::new(x + dx, y, 0.0),
                normal: Vec3::Z,
                ..Vertex::default()
            });
        }
        level.indices.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
        x += period;
    }
    data.bounds_min = Vec3::new(-11.0, -h, 0.0);
    data.bounds_max = Vec3::new(11.0 + width, h, 0.0);
    data
}

/// A high-contrast background: black 4 m squares in a checkerboard on a white backdrop at
/// [`BACKGROUND`], and a mid-grey 1 m tile at [`MOVER`], whose grey lies between the
/// background's colors, so clipping the history to the colors around a pixel can't hide its
/// trail. Returns the scene, its meshes, and the grey tile.
fn checkerboard() -> (Scene, Meshes, InstanceHandle) {
    let mut scene = Scene::new();
    let tile_data = quad(1.0, 1.0);
    let square_data = quad(4.0, 4.0);
    let backdrop_data = quad(30.0, 30.0);
    let tile = scene.add_mesh(tile_data.info());
    let square = scene.add_mesh(square_data.info());
    let backdrop = scene.add_mesh(backdrop_data.info());
    let (white, black, grey) = (
        emissive(&mut scene, 1.0),
        emissive(&mut scene, 0.0),
        emissive(&mut scene, 0.3),
    );
    scene.add_instance(instance(
        backdrop,
        Vec3::new(0.0, 0.0, -BACKGROUND - 0.01),
        white,
    ));
    for y in -2..2 {
        for x in -3..3 {
            if (x + y) % 2 == 0 {
                let at = Vec3::new(4.0 * x as f32 + 2.0, 4.0 * y as f32 + 2.0, -BACKGROUND);
                scene.add_instance(instance(square, at, black));
            }
        }
    }
    let mover = scene.add_instance(instance(tile, START, grey));
    let meshes = Meshes(vec![
        (tile, tile_data),
        (square, square_data),
        (backdrop, backdrop_data),
    ]);
    (scene, meshes, mover)
}

/// A scene whose stale history shows: white stripes about a pixel wide every 2.5 pixels on
/// black at [`BACKGROUND`], so every pixel's neighborhood holds both colors and clipping keeps
/// any history in between, and a grey 1 m tile just in front, within the resolve's depth
/// tolerance. Returns the scene, its meshes, the tile, and the stripes' and ground's materials.
fn stripes_scene() -> (Scene, Meshes, InstanceHandle, [MaterialHandle; 2]) {
    let mut scene = Scene::new();
    let tile_data = quad(1.0, 1.0);
    let stripes_data = stripes(0.08, 0.03);
    let backdrop_data = quad(30.0, 30.0);
    let tile = scene.add_mesh(tile_data.info());
    let stripe = scene.add_mesh(stripes_data.info());
    let backdrop = scene.add_mesh(backdrop_data.info());
    let (white, black, grey) = (
        emissive(&mut scene, 1.0),
        emissive(&mut scene, 0.0),
        emissive(&mut scene, 0.3),
    );
    scene.add_instance(instance(
        backdrop,
        Vec3::new(0.0, 0.0, -BACKGROUND - 0.01),
        black,
    ));
    scene.add_instance(instance(stripe, Vec3::new(0.0, 0.0, -BACKGROUND), white));
    let mover = scene.add_instance(instance(tile, Vec3::new(-1.0, 0.0, -9.5), grey));
    let meshes = Meshes(vec![
        (tile, tile_data),
        (stripe, stripes_data),
        (backdrop, backdrop_data),
    ]);
    (scene, meshes, mover, [white, black])
}

/// Turns the stripes black on a white ground, so a history that survives an event shows.
fn invert(scene: &mut Scene, [stripes, ground]: [MaterialHandle; 2]) {
    scene.update_material(stripes, glowing(0.0));
    scene.update_material(ground, glowing(1.0));
}

/// Draws 8 still TAA frames.
fn settle(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene) {
    for _ in 0..8 {
        draw(gpu, passes, scene, AntiAliasing::Taa, OUTPUT);
    }
}

fn new_passes(gpu: &mut Gpu, meshes: &Meshes) -> Passes {
    let mut passes = Passes::new(gpu);
    passes.fix_exposure(Some(1.0));
    meshes.upload(gpu, &mut passes);
    passes
}

/// Draws a frame without the directional light and returns the output image.
fn draw(
    gpu: &mut Gpu,
    passes: &mut Passes,
    scene: &mut Scene,
    aa: AntiAliasing,
    output: (u32, u32),
) -> Vec<[u8; 4]> {
    let s = settings(aa);
    let mut prepared = scene.prepare(output.0 as f32 / output.1 as f32, &s);
    prepared.sky.light = None;
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, output, &s, 0);
    let image = passes.output(0).unwrap().clone();
    read_rgba8(gpu, &image)
}

/// The pixels the prepass found geometry in, in the last frame drawn.
fn covered(gpu: &mut Gpu, passes: &Passes) -> Vec<bool> {
    let depth = passes.depth().unwrap().clone();
    read_texels(gpu, &depth, 4)
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b) > 0.0)
        .collect()
}

/// Where the grey tile alone, with no anti-aliasing, covers pixels at `at`.
fn tile_coverage(gpu: &mut Gpu, meshes: &Meshes, at: Vec3) -> Vec<bool> {
    let mut scene = Scene::new();
    let tile = scene.add_mesh(meshes.tile().info());
    let mut passes = Passes::new(gpu);
    passes.upload_mesh(gpu, tile, meshes.tile());
    let grey = emissive(&mut scene, 0.3);
    scene.add_instance(instance(tile, at, grey));
    draw(gpu, &mut passes, &mut scene, AntiAliasing::Off, OUTPUT);
    covered(gpu, &passes)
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

/// The relative difference of two images' mean luminance over the pixels `mask` selects.
fn mean_difference(a: &[[u8; 4]], b: &[[u8; 4]], mask: impl Fn(usize) -> bool) -> f64 {
    let (mut sa, mut sb) = (0.0, 0.0);
    for i in (0..a.len()).filter(|&i| mask(i)) {
        sa += luminance(a[i]);
        sb += luminance(b[i]);
    }
    assert!(sb > 0.0, "the compared pixels aren't black");
    (sa - sb).abs() / sb
}

fn move_to(scene: &mut Scene, h: InstanceHandle, at: Vec3) {
    let mut desc = scene.instance(h).unwrap().clone();
    desc.transform = mudwright_core::math::Affine3A::from_translation(at);
    scene.update_instance(h, desc);
}

/// A render of the scene as it is now with a fresh history and the jitter sequence at `jitter`.
fn fresh(
    gpu: &mut Gpu,
    meshes: &Meshes,
    scene: &mut Scene,
    output: (u32, u32),
    jitter: u32,
) -> Vec<[u8; 4]> {
    let mut passes = new_passes(gpu, meshes);
    passes.taa().set_jitter_frame(jitter);
    draw(gpu, &mut passes, scene, AntiAliasing::Taa, output)
}

// req: ENG-REN-054
#[test]
#[ignore = "device: GPU"]
fn each_event_starts_taa_s_history_fresh() {
    let mut gpu = gpu();
    let check = |name: &str, difference: f64| {
        assert!(difference < 0.01, "{name}: {:.2} %", difference * 100.0);
    };

    // A camera cut.
    let (mut scene, meshes, _, materials) = stripes_scene();
    let mut passes = new_passes(&mut gpu, &meshes);
    settle(&mut gpu, &mut passes, &mut scene);
    invert(&mut scene, materials);
    scene.camera.position.x += 0.05;
    scene.camera.cut = true;
    let after = draw(&mut gpu, &mut passes, &mut scene, AntiAliasing::Taa, OUTPUT);
    let reference = fresh(&mut gpu, &meshes, &mut scene, OUTPUT, 0);
    check("cut", mean_difference(&after, &reference, |_| true));

    // A skipped frame.
    let (mut scene, meshes, _, materials) = stripes_scene();
    let mut passes = new_passes(&mut gpu, &meshes);
    settle(&mut gpu, &mut passes, &mut scene);
    passes.skip_frame();
    invert(&mut scene, materials);
    let after = draw(&mut gpu, &mut passes, &mut scene, AntiAliasing::Taa, OUTPUT);
    let reference = fresh(&mut gpu, &meshes, &mut scene, OUTPUT, 0);
    check(
        "skipped frame",
        mean_difference(&after, &reference, |_| true),
    );

    // A change of the 3D image's size.
    let (mut scene, meshes, _, materials) = stripes_scene();
    let mut passes = new_passes(&mut gpu, &meshes);
    settle(&mut gpu, &mut passes, &mut scene);
    invert(&mut scene, materials);
    let smaller = (576, 324);
    let after = draw(
        &mut gpu,
        &mut passes,
        &mut scene,
        AntiAliasing::Taa,
        smaller,
    );
    let reference = fresh(&mut gpu, &meshes, &mut scene, smaller, 0);
    check("resize", mean_difference(&after, &reference, |_| true));

    // A change of anti-aliasing mode: TAA, then a frame with Off, then TAA again.
    let (mut scene, meshes, _, materials) = stripes_scene();
    let mut passes = new_passes(&mut gpu, &meshes);
    settle(&mut gpu, &mut passes, &mut scene);
    draw(&mut gpu, &mut passes, &mut scene, AntiAliasing::Off, OUTPUT);
    invert(&mut scene, materials);
    let after = draw(&mut gpu, &mut passes, &mut scene, AntiAliasing::Taa, OUTPUT);
    let reference = fresh(&mut gpu, &meshes, &mut scene, OUTPUT, 0);
    check("mode change", mean_difference(&after, &reference, |_| true));

    // A teleport, where the teleported tile was.
    let (mut scene, meshes, tile, _) = stripes_scene();
    let mut passes = new_passes(&mut gpu, &meshes);
    settle(&mut gpu, &mut passes, &mut scene);
    let at = scene.instance(tile).unwrap().transform.translation.into();
    let old = tile_coverage(&mut gpu, &meshes, at);
    move_to(&mut scene, tile, Vec3::new(2.0, 0.0, -9.5));
    scene.teleport_instance(tile);
    let jitter = passes.taa().jitter_frame();
    let after = draw(&mut gpu, &mut passes, &mut scene, AntiAliasing::Taa, OUTPUT);
    let reference = fresh(&mut gpu, &meshes, &mut scene, OUTPUT, jitter);
    check("teleport", mean_difference(&after, &reference, |i| old[i]));
    assert_no_gpu_errors(&gpu);
}

/// `covered` grown by a pixel in each direction: the pixels a surface covers in part, since
/// the jitter moves its edges by up to half a pixel.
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
fn a_moving_surface_leaves_no_trail_with_taa() {
    let mut gpu = gpu();
    let (mut scene, meshes, mover) = checkerboard();
    let mut passes = new_passes(&mut gpu, &meshes);

    // The background alone, with anti-aliasing Off.
    let (mut background, ..) = checkerboard();
    background.remove_instance(mover);
    let mut plain = new_passes(&mut gpu, &meshes);
    let reference = draw(
        &mut gpu,
        &mut plain,
        &mut background,
        AntiAliasing::Off,
        OUTPUT,
    );

    let position = |frame: usize| START + Vec3::X * (frame as f32 * SPEED / FPS);
    let mut coverage = Vec::new();
    for frame in 0..20 {
        move_to(&mut scene, mover, position(frame));
        let image = draw(&mut gpu, &mut passes, &mut scene, AntiAliasing::Taa, OUTPUT);
        coverage.push(tile_coverage(&mut gpu, &meshes, position(frame)));
        // The 10 frames after the tile has passed pixels it covered 3 frames before.
        if frame >= 10 {
            let (then, now) = (&coverage[frame - 3], grow(&coverage[frame]));
            let left = |i: usize| then[i] && !now[i];
            assert!((0..then.len()).filter(|&i| left(i)).count() > 50);
            let difference = mean_difference(&image, &reference, left);
            assert!(
                difference < 0.02,
                "frame {frame}: {:.2} %",
                difference * 100.0
            );
        }
    }
    assert_no_gpu_errors(&gpu);
}

/// Pixels along a black edge on white, rotated 5° from horizontal, whose share of white
/// differs from the edge's exact coverage by more than 25 %, after 16 still frames.
fn edge_errors(aa: AntiAliasing) -> usize {
    let mut gpu = gpu();
    let mut scene = Scene::new();
    let data = quad(30.0, 30.0);
    let mesh = scene.add_mesh(data.info());
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    passes.upload_mesh(&mut gpu, mesh, &data);
    let (white, black) = (emissive(&mut scene, 1.0), emissive(&mut scene, 0.0));
    scene.add_instance(instance(
        mesh,
        Vec3::new(0.0, 0.0, -BACKGROUND - 0.01),
        white,
    ));
    let angle = 5f32.to_radians();
    // A black square whose top edge runs through the view's center at the angle.
    let mut desc = instance(mesh, Vec3::ZERO, black);
    let rotation = mudwright_core::math::Quat::from_rotation_z(angle);
    desc.transform =
        mudwright_core::math::Affine3A::from_rotation_translation(
            rotation,
            Vec3::new(0.0, 0.0, -BACKGROUND),
        ) * mudwright_core::math::Affine3A::from_translation(Vec3::new(0.0, -15.0, 0.0));
    scene.add_instance(desc);
    let mut image = Vec::new();
    for _ in 0..16 {
        image = draw(&mut gpu, &mut passes, &mut scene, aa, OUTPUT);
    }
    let white_level = luminance(image[0]);
    let (w, h) = (OUTPUT.0 as usize, OUTPUT.1 as usize);
    let slope = angle.tan();
    let mut errors = 0;
    for y in 0..h {
        for x in 0..w {
            // The exact share of white: above the edge, which rises to the right on screen.
            let n = 16;
            let mut above = 0;
            for sy in 0..n {
                for sx in 0..n {
                    let px = x as f32 + (sx as f32 + 0.5) / n as f32 - w as f32 / 2.0;
                    let py = y as f32 + (sy as f32 + 0.5) / n as f32 - h as f32 / 2.0;
                    if -py > slope * px {
                        above += 1;
                    }
                }
            }
            let exact = f64::from(above) / f64::from(n * n);
            if exact > 0.0 && exact < 1.0 {
                let shown = luminance(image[y * w + x]) / white_level;
                if (shown - exact).abs() > 0.25 {
                    errors += 1;
                }
            }
        }
    }
    assert_no_gpu_errors(&gpu);
    errors
}

// The TAA part of ENG-REN-006; tagged with SMAA.
#[test]
#[ignore = "device: GPU"]
fn taa_smooths_a_slanted_edge() {
    let (off, taa) = (
        edge_errors(AntiAliasing::Off),
        edge_errors(AntiAliasing::Taa),
    );
    assert!(taa < off, "TAA {taa} pixels, Off {off}");
}
