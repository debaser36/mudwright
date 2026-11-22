use std::sync::Arc;

use mudwright_core::math::{Affine3A, Quat, Vec2, Vec3, Vec4};

use crate::gpu::Gpu;
use crate::material::Material;
use crate::mesh::{Level, MeshData, MeshNode, Primitive, Vertex};
use crate::passes::Passes;
use crate::prepare::Prepared;
use crate::scene::{MeshInstance, Scene};
use crate::settings::GraphicsSettings;
use crate::sky::{Body, SkyParams, SunSide, TimeOfDay};
use crate::testing::{assert_no_gpu_errors, gpu, read_f16};
use crate::texture::{TextureData, TextureFormat};
use crate::view::Camera;

fn settings() -> GraphicsSettings {
    GraphicsSettings {
        render_scale: 100,
        ..GraphicsSettings::default()
    }
}

/// Prepares and draws one frame of `scene` at `size`, and returns the prepared frame and the
/// 3D image's RGBA values.
fn draw(
    gpu: &mut Gpu,
    passes: &mut Passes,
    scene: &mut Scene,
    size: (u32, u32),
    edit: impl FnOnce(&mut Prepared),
) -> (Prepared, Vec<f32>) {
    let mut prepared = scene.prepare(size.0 as f32 / size.1 as f32, &settings());
    edit(&mut prepared);
    gpu.begin_frame();
    passes.draw_world(gpu, scene, &prepared, size, &settings(), 0);
    let image = passes.image().unwrap().clone();
    (prepared, read_f16(gpu, &image, 4))
}

fn luminance(p: &[f32]) -> f32 {
    0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
}

/// The mean luminance of the pixels farther than 1° from the sun's and the moon's centers.
fn sky_luminance(camera: &Camera, size: (u32, u32), prepared: &Prepared, image: &[f32]) -> f64 {
    let near = 1f32.to_radians().cos();
    let (mut sum, mut n) = (0.0, 0);
    for (i, p) in image.chunks(4).enumerate() {
        let i = i as u32;
        let d = pixel_direction(camera, size, i % size.0, i / size.0);
        if d.dot(prepared.sky.sun) < near && d.dot(prepared.sky.moon) < near {
            sum += f64::from(luminance(p));
            n += 1;
        }
    }
    sum / f64::from(n)
}

fn mean_luminance(image: &[f32]) -> f64 {
    let sum: f64 = image.chunks(4).map(|p| f64::from(luminance(p))).sum();
    sum / (image.len() / 4) as f64
}

/// The direction through the center of pixel (x, y).
fn pixel_direction(camera: &Camera, size: (u32, u32), x: u32, y: u32) -> Vec3 {
    let ty = (camera.fov_y * 0.5).tan();
    let tx = ty * size.0 as f32 / size.1 as f32;
    let nx = (x as f32 + 0.5) / size.0 as f32 * 2.0 - 1.0;
    let ny = 1.0 - (y as f32 + 0.5) / size.1 as f32 * 2.0;
    (camera.rotation * Vec3::new(nx * tx, ny * ty, -1.0)).normalize()
}

/// The mean direction of the pixels at least half as bright as the brightest: a disc's center.
fn brightest_disc(camera: &Camera, size: (u32, u32), image: &[f32]) -> Vec3 {
    let lum: Vec<f32> = image.chunks(4).map(luminance).collect();
    let max = lum.iter().copied().fold(0.0, f32::max);
    let mut sum = Vec3::ZERO;
    for (i, &l) in lum.iter().enumerate() {
        if l >= max * 0.5 {
            let i = i as u32;
            sum += pixel_direction(camera, size, i % size.0, i / size.0);
        }
    }
    sum.normalize()
}

fn degrees_between(a: Vec3, b: Vec3) -> f32 {
    a.dot(b).clamp(-1.0, 1.0).acos().to_degrees()
}

