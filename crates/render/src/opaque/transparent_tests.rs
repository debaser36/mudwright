use mudwright_core::math::{Vec3, Vec4};

use crate::custom::MaterialShader;
use crate::frame::{Particle, ParticleBatch, RibbonBatch, RibbonPoint};
use crate::gpu::Gpu;
use crate::material::{AlphaMode, CUSTOM_PARAMS, CustomMaterial, Material, MaterialHandle};
use crate::opaque::tests::{instance, quad};
use crate::opaque::transparent::strip_edges;
use crate::passes::Passes;
use crate::scene::{MeshHandle, Scene};
use crate::settings::{AntiAliasing, GraphicsSettings};
use crate::sky::TimeOfDay;
use crate::taa::gpu_tests::luminance;
use crate::testing::{assert_no_gpu_errors, gpu, read_f16, read_rgba8, read_texels};

/// The output size.
const OUTPUT: (u32, u32) = (320, 180);

fn settings(anti_aliasing: AntiAliasing) -> GraphicsSettings {
    GraphicsSettings {
        render_scale: 100,
        anti_aliasing,
        ssao: false,
        bloom: false,
        ..GraphicsSettings::default()
    }
}

/// A material that only glows, at `level` in each channel, with alpha mode `alpha` and
/// base color alpha `opacity`.
fn glowing(level: Vec3, alpha: AlphaMode, opacity: f32) -> Material {
    Material {
        base_color: Vec4::new(0.0, 0.0, 0.0, opacity),
        metallic: 0.0,
        emissive: level,
        alpha,
        ..Material::default()
    }
}

/// Draws a frame without the directional light, with the given particle batches, and returns
/// the 3D image's RGBA values and the reactive mask.
fn draw(
    gpu: &mut Gpu,
    passes: &mut Passes,
    scene: &mut Scene,
    (output, aa): ((u32, u32), AntiAliasing),
    particles: &[ParticleBatch],
) -> (Vec<f32>, Vec<u8>) {
    for batch in particles {
        assert!(scene.submit_particles(batch.clone()));
    }
    let s = settings(aa);
    let mut prepared = scene.prepare(output.0 as f32 / output.1 as f32, &s);
    prepared.sky.light = None;
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, output, &s, 0);
    let image = passes.image().unwrap().clone();
    let reactive = passes.reactive().unwrap().clone();
    (read_f16(gpu, &image, 4), read_texels(gpu, &reactive, 1))
}

/// A scene with a glowing backdrop 10 m ahead, and a 1 m quad mesh uploaded to `passes`.
fn backdrop(gpu: &mut Gpu, passes: &mut Passes) -> (Scene, MeshHandle) {
    let mut scene = Scene::new();
    let wall = quad(30.0, 30.0);
    let tile = quad(1.0, 1.0);
    let wall_mesh = scene.add_mesh(wall.info());
    let tile_mesh = scene.add_mesh(tile.info());
    passes.upload_mesh(gpu, wall_mesh, &wall);
    passes.upload_mesh(gpu, tile_mesh, &tile);
    let behind = scene.add_material(glowing(Vec3::new(0.2, 0.4, 0.6), AlphaMode::Opaque, 1.0));
    scene.add_instance(instance(wall_mesh, Vec3::new(0.0, 0.0, -10.0), behind));
    (scene, tile_mesh)
}

fn pixel(image: &[f32], (x, y): (u32, u32)) -> Vec3 {
    let i = ((y * OUTPUT.0 + x) * 4) as usize;
    Vec3::new(image[i], image[i + 1], image[i + 2])
}

/// The relative difference of two colors.
fn off(a: Vec3, b: Vec3) -> f32 {
    (a - b).abs().max_element() / b.max_element().max(1e-6)
}

