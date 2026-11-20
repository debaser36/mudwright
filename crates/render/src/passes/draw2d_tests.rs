use mudwright_core::math::Vec2;

use super::tests::fill_image;
use super::*;
use crate::draw2d::{Rect2d, Texture2d, Vertex2d};
use crate::testing::{assert_no_gpu_errors, gpu, read_rgba8};
use crate::texture::TextureFormat;

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect2d {
    Rect2d::new(Vec2::new(x0, y0), Vec2::new(x1, y1))
}

/// Draws one frame to size the targets, then one with `color` as its 3D image and `list` over
/// it, into output texture 0, and reads that back.
fn draw_frame(
    gpu: &mut Gpu,
    passes: &mut Passes,
    output: (u32, u32),
    settings: &GraphicsSettings,
    color: impl Fn(u32, u32) -> [f32; 3],
    list: DrawList2d,
) -> Vec<[u8; 4]> {
    gpu.begin_frame();
    passes.draw(gpu, output, settings, 1);
    fill_image(gpu, passes, color);
    passes.submit_2d(list);
    gpu.begin_frame();
    passes.draw(gpu, output, settings, 0);
    let texture = passes.output(0).unwrap().clone();
    read_rgba8(gpu, &texture)
}

/// The test font's atlas page: 32×16 coverage texels holding glyph 0, vertical one-texel
/// stems with a half-covered top row, at texels (0, 0) to (8, 12), and glyph 1, a one-texel
/// checker of full and quarter coverage, at (8, 0) to (16, 12).
const PAGE: (u32, u32) = (32, 16);
const GLYPH: (u32, u32) = (8, 12);

fn glyph_coverage(glyph: u32, x: u32, y: u32) -> u8 {
    match glyph {
        0 if x % 2 == 1 => 0,
        0 if y == 0 => 128,
        0 => 255,
        _ if (x + y).is_multiple_of(2) => 255,
        _ => 64,
    }
}

fn page_texels() -> Vec<u8> {
    let mut texels = vec![0; (PAGE.0 * PAGE.1) as usize];
    for glyph in 0..2 {
        for y in 0..GLYPH.1 {
            for x in 0..GLYPH.0 {
                let i = y * PAGE.0 + glyph * GLYPH.0 + x;
                texels[i as usize] = glyph_coverage(glyph, x, y);
            }
        }
    }
    texels
}

/// Adds glyph `glyph` with its top-left corner at `(x, y)`, texel for pixel.
fn add_glyph(list: &mut DrawList2d, page: Image2dHandle, glyph: u32, (x, y): (u32, u32)) {
    let (w, h) = (GLYPH.0 as f32, GLYPH.1 as f32);
    let (x, y) = (x as f32, y as f32);
    let u = (glyph * GLYPH.0) as f32 / PAGE.0 as f32;
    let uv = rect(u, 0.0, u + w / PAGE.0 as f32, h / PAGE.1 as f32);
    list.quad(rect(x, y, x + w, y + h), uv, TEXT, Texture2d::Image(page));
}

const TEXT: [u8; 4] = [240, 220, 120, 255];
const PANEL_COLOR: [u8; 4] = [30, 30, 60, 255];
/// The panel behind the text: (30, 50) to (290, 130).
const PANEL: [u32; 4] = [30, 50, 290, 130];
/// The word's glyphs, drawn 9 pixels apart from (40, 60).
const WORD: [u32; 6] = [0, 1, 0, 1, 1, 0];
const WORD_AT: (u32, u32) = (40, 60);
/// A second line, drawn from (40, 92) and clipped at x = 60.
const CLIPPED_AT: (u32, u32) = (40, 92);
const CLIP_RIGHT: u32 = 60;

/// A test UI screen: a panel holding a word and a clipped line of the test font.
fn ui_screen(page: Image2dHandle) -> DrawList2d {
    let mut list = DrawList2d::new();
    let [x0, y0, x1, y1] = PANEL.map(|v| v as f32);
    list.quad(
        rect(x0, y0, x1, y1),
        Rect2d::UNIT,
        PANEL_COLOR,
        Texture2d::None,
    );
    for (i, &glyph) in (0..).zip(&WORD) {
        add_glyph(&mut list, page, glyph, (WORD_AT.0 + i * 9, WORD_AT.1));
    }
    list.set_clip(Some(rect(0.0, 0.0, CLIP_RIGHT as f32, 180.0)));
    for (i, &glyph) in (0..).zip(&WORD) {
        add_glyph(&mut list, page, glyph, (CLIPPED_AT.0 + i * 9, CLIPPED_AT.1));
    }
    list
}