/// A camera at 2 m with a 10° field of view, looking 2° beside `target`.
fn aimed_near(target: Vec3) -> Camera {
    let side = target.cross(Vec3::Y).normalize();
    let aim = (target + side * 2f32.to_radians().tan()).normalize();
    Camera {
        position: Vec3::new(0.0, 2.0, 0.0),
        rotation: Quat::from_rotation_arc(Vec3::NEG_Z, aim),
        fov_y: 10f32.to_radians(),
        ..Camera::default()
    }
}

/// A region's own sky: long days, a low sun leaning right, and a short moon cycle.
fn region_sky() -> SkyParams {
    SkyParams {
        sunrise: 0.2,
        sunset: 0.8,
        sun_elevation: 35f64.to_radians(),
        sun_azimuth: 110f64.to_radians(),
        sun_side: SunSide::Right,
        moon_cycle: 20.0,
        ..SkyParams::default()
    }
}

// req: ENG-REN-021
#[test]
#[ignore = "device: GPU"]
fn the_sun_and_moon_discs_and_the_directional_light_follow_the_time_of_day() {
    const SIZE: (u32, u32) = (320, 180);
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = Scene::new();
    for params in [SkyParams::default(), region_sky()] {
        let mut checked = 0;
        for i in 0..12 {
            let time = TimeOfDay {
                day: 0,
                fraction: (f64::from(i) + 0.5) / 12.0,
            };
            let state = params.state(time);
            for (body, toward) in [(Body::Sun, state.sun), (Body::Moon, state.moon)] {
                // A body within 2° of the horizon is partly hidden by the ground.
                if toward.y < 2f32.to_radians().sin() {
                    continue;
                }
                scene.sky = params;
                scene.time = time;
                scene.camera = aimed_near(toward);
                let (prepared, image) = draw(&mut gpu, &mut passes, &mut scene, SIZE, |_| {});
                let disc = brightest_disc(&scene.camera, SIZE, &image);
                let off = degrees_between(disc, toward);
                assert!(off < 0.5, "{body:?} at {time:?}: disc {off}° off");
                let light = prepared.sky.light.expect("a body is up");
                if light.body == body {
                    let off = degrees_between(light.toward, disc);
                    assert!(off < 0.5, "light at {time:?}: {off}° off the disc");
                }
                checked += 1;
            }
        }
        assert!(checked >= 12, "{checked} discs checked");
    }
    assert_no_gpu_errors(&gpu);
}

// req: ENG-REN-021
#[test]
#[ignore = "device: GPU"]
fn the_sky_brightens_and_darkens_smoothly_over_a_day_at_600_times_clock_rate() {
    // 600 × 1/60 s of clock time per frame.
    const STEP: f64 = 10.0 / 86_400.0;
    const SIZE: (u32, u32) = (128, 72);
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = Scene::new();
    // Facing the sun's side, south, with the frustum's lower edge 5° above the horizon.
    scene.camera = Camera {
        position: Vec3::new(0.0, 2.0, 0.0),
        rotation: Quat::from_rotation_y(std::f32::consts::PI)
            * Quat::from_rotation_x(35f32.to_radians()),
        ..Camera::default()
    };
    // Twilight: the sun between 12° below and 3° above the horizon.
    let params = SkyParams::default();
    let twilight = |f: f64| {
        let elevation = params.sun(f).y.asin().to_degrees();
        (-12.0..=3.0).contains(&elevation)
    };
    let frames = (1.0 / STEP).round() as u32;
    let (mut worst_outside, mut worst_within) = ((0.0, 0.0), (0.0, 0.0));
    let mut previous: Option<f64> = None;
    for n in 0..=frames {
        let fraction = (f64::from(n) * STEP).rem_euclid(1.0);
        scene.time = TimeOfDay { day: 0, fraction };
        let (prepared, image) = draw(&mut gpu, &mut passes, &mut scene, SIZE, |_| {});
        let mean = sky_luminance(&scene.camera, SIZE, &prepared, &image);
        assert!(mean > 0.0 && mean.is_finite(), "mean {mean} at {fraction}");
        if let Some(p) = previous {
            let change = (mean / p - 1.0).abs();
            let worst = if twilight(fraction) || twilight(fraction - STEP) {
                &mut worst_within
            } else {
                &mut worst_outside
            };
            if change > worst.0 {
                *worst = (change, fraction);
            }
        }
        previous = Some(mean);
    }
    assert_no_gpu_errors(&gpu);
    assert!(
        worst_outside.0 <= 0.02,
        "{:.2} % at {:.4} outside twilight",
        worst_outside.0 * 100.0,
        worst_outside.1
    );
    assert!(
        worst_within.0 <= 0.06,
        "{:.2} % at {:.4} in twilight",
        worst_within.0 * 100.0,
        worst_within.1
    );
}