// req: ENG-REN-001
#[test]
#[ignore = "device: GPU"]
fn blended_surfaces_blend_over_what_lies_behind_them_back_to_front() {
    let mut gpu = gpu();
    let center = (OUTPUT.0 / 2, OUTPUT.1 / 2);
    let mut colors = Vec::new();
    // What lies behind, and each layer drawn opaque, each on its own.
    let near_color = Vec3::new(1.0, 0.5, 0.0);
    let far_color = Vec3::new(0.0, 0.25, 1.0);
    for layers in [vec![], vec![(near_color, 5.0)], vec![(far_color, 7.0)]] {
        let mut passes = Passes::new(&mut gpu);
        let (mut scene, tile) = backdrop(&mut gpu, &mut passes);
        for (color, distance) in layers {
            let m = scene.add_material(glowing(color, AlphaMode::Opaque, 1.0));
            scene.add_instance(instance(tile, Vec3::new(0.0, 0.0, -distance), m));
        }
        let (image, _) = draw(
            &mut gpu,
            &mut passes,
            &mut scene,
            (OUTPUT, AntiAliasing::Off),
            &[],
        );
        colors.push(pixel(&image, center));
    }
    let (behind, near, far) = (colors[0], colors[1], colors[2]);

    // Both blended, the nearer added first: drawn farthest first, each over what is behind it.
    let (near_alpha, far_alpha) = (0.25, 0.6);
    let mut passes = Passes::new(&mut gpu);
    let (mut scene, tile) = backdrop(&mut gpu, &mut passes);
    for (color, alpha, distance) in [(near_color, near_alpha, 5.0), (far_color, far_alpha, 7.0)] {
        let m = scene.add_material(glowing(color, AlphaMode::Blend, alpha));
        scene.add_instance(instance(tile, Vec3::new(0.0, 0.0, -distance), m));
    }
    let (image, reactive) = draw(
        &mut gpu,
        &mut passes,
        &mut scene,
        (OUTPUT, AntiAliasing::Off),
        &[],
    );
    let under = far * far_alpha + behind * (1.0 - far_alpha);
    let expected = near * near_alpha + under * (1.0 - near_alpha);
    let got = pixel(&image, center);
    assert!(off(got, expected) < 0.01, "got {got}, expected {expected}");
    // The reactive mask holds the greater alpha where they overlap, and nothing elsewhere.
    let at = |(x, y): (u32, u32)| reactive[(y * OUTPUT.0 + x) as usize];
    let greatest = (far_alpha * 255.0_f32).round() as i32;
    assert!(
        (i32::from(at(center)) - greatest).abs() <= 1,
        "reactive {}",
        at(center)
    );
    assert_eq!(at((2, 2)), 0, "no reactive mask outside them");
    // The opaque backdrop is drawn too: a blended layer doesn't hide it.
    assert!(off(pixel(&image, (2, 2)), behind) < 0.01);

    // The same through a custom material shader that outputs the standard result.
    let mut passes = Passes::new(&mut gpu);
    let (mut scene, tile) = backdrop(&mut gpu, &mut passes);
    let shader = passes
        .register_material_shader(
            &mut gpu,
            &MaterialShader {
                file: "standard.wgsl".into(),
                source: "fn material_normal(m: MaterialInput) -> vec3<f32> { return m.normal; }\n\
                         fn material_color(m: MaterialInput) -> vec3<f32> {\n\
                         return light_surface(m, standard_surface(m));\n}\n"
                    .into(),
            },
        )
        .unwrap();
    let custom = Material {
        custom: Some(CustomMaterial {
            shader,
            params: [Vec4::ZERO; CUSTOM_PARAMS],
        }),
        ..glowing(near_color, AlphaMode::Blend, near_alpha)
    };
    let m = scene.add_material(custom);
    scene.add_instance(instance(tile, Vec3::new(0.0, 0.0, -5.0), m));
    let (image, _) = draw(
        &mut gpu,
        &mut passes,
        &mut scene,
        (OUTPUT, AntiAliasing::Off),
        &[],
    );
    let expected = near * near_alpha + behind * (1.0 - near_alpha);
    let got = pixel(&image, center);
    assert!(
        off(got, expected) < 0.01,
        "custom: got {got}, expected {expected}"
    );
    assert_no_gpu_errors(&gpu);
}

/// One particle batch of `material`: `n` × `n` particles `size` meters wide and apart, centered
/// on `at`, of color `color`.
fn emitter(material: MaterialHandle, at: Vec3, n: u32, size: f32, color: Vec4) -> ParticleBatch {
    let offset = (n as f32 - 1.0) * 0.5;
    let particles = (0..n * n)
        .map(|i| Particle {
            position: at
                + Vec3::new(
                    ((i % n) as f32 - offset) * size,
                    ((i / n) as f32 - offset) * size,
                    0.0,
                ),
            size,
            color,
        })
        .collect();
    ParticleBatch {
        particles,
        material: Some(material),
    }
}

