use mudwright_core::math::{Vec2, Vec3, Vec4};

use super::*;
use crate::draw2d::{DrawList2d, Rect2d, Texture2d};
use crate::material::Material;
use crate::opaque::tests::{instance, quad, settings, with_mesh};
use crate::passes::Passes;
use crate::scene::Scene;
use crate::testing::{assert_no_gpu_errors, gpu, read_rgba8};

const PIXELS: usize = (THUMBNAIL_SIZE.0 * THUMBNAIL_SIZE.1) as usize;
const MENU: [u8; 4] = [255, 0, 255, 255];

fn image(value: u8) -> Vec<u8> {
    vec![value; PIXELS * 4]
}

// req: ENG-REN-081
#[test]
fn a_served_thumbnail_is_a_320_by_180_png() {
    let requests = ThumbnailRequests::default();
    let ticket = requests.request();
    assert!(!ticket.is_done());
    requests.serve_without_gpu(&image(200));
    assert!(ticket.is_done());
    let png = ticket.wait_png().unwrap();
    let decoder = ::png::Decoder::new(std::io::Cursor::new(png));
    let mut reader = decoder.read_info().unwrap();
    let info = reader.info();
    assert_eq!((info.width, info.height), THUMBNAIL_SIZE);
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut pixels).unwrap();
    assert!(pixels.iter().all(|&v| v == 200));
}

// req: ENG-REN-081
#[test]
fn a_readback_delayed_to_150_ms_gives_no_thumbnail() {
    let requests = ThumbnailRequests::default();
    requests.delay_readback(Duration::from_millis(150));
    let ticket = requests.request();
    requests.serve_without_gpu(&image(10));
    let start = Instant::now();
    assert!(ticket.wait().is_none());
    assert!(
        start.elapsed() < THUMBNAIL_TIMEOUT,
        "a readback that completes past the timeout isn't waited for"
    );

    // One that never completes is given up at the timeout.
    let ticket = requests.request();
    assert!(ticket.wait().is_none());
    assert_eq!(requests.pending(), 1);
}

// req: ENG-REN-081
#[test]
fn a_frame_without_a_3d_image_gives_no_thumbnail() {
    let requests = ThumbnailRequests::default();
    let ticket = requests.request();
    requests.drop_pending();
    assert!(ticket.is_done());
    assert!(ticket.wait().is_none());
}

fn to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// The thumbnail of a captured image of `size`, as the shader computes it: the centered 16:9
/// part, each pixel averaging in linear light the texels its footprint touches.
fn downscale(image: &[[u8; 4]], size: (u32, u32)) -> Vec<[u8; 3]> {
    let (w, h) = size;
    let crop = if w * 9 > h * 16 {
        (h * 16 / 9, h)
    } else {
        (w, w * 9 / 16)
    };
    let origin = ((w - crop.0) / 2, (h - crop.1) / 2);
    let (tw, th) = THUMBNAIL_SIZE;
    let span = |p: u32, origin: u32, crop: u32, t: u32| {
        let lo = origin + p * crop / t;
        (lo, (origin + ((p + 1) * crop).div_ceil(t)).max(lo + 1))
    };
    let mut out = Vec::with_capacity(PIXELS);
    for py in 0..th {
        let (y0, y1) = span(py, origin.1, crop.1, th);
        for px in 0..tw {
            let (x0, x1) = span(px, origin.0, crop.0, tw);
            let mut sum = [0f32; 3];
            for y in y0..y1 {
                for x in x0..x1 {
                    let texel = image[(y * w + x) as usize];
                    for (s, &v) in sum.iter_mut().zip(&texel) {
                        *s += to_linear(f32::from(v) / 255.0);
                    }
                }
            }
            let n = ((x1 - x0) * (y1 - y0)) as f32;
            out.push(sum.map(|s| (to_srgb(s / n) * 255.0).round() as u8));
        }
    }
    out
}

/// A scene of four emissive quads of different colors in a row, so a wrong crop shows.
fn row_of_quads(gpu: &mut Gpu, passes: &mut Passes) -> Scene {
    let (mut scene, mesh) = with_mesh(gpu, passes, &quad(4.0, 4.0));
    let colors = [
        Vec3::new(1.0, 0.1, 0.1),
        Vec3::new(0.1, 1.0, 0.1),
        Vec3::new(0.1, 0.1, 1.0),
        Vec3::ONE,
    ];
    for (i, emissive) in colors.into_iter().enumerate() {
        let material = scene.add_material(Material {
            base_color: Vec4::new(0.0, 0.0, 0.0, 1.0),
            emissive,
            ..Material::default()
        });
        let x = -9.0 + 6.0 * i as f32;
        scene.add_instance(instance(
            mesh,
            Vec3::new(x, 0.5 * i as f32, -10.0),
            material,
        ));
    }
    scene
}