// req: ENG-REN-022
#[test]
#[ignore = "device: GPU"]
fn a_haze_change_changes_the_next_frame() {
    const SIZE: (u32, u32) = (160, 90);
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = Scene::new();
    scene.time = TimeOfDay {
        day: 0,
        fraction: 0.4,
    };
    scene.camera.rotation = Quat::from_rotation_x(20f32.to_radians());
    let (_, clear) = draw(&mut gpu, &mut passes, &mut scene, SIZE, |_| {});
    scene.weather.haze = 1.0;
    let (_, hazy) = draw(&mut gpu, &mut passes, &mut scene, SIZE, |_| {});
    scene.weather.haze = 0.0;
    let (_, again) = draw(&mut gpu, &mut passes, &mut scene, SIZE, |_| {});
    assert_no_gpu_errors(&gpu);
    let (a, b) = (mean_luminance(&clear), mean_luminance(&hazy));
    assert!((b / a - 1.0).abs() > 0.05, "clear {a} hazy {b}");
    assert_eq!(clear, again, "the clear sky returns when the haze does");
}

/// A 4 × 4 m square facing +Z.
fn square() -> MeshData {
    let corner = |x: f32, y: f32| Vertex {
        position: Vec3::new(x, y, 0.0),
        normal: Vec3::Z,
        uv: Vec2::ZERO,
        ..Vertex::default()
    };
    MeshData {
        nodes: vec![MeshNode {
            name: String::new(),
            parent: None,
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: 1.0,
        }],
        primitives: vec![Primitive {
            name: "square".into(),
            node: 0,
            skinned: false,
            material: None,
            levels: vec![Level {
                vertices: vec![
                    corner(-2.0, -2.0),
                    corner(2.0, -2.0),
                    corner(2.0, 2.0),
                    corner(-2.0, 2.0),
                ],
                indices: vec![0, 1, 2, 0, 2, 3],
            }],
        }],
        bounds_min: Vec3::new(-2.0, -2.0, 0.0),
        bounds_max: Vec3::new(2.0, 2.0, 0.0),
        ..MeshData::default()
    }
}

#[test]
#[ignore = "device: GPU"]
fn the_sky_is_drawn_only_where_the_prepass_left_no_geometry() {
    const SIZE: (u32, u32) = (160, 90);
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = Scene::new();
    scene.time = TimeOfDay {
        day: 0,
        fraction: 0.5,
    };
    scene.camera.rotation = Quat::from_rotation_x(20f32.to_radians());
    let data = square();
    let mesh = scene.add_mesh(data.info());
    passes.upload_mesh(&mut gpu, mesh, &data);
    let black = scene.add_material(Material {
        base_color: Vec4::new(0.0, 0.0, 0.0, 1.0),
        ..Material::default()
    });
    // In front of the camera's left half.
    let at = scene.camera.rotation * Vec3::new(-2.0, 0.0, -5.0);
    scene.add_instance(MeshInstance {
        mesh,
        transform: Affine3A::from_rotation_translation(scene.camera.rotation, at),
        max_draw_distance: None,
        casts_shadows: false,
        skinned: false,
        wears: None,
        hidden: Arc::from([]),
        materials: Arc::from([black]),
    });
    // Without the directional light, the black square reflects nothing.
    let (_, image) = draw(&mut gpu, &mut passes, &mut scene, SIZE, |p| {
        p.sky.light = None
    });
    assert_no_gpu_errors(&gpu);
    let at = |x: u32, y: u32| luminance(&image[((y * SIZE.0 + x) * 4) as usize..][..4]);
    assert_eq!(at(40, 45), 0.0, "the square");
    assert!(at(140, 45) > 100.0, "the sky beside it: {}", at(140, 45));
}