// req: ENG-REN-053
#[test]
#[ignore = "device: GPU"]
fn particles_draw_between_blended_surfaces_and_write_the_reactive_mask() {
    let mut gpu = gpu();
    let center = (OUTPUT.0 / 2, OUTPUT.1 / 2);
    let color = Vec3::new(0.0, 1.0, 0.0);
    let mut passes = Passes::new(&mut gpu);
    let (mut scene, tile) = backdrop(&mut gpu, &mut passes);
    let (_, empty) = draw(
        &mut gpu,
        &mut passes,
        &mut scene,
        (OUTPUT, AntiAliasing::Off),
        &[],
    );
    assert!(
        empty.iter().all(|&r| r == 0),
        "an opaque scene writes no reactive mask"
    );
    let (image, _) = draw(
        &mut gpu,
        &mut passes,
        &mut scene,
        (OUTPUT, AntiAliasing::Off),
        &[],
    );
    let behind = pixel(&image, center);

    // A particle 6 m away, with a blended tile 5 m away in front of it and one 7 m away
    // behind it; the particle batch comes last.
    let glow = scene.add_material(glowing(color, AlphaMode::Blend, 1.0));
    let tint = scene.add_material(glowing(Vec3::ZERO, AlphaMode::Blend, 0.5));
    for distance in [5.0, 7.0] {
        scene.add_instance(instance(tile, Vec3::new(0.0, 0.0, -distance), tint));
    }
    let batch = emitter(
        glow,
        Vec3::new(0.0, 0.0, -6.0),
        1,
        0.4,
        Vec4::new(1.0, 1.0, 1.0, 0.5),
    );
    let (image, reactive) = draw(
        &mut gpu,
        &mut passes,
        &mut scene,
        (OUTPUT, AntiAliasing::Off),
        &[batch],
    );
    // Each black tile halves what lies behind it; the particle adds half its glow between them.
    let expected = ((behind * 0.5) * 0.5 + color * 0.5) * 0.5;
    let got = pixel(&image, center);
    assert!(off(got, expected) < 0.02, "got {got}, expected {expected}");
    let at = reactive[(center.1 * OUTPUT.0 + center.0) as usize];
    assert!((i32::from(at) - 128).abs() <= 1, "reactive {at}");
    assert_no_gpu_errors(&gpu);
}

/// A ribbon batch of `material`: one straight strip of three points, `length` meters long along
/// x and `width` wide, centered on `at`, of color `color`.
fn ribbon(
    material: MaterialHandle,
    at: Vec3,
    (length, width): (f32, f32),
    color: Vec4,
) -> RibbonBatch {
    let points = [-0.5, 0.0, 0.5]
        .map(|t| RibbonPoint {
            position: at + Vec3::X * (t * length),
            width,
            color,
        })
        .to_vec();
    RibbonBatch {
        strips: vec![points],
        material: Some(material),
    }
}