/// The text color at `coverage` over the panel, blended in sRGB encoding.
fn over_panel(coverage: u8) -> [u8; 4] {
    let c = f32::from(coverage) / 255.0;
    std::array::from_fn(|i| {
        (f32::from(TEXT[i]) * c + f32::from(PANEL_COLOR[i]) * (1.0 - c)).round() as u8
    })
}

fn near(a: [u8; 4], b: [u8; 4], tolerance: u8) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= tolerance)
}

// req: ENG-REN-067
#[test]
#[ignore = "device: GPU"]
fn ui_text_draws_the_same_pixels_at_50_and_at_100_percent_render_scale() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    let page = passes
        .create_image_2d(&mut gpu, PAGE.0, PAGE.1, Image2dFormat::Coverage)
        .unwrap();
    assert!(passes.write_image_2d(&mut gpu, page, (0, 0), PAGE, &page_texels()));
    let output = (320, 180);
    // A one-pixel checker in the 3D image, which upscaling from 50 % blurs.
    let world = |x: u32, y: u32| {
        if (x + y).is_multiple_of(2) {
            [0.9, 0.2, 0.2]
        } else {
            [0.05, 0.05, 0.3]
        }
    };
    let [full, half] = [100, 50].map(|scale| {
        let settings = GraphicsSettings {
            render_scale: scale,
            ..GraphicsSettings::default()
        };
        let pixels = draw_frame(
            &mut gpu,
            &mut passes,
            output,
            &settings,
            world,
            ui_screen(page),
        );
        assert_eq!(passes.stats().output, output);
        assert_eq!(pixels.len(), (output.0 * output.1) as usize);
        pixels
    });
    assert_eq!(passes.stats().image, (160, 90));
    let at = |pixels: &[[u8; 4]], x: u32, y: u32| pixels[(y * output.0 + x) as usize];

    // The 3D image around the panel differs between the scales, the UI screen doesn't.
    let outside = (0..output.1)
        .flat_map(|y| (0..PANEL[0]).map(move |x| (x, y)))
        .filter(|&(x, y)| at(&full, x, y) != at(&half, x, y))
        .count();
    assert!(outside > 1000, "the 3D image follows the render scale");
    for y in PANEL[1]..PANEL[3] {
        for x in PANEL[0]..PANEL[2] {
            assert_eq!(
                at(&full, x, y),
                at(&half, x, y),
                "the UI screen's pixel ({x}, {y}) is the same at 50 % as at 100 %"
            );
        }
    }

    // At 50 %, each glyph texel is one pixel of the output, as at full resolution.
    for (i, &glyph) in (0..).zip(&WORD) {
        for y in 0..GLYPH.1 {
            for x in 0..GLYPH.0 {
                let pixel = at(&half, WORD_AT.0 + i * 9 + x, WORD_AT.1 + y);
                let expected = over_panel(glyph_coverage(glyph, x, y));
                assert!(
                    near(pixel, expected, 1),
                    "glyph {i} texel ({x}, {y}): {pixel:?}, expected {expected:?}"
                );
            }
        }
    }
    // The clipped line shows left of the clip only.
    for y in CLIPPED_AT.1..CLIPPED_AT.1 + GLYPH.1 {
        for x in CLIP_RIGHT..CLIPPED_AT.0 + 6 * 9 {
            assert_eq!(at(&half, x, y), PANEL_COLOR, "({x}, {y}) is clipped");
        }
    }
    let (glyph_x, glyph_y) = (CLIPPED_AT.0, CLIPPED_AT.1 + 1);
    assert!(near(at(&half, glyph_x, glyph_y), over_panel(255), 1));
    assert_no_gpu_errors(&gpu);
}