/// A camera 2 m up looking north, at noon, where the sky behind a wall in the north is plain.
fn looking_north() -> Scene {
    let mut scene = Scene::new();
    scene.time = TimeOfDay {
        day: 0,
        fraction: 0.5,
    };
    scene.camera.position = Vec3::new(0.0, 2.0, 0.0);
    scene
}

/// Adds a red 40 × 40 m wall facing the camera, `distance` meters north of it.
fn add_wall(gpu: &mut Gpu, passes: &mut Passes, scene: &mut Scene, distance: f32) {
    let data = square();
    let mesh = scene.add_mesh(data.info());
    passes.upload_mesh(gpu, mesh, &data);
    let red = scene.add_material(Material {
        base_color: Vec4::new(0.8, 0.05, 0.05, 1.0),
        ..Material::default()
    });
    scene.add_instance(MeshInstance {
        mesh,
        transform: Affine3A::from_scale_rotation_translation(
            Vec3::splat(10.0),
            Quat::IDENTITY,
            Vec3::new(0.0, 2.0, -distance),
        ),
        max_draw_distance: Some(10_000.0),
        casts_shadows: false,
        skinned: false,
        wears: None,
        hidden: Arc::from([]),
        materials: Arc::from([red]),
    });
}

/// The largest difference between two images' pixels, relative to the brighter one.
fn largest_difference(a: &[f32], b: &[f32]) -> f32 {
    a.chunks(4)
        .zip(b.chunks(4))
        .map(|(p, q)| {
            let (lp, lq) = (luminance(p), luminance(q));
            let rgb = (0..3).map(|c| (p[c] - q[c]).abs()).fold(0.0, f32::max);
            rgb / lp.max(lq).max(1e-6)
        })
        .fold(0.0, f32::max)
}

// The settings half of ENG-REN-070 is checked with tone mapping in crate::passes.
// req: ENG-REN-070
#[test]
#[ignore = "device: GPU"]
fn an_object_at_the_view_distance_is_fully_hidden_by_fog() {
    const SIZE: (u32, u32) = (160, 90);
    const VIEW: f32 = 200.0;
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut empty = looking_north();
    empty.view_distance = VIEW;
    let (_, sky) = draw(&mut gpu, &mut passes, &mut empty, SIZE, |_| {});

    // Fresh passes for each, so each is the first frame of TAA's jitter sequence.
    let wall_at = |gpu: &mut Gpu, distance: f32, view: f32, fog: f32| {
        let mut passes = Passes::new(gpu);
        let mut scene = looking_north();
        scene.view_distance = view;
        scene.weather.fog_density = fog;
        add_wall(gpu, &mut passes, &mut scene, distance);
        draw(gpu, &mut passes, &mut scene, SIZE, |_| {}).1
    };
    // Without a view distance, the wall stands out against the sky.
    let unfogged = wall_at(&mut gpu, VIEW, f32::INFINITY, 0.0);
    assert!(
        largest_difference(&unfogged, &sky) > 0.5,
        "the wall is drawn"
    );
    // At the view distance, nothing of it shows.
    let hidden = wall_at(&mut gpu, VIEW, VIEW, 0.0);
    let off = largest_difference(&hidden, &sky);
    assert!(off < 1e-3, "the wall at the view distance shows by {off}");

    // At half the view distance, distance fog leaves it alone; the weather's fog covers it
    // in part.
    let near = wall_at(&mut gpu, VIEW / 2.0, f32::INFINITY, 0.0);
    let clear = wall_at(&mut gpu, VIEW / 2.0, VIEW, 0.0);
    let off = largest_difference(&clear, &near);
    assert!(off < 1e-3, "distance fog at half the view distance: {off}");
    let foggy = wall_at(&mut gpu, VIEW / 2.0, VIEW, 0.01);
    let center = ((SIZE.1 / 2 * SIZE.0 + SIZE.0 / 2) * 4) as usize;
    let red = |image: &[f32]| image[center] / image[center + 2].max(1e-6);
    assert!(
        red(&foggy) < 0.5 * red(&clear) && red(&foggy) > red(&sky),
        "fog density 0.01 at 100 m: {} between the wall's {} and the sky's {}",
        red(&foggy),
        red(&clear),
        red(&sky)
    );
    assert_no_gpu_errors(&gpu);
}