// req: ENG-REN-080
#[test]
#[ignore = "device: GPU"]
fn ribbons_sort_with_blended_surfaces_and_particles_and_write_the_reactive_mask() {
    let mut gpu = gpu();
    let center = (OUTPUT.0 / 2, OUTPUT.1 / 2);
    let (green, red) = (Vec3::new(0.0, 1.0, 0.0), Vec3::new(1.0, 0.0, 0.0));
    let half = Vec4::new(1.0, 1.0, 1.0, 0.5);
    // Between blended tiles 5 m and 7 m away, a ribbon and a particle 6 m and 6.5 m away, in
    // either order; the ribbon batch is submitted first.
    for (ribbon_at, particle_at) in [(6.0, 6.5), (6.5, 6.0)] {
        let mut passes = Passes::new(&mut gpu);
        let (mut scene, tile) = backdrop(&mut gpu, &mut passes);
        let (image, _) = draw(
            &mut gpu,
            &mut passes,
            &mut scene,
            (OUTPUT, AntiAliasing::Off),
            &[],
        );
        let behind = pixel(&image, center);
        let tint = scene.add_material(glowing(Vec3::ZERO, AlphaMode::Blend, 0.5));
        for distance in [5.0, 7.0] {
            scene.add_instance(instance(tile, Vec3::new(0.0, 0.0, -distance), tint));
        }
        let green_glow = scene.add_material(glowing(green, AlphaMode::Blend, 1.0));
        let red_glow = scene.add_material(glowing(red, AlphaMode::Blend, 1.0));
        let at = |d: f32| Vec3::new(0.0, 0.0, -d);
        assert!(scene.submit_ribbons(ribbon(green_glow, at(ribbon_at), (0.4, 0.4), half)));
        let batch = emitter(red_glow, at(particle_at), 1, 0.4, half);
        let (image, reactive) = draw(
            &mut gpu,
            &mut passes,
            &mut scene,
            (OUTPUT, AntiAliasing::Off),
            &[batch],
        );
        // Farthest first, each over what lies behind it at half its strength.
        let mut layers = [
            (7.0, Vec3::ZERO),
            (5.0, Vec3::ZERO),
            (ribbon_at, green),
            (particle_at, red),
        ];
        layers.sort_by(|a, b| b.0.total_cmp(&a.0));
        let expected = layers
            .iter()
            .fold(behind, |under, &(_, color)| color * 0.5 + under * 0.5);
        let got = pixel(&image, center);
        assert!(
            off(got, expected) < 0.02,
            "ribbon at {ribbon_at} m: got {got}, expected {expected}"
        );
        let at = reactive[(center.1 * OUTPUT.0 + center.0) as usize];
        assert!((i32::from(at) - 128).abs() <= 1, "reactive {at}");
    }
    assert_no_gpu_errors(&gpu);
}

#[test]
fn a_ribbon_strip_faces_the_camera_and_is_as_wide_as_its_points() {
    let camera = Vec3::ZERO;
    let point = |x: f32, y: f32, width: f32| RibbonPoint {
        position: Vec3::new(x, y, -5.0),
        width,
        color: Vec4::new(x, y, 0.0, 1.0),
    };
    let strip = [
        point(0.0, 0.0, 0.2),
        point(1.0, 0.0, 0.4),
        point(2.0, 1.0, 0.6),
    ];
    let mut edges = Vec::new();
    strip_edges(&strip, camera, &mut edges);
    assert_eq!(edges.len(), 3);
    let length = 1.0 + 2.0_f32.sqrt();
    for (e, (p, u)) in edges.iter().zip(strip.iter().zip([0.0, 1.0 / length, 1.0])) {
        assert_eq!((e.center, e.color), (p.position, p.color));
        assert!((e.side.length() - p.width / 2.0).abs() < 1e-6);
        assert!(
            e.side.dot(camera - p.position).abs() < 1e-5,
            "faces the camera"
        );
        assert!((e.u - u).abs() < 1e-6);
    }
    // Across the strip: at its ends across their segment, between them across both equally.
    assert!(edges[0].side.dot(Vec3::X).abs() < 1e-6);
    let corner = Vec3::new(1.0, 1.0, 0.0).normalize();
    let (x, c) = (edges[1].side.dot(Vec3::X), edges[1].side.dot(corner));
    assert!((x.abs() - c.abs()).abs() < 1e-6, "{x} and {c}");
    assert!(edges[2].side.dot(corner).abs() < 1e-6);

    // Too short, or no length: nothing.
    for short in [&strip[..1], &[strip[0], strip[0]][..]] {
        let mut edges = Vec::new();
        strip_edges(short, camera, &mut edges);
        assert!(edges.is_empty());
    }
    // Pointing straight at the camera, it still has its width.
    let mut toward = [strip[0]; 2];
    toward[1].position.z += 1.0;
    let mut edges = Vec::new();
    strip_edges(&toward, camera, &mut edges);
    assert_eq!(edges.len(), 2);
    for e in &edges {
        assert!((e.side.length() - 0.1).abs() < 1e-6, "{}", e.side);
    }
}