#[test]
#[ignore = "device: GPU"]
fn draw_lists_sample_images_and_texture_assets_over_frames_without_the_world() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    let settings = GraphicsSettings::default();
    let output = (64, 64);

    let ui = TextureHandle::new(7, 1);
    let missing = TextureHandle::new(8, 1);
    let texel = TextureData {
        format: TextureFormat::Rgba8Srgb,
        width: 1,
        height: 1,
        base: 0,
        levels: vec![vec![200, 100, 50, 128]],
    };
    passes.upload_texture(&mut gpu, ui, &texel);
    let rgba = passes
        .create_image_2d(&mut gpu, 2, 1, Image2dFormat::Rgba)
        .unwrap();
    let premultiplied = [0, 128, 0, 128, 0, 0, 255, 255];
    assert!(passes.write_image_2d(&mut gpu, rgba, (0, 0), (2, 1), &premultiplied));
    let page = passes
        .create_image_2d(&mut gpu, 4, 4, Image2dFormat::Coverage)
        .unwrap();
    assert!(passes.write_image_2d(&mut gpu, page, (1, 1), (2, 2), &[255; 4]));
    assert!(!passes.write_image_2d(&mut gpu, page, (3, 3), (2, 2), &[255; 4]));
    assert!(!passes.write_image_2d(&mut gpu, page, (0, 0), (2, 2), &[255; 3]));
    let gone = passes
        .create_image_2d(&mut gpu, 1, 1, Image2dFormat::Rgba)
        .unwrap();
    assert!(passes.remove_image_2d(&mut gpu, gone));
    assert!(!passes.remove_image_2d(&mut gpu, gone));
    assert!(!passes.write_image_2d(&mut gpu, gone, (0, 0), (1, 1), &[0; 4]));
    assert_eq!(
        passes.create_image_2d(&mut gpu, 0, 4, Image2dFormat::Rgba),
        None
    );

    let white = [255; 4];
    let mut list = DrawList2d::new();
    list.quad(
        rect(0.0, 0.0, 64.0, 64.0),
        Rect2d::UNIT,
        [0, 0, 0, 255],
        Texture2d::None,
    );
    list.quad(
        rect(0.0, 0.0, 8.0, 8.0),
        Rect2d::UNIT,
        white,
        Texture2d::Texture(ui),
    );
    list.quad(
        rect(8.0, 0.0, 10.0, 1.0),
        Rect2d::UNIT,
        white,
        Texture2d::Image(rgba),
    );
    list.quad(
        rect(16.0, 0.0, 20.0, 4.0),
        Rect2d::UNIT,
        white,
        Texture2d::Image(page),
    );
    // The placeholder's top-left 32×32 texels, one per pixel.
    let quarter = rect(0.0, 0.0, 0.5, 0.5);
    list.quad(
        rect(32.0, 0.0, 64.0, 32.0),
        quarter,
        white,
        Texture2d::Texture(missing),
    );
    list.quad(
        rect(40.0, 40.0, 48.0, 48.0),
        Rect2d::UNIT,
        white,
        Texture2d::Image(gone),
    );
    let corner = |x: f32, y: f32| Vertex2d {
        position: Vec2::new(x, y),
        uv: Vec2::ZERO,
        color: [255, 0, 0, 255],
    };
    let triangle = [corner(0.0, 48.0), corner(16.0, 48.0), corner(0.0, 64.0)];
    assert!(list.mesh(&triangle, &[0, 1, 2], Texture2d::None));
    let pixels = draw_frame(
        &mut gpu,
        &mut passes,
        output,
        &settings,
        |_, _| [0.0; 3],
        list,
    );
    let at = |x: u32, y: u32| pixels[(y * output.0 + x) as usize];

    // sRGB 200, 100, 50 at half alpha over black.
    assert!(near(at(4, 4), [100, 50, 25, 255], 2), "{:?}", at(4, 4));
    assert!(near(at(8, 0), [0, 128, 0, 255], 1), "{:?}", at(8, 0));
    assert!(near(at(9, 0), [0, 0, 255, 255], 1), "{:?}", at(9, 0));
    for y in 0..4 {
        for x in 0..4 {
            let covered = (1..3).contains(&x) && (1..3).contains(&y);
            let expected = if covered { white } else { [0, 0, 0, 255] };
            assert_eq!(at(16 + x, y), expected, "page texel ({x}, {y})");
        }
    }
    assert!(
        near(at(34, 2), crate::PLACEHOLDER_MAGENTA, 1),
        "{:?}",
        at(34, 2)
    );
    assert_eq!(at(44, 44), [0, 0, 0, 255], "a removed image draws nothing");
    assert_eq!(at(2, 50), [255, 0, 0, 255]);
    assert_eq!(at(14, 62), [0, 0, 0, 255]);

    // A skipped frame drops its lists.
    let mut list = DrawList2d::new();
    list.quad(
        rect(0.0, 0.0, 64.0, 64.0),
        Rect2d::UNIT,
        white,
        Texture2d::None,
    );
    passes.submit_2d(list);
    passes.skip_frame();
    gpu.begin_frame();
    passes.draw(&mut gpu, output, &settings, 0);
    let texture = passes.output(0).unwrap().clone();
    let pixels = read_rgba8(&mut gpu, &texture);
    assert_eq!(
        pixels[0],
        [0, 0, 0, 255],
        "the black 3D image, without the list"
    );
    assert_no_gpu_errors(&gpu);
}