// req: ENG-REN-022
#[test]
#[ignore = "device: GPU"]
fn a_fog_density_change_changes_the_next_frame() {
    const SIZE: (u32, u32) = (160, 90);
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = looking_north();
    add_wall(&mut gpu, &mut passes, &mut scene, 100.0);
    let center = ((SIZE.1 / 2 * SIZE.0 + SIZE.0 / 2) * 4) as usize;
    let mut red = |scene: &mut Scene| {
        let (_, image) = draw(&mut gpu, &mut passes, scene, SIZE, |_| {});
        image[center] / image[center + 2].max(1e-6)
    };
    let clear = red(&mut scene);
    scene.weather.fog_density = 0.01;
    let foggy = red(&mut scene);
    scene.weather.fog_density = 0.0;
    let again = red(&mut scene);
    assert!(
        foggy < 0.5 * clear,
        "fog density 0.01 at 100 m: {foggy} against {clear}"
    );
    assert!(
        (again / clear - 1.0).abs() < 1e-3,
        "the clear view returns with the fog: {again} against {clear}"
    );
    assert_no_gpu_errors(&gpu);
}

/// The share of blue in the image's light: lower for white and grey clouds than for clear sky.
fn blue_share(image: &[f32]) -> f64 {
    let (mut blue, mut all) = (0.0, 0.0);
    for p in image.chunks(4) {
        blue += f64::from(p[2]);
        all += f64::from(p[0] + p[1] + p[2]);
    }
    blue / all
}

// req: ENG-REN-022
#[test]
#[ignore = "device: GPU"]
fn a_cloud_cover_change_changes_the_next_frame() {
    const SIZE: (u32, u32) = (160, 90);
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = Scene::new();
    scene.time = TimeOfDay {
        day: 0,
        fraction: 0.45,
    };
    scene.camera.rotation = Quat::from_rotation_x(50f32.to_radians());
    let mut frame = |scene: &mut Scene, cover: f32| {
        scene.weather.cloud_cover = cover;
        draw(&mut gpu, &mut passes, scene, SIZE, |_| {}).1
    };
    let clear = frame(&mut scene, 0.0);
    let cloudy = frame(&mut scene, 0.6);
    let overcast = frame(&mut scene, 1.0);
    let again = frame(&mut scene, 0.0);
    let (a, b, c) = (
        blue_share(&clear),
        blue_share(&cloudy),
        blue_share(&overcast),
    );
    assert!(b < a - 0.02, "clouds grey the blue sky: {b} against {a}");
    assert!(c < b, "more cover, more cloud: {c} against {b}");
    assert_eq!(clear, again, "the clear sky returns when the clouds go");
    assert_no_gpu_errors(&gpu);
}

/// The horizontal shift in pixels, within ±`range`, that best maps `a`'s middle rows onto `b`'s.
fn best_shift(a: &[f32], b: &[f32], size: (u32, u32), range: i32) -> i32 {
    let (w, h) = (size.0 as i32, size.1 as i32);
    let at = |image: &[f32], x: i32, y: i32| luminance(&image[((y * w + x) * 4) as usize..][..4]);
    (-range..=range)
        .map(|shift| {
            let mut sum = 0.0;
            for y in h / 3..2 * h / 3 {
                for x in range..w - range {
                    sum += f64::from((at(a, x, y) - at(b, x + shift, y)).abs());
                }
            }
            (shift, sum)
        })
        .min_by(|p, q| p.1.total_cmp(&q.1))
        .map_or(0, |(shift, _)| shift)
}