/// The checkerboard of the trail test: black 4 m squares on a white backdrop, 10 m away.
fn checkerboard(gpu: &mut Gpu, passes: &mut Passes) -> Scene {
    let mut scene = Scene::new();
    let square = quad(4.0, 4.0);
    let wall = quad(30.0, 30.0);
    let square_mesh = scene.add_mesh(square.info());
    let wall_mesh = scene.add_mesh(wall.info());
    passes.upload_mesh(gpu, square_mesh, &square);
    passes.upload_mesh(gpu, wall_mesh, &wall);
    let white = scene.add_material(glowing(Vec3::ONE, AlphaMode::Opaque, 1.0));
    let black = scene.add_material(glowing(Vec3::ZERO, AlphaMode::Opaque, 1.0));
    scene.add_instance(instance(wall_mesh, Vec3::new(0.0, 0.0, -10.01), white));
    for y in -2..2 {
        for x in -3..3 {
            if (x + y) % 2 == 0 {
                let at = Vec3::new(4.0 * x as f32 + 2.0, 4.0 * y as f32 + 2.0, -10.0);
                scene.add_instance(instance(square_mesh, at, black));
            }
        }
    }
    scene
}

/// Draws a frame of the scene into the output and returns it with the reactive mask.
fn draw_output(
    gpu: &mut Gpu,
    passes: &mut Passes,
    scene: &mut Scene,
    aa: AntiAliasing,
    particles: &[ParticleBatch],
) -> (Vec<[u8; 4]>, Vec<u8>) {
    draw(gpu, passes, scene, (TRAIL_OUTPUT, aa), particles);
    let output = passes.output(0).unwrap().clone();
    let reactive = passes.reactive().unwrap().clone();
    (read_rgba8(gpu, &output), read_texels(gpu, &reactive, 1))
}

const TRAIL_OUTPUT: (u32, u32) = (640, 360);

/// Grows a pixel mask by a pixel in every direction.
fn grow(covered: &[bool]) -> Vec<bool> {
    let (w, h) = (TRAIL_OUTPUT.0 as usize, TRAIL_OUTPUT.1 as usize);
    (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            (y.saturating_sub(1)..(y + 2).min(h))
                .any(|v| (x.saturating_sub(1)..(x + 2).min(w)).any(|u| covered[v * w + u]))
        })
        .collect()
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