/// A pause menu: a magenta panel over the middle of the screen.
fn menu(output: (u32, u32)) -> DrawList2d {
    let (w, h) = (output.0 as f32, output.1 as f32);
    let mut list = DrawList2d::new();
    list.quad(
        Rect2d::new(Vec2::new(w * 0.25, h * 0.25), Vec2::new(w * 0.75, h * 0.75)),
        Rect2d::UNIT,
        MENU,
        Texture2d::None,
    );
    list
}

/// Draws one frame of `scene` at `output` with a thumbnail requested and the menu over it,
/// then the same frame without the menu, and returns the thumbnail and that frame's image.
fn capture(
    gpu: &mut Gpu,
    passes: &mut Passes,
    scene: &mut Scene,
    output: (u32, u32),
) -> (Vec<[u8; 4]>, Vec<[u8; 4]>) {
    let aspect = output.0 as f32 / output.1 as f32;
    let s = settings();
    let mut draw = |gpu: &mut Gpu, passes: &mut Passes, list: Option<DrawList2d>| {
        let prepared = scene.prepare(aspect, &s);
        if let Some(list) = list {
            passes.submit_2d(list);
        }
        gpu.begin_frame();
        passes.draw_world(gpu, scene, &prepared, output, &s, 0);
    };
    draw(gpu, passes, None);
    let ticket = passes.thumbnails().request();
    draw(gpu, passes, Some(menu(output)));
    let shown = read_rgba8(gpu, passes.output(0).unwrap());
    assert!(
        shown.contains(&MENU),
        "the menu is drawn over the frame's image"
    );
    // The readback completes in a later frame's poll.
    draw(gpu, passes, None);
    let thumbnail = ticket.wait().expect("the frame drew a 3D image");
    let image = read_rgba8(gpu, passes.output(0).unwrap());
    (thumbnail.as_chunks::<4>().0.to_vec(), image)
}

// req: ENG-REN-081
#[test]
#[ignore = "device: GPU"]
fn a_thumbnail_is_the_centered_16_9_part_of_the_3d_image_without_the_menu() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.thumbnails().set_timeout(Duration::from_secs(60));
    passes.fix_exposure(Some(1.0));
    let mut scene = row_of_quads(&mut gpu, &mut passes);
    for output in [(1280, 720), (960, 720), (1680, 720)] {
        let (thumbnail, image) = capture(&mut gpu, &mut passes, &mut scene, output);
        assert_eq!(thumbnail.len(), PIXELS, "{output:?}: 320 × 180");
        let expected = downscale(&image, output);
        let off = thumbnail
            .iter()
            .zip(&expected)
            .filter(|(t, e)| t.iter().zip(e.iter()).any(|(a, b)| a.abs_diff(*b) > 2))
            .count();
        assert_eq!(off, 0, "{output:?}: pixels off the downscaled frame");
        assert!(
            !thumbnail
                .iter()
                .any(|p| p[0] > 200 && p[1] < 60 && p[2] > 200),
            "{output:?}: the menu's pixels are in the thumbnail"
        );
    }
    assert_no_gpu_errors(&gpu);
}

// req: ENG-REN-081
#[test]
#[ignore = "device: GPU"]
fn a_frame_drawn_without_the_world_gives_no_thumbnail() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let ticket = passes.thumbnails().request();
    gpu.begin_frame();
    passes.draw(&mut gpu, (1280, 720), &settings(), 0);
    assert!(ticket.is_done());
    assert!(ticket.wait().is_none());
    let ticket = passes.thumbnails().request();
    passes.skip_frame();
    assert!(ticket.wait().is_none(), "a skipped frame draws no 3D image");
    assert_no_gpu_errors(&gpu);
}

// req: ENG-REN-082
#[test]
#[ignore = "device: GPU"]
fn capturing_a_thumbnail_waits_for_no_gpu_work() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut scene = row_of_quads(&mut gpu, &mut passes);
    passes.slow_gpu(&mut gpu, 200_000);
    let output = (1280, 720);
    let s = settings();
    let ticket = passes.thumbnails().request();
    let prepared = scene.prepare(16.0 / 9.0, &s);
    gpu.begin_frame();
    passes.draw_world(&mut gpu, &scene, &prepared, output, &s, 0);
    assert!(
        !ticket.is_done(),
        "the frame returns before its readback completes"
    );
    // Later frames poll the device without waiting and serve it, at the latest once the
    // frame's slot in flight is reused.
    let mut frames = 0;
    while !ticket.is_done() {
        let prepared = scene.prepare(16.0 / 9.0, &s);
        gpu.begin_frame();
        passes.draw_world(&mut gpu, &scene, &prepared, output, &s, 0);
        frames += 1;
        assert!(frames <= crate::FRAMES_IN_FLIGHT + 1, "never served");
    }
    assert_no_gpu_errors(&gpu);
}