// req: ENG-REN-022
#[test]
#[ignore = "device: GPU"]
fn the_wind_drifts_the_clouds_along_it_and_they_stay_put_as_the_camera_moves() {
    const SIZE: (u32, u32) = (160, 90);
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = Scene::new();
    scene.time = TimeOfDay {
        day: 0,
        fraction: 0.45,
    };
    // Looking north, 60° up, so east is to the right.
    scene.camera.rotation = Quat::from_rotation_x(60f32.to_radians());
    scene.weather.cloud_cover = 0.6;
    scene.weather.wind_direction = Vec3::X;
    scene.simulated_seconds = 10.0;
    let mut frame = |scene: &mut Scene| draw(&mut gpu, &mut passes, scene, SIZE, |_| {}).1;
    let still = frame(&mut scene);
    assert_eq!(still, frame(&mut scene), "no wind, no drift");
    // 20 m/s for 10 s: 200 m east, about 9 pixels at the layer's 1.7 km along the view.
    scene.weather.wind_strength = 20.0;
    let moved = frame(&mut scene);
    let shift = best_shift(&still, &moved, SIZE, 16);
    assert!(
        (5..=13).contains(&shift),
        "the clouds moved {shift} pixels east"
    );
    // A paused game simulates no time, so its clouds hold still.
    scene.simulated_seconds = 0.0;
    assert_eq!(moved, frame(&mut scene), "paused, no drift");
    // Walking 200 m east under still air, the clouds keep their place over the ground, so
    // they move west in the view by as much.
    scene.weather.wind_strength = 0.0;
    let before = frame(&mut scene);
    scene.camera.position.x += 200.0;
    let walked = frame(&mut scene);
    let shift = best_shift(&before, &walked, SIZE, 16);
    assert!(
        (-13..=-5).contains(&shift),
        "the clouds moved {shift} pixels east"
    );
    assert_no_gpu_errors(&gpu);
}

/// The light of the pixels brighter than the image's median, above the median.
fn above_median(image: &[f32]) -> f64 {
    let mut lum: Vec<f32> = image.chunks(4).map(luminance).collect();
    lum.sort_by(f32::total_cmp);
    let median = lum[lum.len() / 2];
    lum.iter().map(|&l| f64::from((l - median).max(0.0))).sum()
}

// req: ENG-REN-022
#[test]
#[ignore = "device: GPU"]
fn stars_show_in_the_night_sky_and_clouds_hide_them() {
    const SIZE: (u32, u32) = (320, 180);
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = Scene::new();
    // Midnight of day 14, with a new moon.
    scene.time = TimeOfDay {
        day: 14,
        fraction: 0.0,
    };
    scene.camera.rotation = Quat::from_rotation_x(60f32.to_radians());
    let (prepared, clear) = draw(&mut gpu, &mut passes, &mut scene, SIZE, |_| {});
    assert!(prepared.sky.moon_illumination < 0.01);
    let points = clear.chunks(4).filter(|p| luminance(p) > 0.1).count();
    let sky = mean_luminance(&clear);
    assert!(
        points >= 100,
        "{points} star pixels over a night sky of {sky} cd/m²"
    );
    scene.weather.cloud_cover = 1.0;
    let (_, overcast) = draw(&mut gpu, &mut passes, &mut scene, SIZE, |_| {});
    let (seen, hidden) = (above_median(&clear), above_median(&overcast));
    assert!(
        hidden < 0.1 * seen,
        "starlight {hidden} under clouds against {seen}"
    );
    // The stars turn with the time of day.
    scene.weather.cloud_cover = 0.0;
    scene.time.fraction = 0.01;
    let (_, later) = draw(&mut gpu, &mut passes, &mut scene, SIZE, |_| {});
    assert_ne!(clear, later);
    assert_no_gpu_errors(&gpu);
}