/// Draws 20 frames of `submit`'s per-frame inputs over the checkerboard with TAA, a socket
/// moving at 3 m/s at 60 fps, and checks that in each of the last 10 the pixels covered 3
/// frames earlier and no longer covered differ from the background drawn with anti-aliasing
/// Off by under 2 % in mean luminance. `submit` gets the scene, a mid-grey blended material, and
/// the frame's socket position, and returns the frame's particle batches.
fn assert_no_trail(submit: impl Fn(&mut Scene, MaterialHandle, Vec3) -> Vec<ParticleBatch>) {
    let mut gpu = gpu();
    let mut plain = Passes::new(&mut gpu);
    plain.fix_exposure(Some(1.0));
    let mut background = checkerboard(&mut gpu, &mut plain);
    let (reference, _) = draw_output(
        &mut gpu,
        &mut plain,
        &mut background,
        AntiAliasing::Off,
        &[],
    );

    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    let mut scene = checkerboard(&mut gpu, &mut passes);
    // Mid-grey, which lies between the background's colors, so clipping the history to the
    // colors around a pixel can't hide a trail.
    let grey = scene.add_material(glowing(Vec3::splat(0.3), AlphaMode::Blend, 1.0));
    let mut coverage = Vec::new();
    for frame in 0..20 {
        let batches = submit(&mut scene, grey, socket(frame));
        let (image, reactive) = draw_output(
            &mut gpu,
            &mut passes,
            &mut scene,
            AntiAliasing::Taa,
            &batches,
        );
        // Where the effect is, which the reactive mask marks.
        coverage.push(reactive.iter().map(|&r| r > 0).collect::<Vec<_>>());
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

/// The trail tests' socket in `frame`: 2.5 m ahead, moving right at 3 m/s at 60 fps.
fn socket(frame: usize) -> Vec3 {
    const FPS: f32 = 60.0;
    const SPEED: f32 = 3.0;
    Vec3::new(-0.65, 0.0, -2.5) + Vec3::X * (frame as f32 * SPEED / FPS)
}

// req: ENG-REN-053
#[test]
#[ignore = "device: GPU"]
fn a_moving_particle_emitter_leaves_no_trail_with_taa() {
    assert_no_trail(|_, grey, at| vec![emitter(grey, at, 4, 0.12, Vec4::new(1.0, 1.0, 1.0, 0.8))]);
}

// req: ENG-REN-080
#[test]
#[ignore = "device: GPU"]
fn a_ribbon_trailing_a_moving_socket_leaves_no_trail_with_taa() {
    // The socket's positions over the last 0.1 s, 0.3 m wide at the socket and half that at the
    // tail.
    const TRAIL: usize = 6;
    assert_no_trail(|scene, grey, at| {
        let step = socket(1) - socket(0);
        let points = (0..=TRAIL)
            .rev()
            .map(|age| RibbonPoint {
                position: at - step * age as f32,
                width: 0.3 - 0.15 * age as f32 / TRAIL as f32,
                color: Vec4::new(1.0, 1.0, 1.0, 0.8),
            })
            .collect();
        assert!(scene.submit_ribbons(RibbonBatch {
            strips: vec![points],
            material: Some(grey),
        }));
        Vec::new()
    });
}

// The settings half of ENG-REN-070 is checked with tone mapping in crate::passes.
// req: ENG-REN-070
#[test]
#[ignore = "device: GPU"]
fn a_blended_surface_at_the_view_distance_is_hidden_by_fog() {
    const SIZE: (u32, u32) = (160, 90);
    const VIEW: f32 = 200.0;
    let mut gpu = gpu();
    // A red wall north of the camera at noon, blended or opaque, at `distance`.
    let wall_at = |gpu: &mut Gpu, distance: Option<f32>, alpha: AlphaMode, view: f32| {
        let mut passes = Passes::new(gpu);
        let mut scene = Scene::new();
        scene.time = TimeOfDay {
            day: 0,
            fraction: 0.5,
        };
        scene.camera.position = Vec3::new(0.0, 2.0, 0.0);
        scene.view_distance = view;
        if let Some(distance) = distance {
            let wall = quad(400.0, 400.0);
            let mesh = scene.add_mesh(wall.info());
            passes.upload_mesh(gpu, mesh, &wall);
            let red = scene.add_material(Material {
                base_color: Vec4::new(0.8, 0.05, 0.05, 0.9),
                metallic: 0.0,
                alpha,
                ..Material::default()
            });
            let mut i = instance(mesh, Vec3::new(0.0, 2.0, -distance), red);
            i.max_draw_distance = Some(10_000.0);
            scene.add_instance(i);
        }
        let s = settings(AntiAliasing::Off);
        let prepared = scene.prepare(SIZE.0 as f32 / SIZE.1 as f32, &s);
        gpu.begin_frame();
        passes.draw_world(gpu, &scene, &prepared, SIZE, &s, 0);
        let image = passes.image().unwrap().clone();
        read_f16(gpu, &image, 4)
    };
    let mean = |a: &[f32], b: &[f32]| {
        let (mut sum, mut base) = (0.0, 0.0);
        for (p, q) in a.chunks(4).zip(b.chunks(4)) {
            sum += (0..3).map(|c| f64::from((p[c] - q[c]).abs())).sum::<f64>();
            base += (0..3).map(|c| f64::from(q[c])).sum::<f64>();
        }
        sum / base
    };
    let sky = wall_at(&mut gpu, None, AlphaMode::Blend, VIEW);
    let shown = wall_at(&mut gpu, Some(VIEW), AlphaMode::Blend, f32::INFINITY);
    assert!(
        mean(&shown, &sky) > 0.3,
        "without a view distance, the wall shows"
    );
    let hidden = wall_at(&mut gpu, Some(VIEW), AlphaMode::Blend, VIEW);
    let left = mean(&hidden, &sky);
    assert!(
        left < 0.02,
        "the blended wall at the view distance shows by {left}"
    );
    // Halfway, distance fog leaves it alone, and it is lit as the opaque wall is.
    let blended = wall_at(&mut gpu, Some(VIEW / 2.0), AlphaMode::Blend, VIEW);
    let opaque = wall_at(&mut gpu, Some(VIEW / 2.0), AlphaMode::Opaque, VIEW);
    let mixed: Vec<f32> = opaque
        .chunks(4)
        .zip(sky.chunks(4))
        .flat_map(|(o, s)| (0..4).map(move |c| o[c] * 0.9 + s[c] * 0.1))
        .collect();
    let off = mean(&blended, &mixed);
    assert!(off < 0.01, "the blended wall halfway differs by {off}");
    assert_no_gpu_errors(&gpu);
}