/// A white floor 2 m below a camera looking straight down.
fn looking_at_a_floor(gpu: &mut Gpu, passes: &mut Passes) -> Scene {
    let mut scene = Scene::new();
    scene.camera.position = Vec3::new(0.0, 2.0, 0.0);
    scene.camera.rotation = Quat::from_rotation_x(-90f32.to_radians());
    let data = square();
    let mesh = scene.add_mesh(data.info());
    passes.upload_mesh(gpu, mesh, &data);
    let white = scene.add_material(Material {
        base_color: Vec4::ONE,
        roughness: 1.0,
        metallic: 0.0,
        ..Material::default()
    });
    scene.add_instance(MeshInstance {
        mesh,
        transform: Affine3A::from_rotation_translation(
            Quat::from_rotation_x(-90f32.to_radians()),
            Vec3::ZERO,
        ),
        max_draw_distance: None,
        casts_shadows: false,
        skinned: false,
        wears: None,
        hidden: Arc::from([]),
        materials: Arc::from([white]),
    });
    scene
}

// req: ENG-REN-022
#[test]
#[ignore = "device: GPU"]
fn sky_ambient_follows_the_sky() {
    const SIZE: (u32, u32) = (64, 36);
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = looking_at_a_floor(&mut gpu, &mut passes);
    // The floor's mean color with the directional light removed, so only sky ambient and
    // sky reflections light it.
    let mut floor = |scene: &mut Scene, fraction: f64| {
        scene.time.fraction = fraction;
        let (_, image) = draw(&mut gpu, &mut passes, scene, SIZE, |p| p.sky.light = None);
        let n = (image.len() / 4) as f32;
        let sum = image
            .chunks(4)
            .fold([0.0f32; 3], |s, p| [s[0] + p[0], s[1] + p[1], s[2] + p[2]]);
        sum.map(|c| c / n)
    };
    let noon = floor(&mut scene, 0.5);
    let lum = |c: [f32; 3]| luminance(&c);
    assert!(
        lum(noon) > 1_000.0,
        "the noon sky lights the floor: {noon:?}"
    );
    assert!(noon[2] > noon[0], "a blue sky lights it bluish: {noon:?}");
    // The sun 4° below the horizon after sunset: no directional light, a dim twilight sky.
    let params = SkyParams::default();
    let dusk = (0..1000)
        .map(|i| 0.75 + f64::from(i) * 1e-4)
        .find(|&f| params.sun(f).y.asin().to_degrees() <= -4.0)
        .unwrap();
    let twilight = floor(&mut scene, dusk);
    assert!(
        lum(twilight) > 0.0 && lum(twilight) < 0.05 * lum(noon),
        "twilight {twilight:?} against noon {noon:?}"
    );
    // Clouds grey the sky, and the light on the floor follows in the next frame.
    scene.weather.cloud_cover = 1.0;
    let overcast = floor(&mut scene, 0.5);
    assert!(
        overcast[2] / overcast[0] < noon[2] / noon[0] - 0.05,
        "overcast {overcast:?} against clear {noon:?}"
    );
    assert_no_gpu_errors(&gpu);
}

// req: ENG-REN-022
#[test]
#[ignore = "device: GPU"]
fn a_region_s_own_cloud_texture_replaces_the_engine_s() {
    const SIZE: (u32, u32) = (64, 36);
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = Scene::new();
    scene.time = TimeOfDay {
        day: 0,
        fraction: 0.45,
    };
    scene.camera.rotation = Quat::from_rotation_x(60f32.to_radians());
    scene.weather.cloud_cover = 0.6;
    let (_, own) = draw(&mut gpu, &mut passes, &mut scene, SIZE, |_| {});
    // A texture of no density at all: a clear sky at any cover below 1.
    let data = TextureData {
        format: TextureFormat::Bc4,
        width: 4,
        height: 4,
        base: 0,
        levels: vec![vec![0; 8], vec![0; 8], vec![0; 8]],
    };
    let texture = scene.add_texture(data.info());
    passes.upload_texture(&mut gpu, texture, &data);
    scene.sky.clouds = Some(texture);
    let (_, region) = draw(&mut gpu, &mut passes, &mut scene, SIZE, |_| {});
    scene.weather.cloud_cover = 0.0;
    let (_, clear) = draw(&mut gpu, &mut passes, &mut scene, SIZE, |_| {});
    assert_ne!(own, region);
    assert_eq!(region, clear, "the region's empty texture shows no clouds");
    assert_no_gpu_errors(&gpu);
}
