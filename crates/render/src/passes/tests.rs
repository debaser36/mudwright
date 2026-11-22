use super::*;
use crate::testing::{assert_no_gpu_errors, gpu, read_rgba8};

fn settings(render_scale: u8) -> GraphicsSettings {
    GraphicsSettings {
        render_scale,
        ..GraphicsSettings::default()
    }
}

/// Fills the 3D image with HDR colors from `color(x, y)`.
pub(super) fn fill_image(gpu: &Gpu, passes: &Passes, color: impl Fn(u32, u32) -> [f32; 3]) {
    let image = passes.image().unwrap();
    let (width, height) = (image.width(), image.height());
    let mut data = Vec::with_capacity((width * height * 8) as usize);
    for y in 0..height {
        for x in 0..width {
            let [r, g, b] = color(x, y);
            for value in [r, g, b, 1.0] {
                data.extend_from_slice(&f16_bits(value).to_le_bytes());
            }
        }
    }
    gpu.queue().write_texture(
        image.as_image_copy(),
        &data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 8),
            rows_per_image: None,
        },
        image.size(),
    );
}

/// Draws one frame to size the targets, fills the 3D image, draws it into output texture 0,
/// and reads that back.
fn render(
    gpu: &mut Gpu,
    passes: &mut Passes,
    output: (u32, u32),
    settings: &GraphicsSettings,
    color: impl Fn(u32, u32) -> [f32; 3],
) -> (FrameStats, Vec<[u8; 4]>) {
    gpu.begin_frame();
    passes.draw(gpu, output, settings, 1);
    fill_image(gpu, passes, color);
    gpu.begin_frame();
    let stats = passes.draw(gpu, output, settings, 0);
    let output = passes.output(0).unwrap().clone();
    (stats, read_rgba8(gpu, &output))
}

#[test]
fn half_floats_round_to_nearest_and_saturate() {
    assert_eq!(f16_bits(0.0), 0);
    assert_eq!(f16_bits(1.0), 0x3c00);
    assert_eq!(f16_bits(0.5), 0x3800);
    assert_eq!(f16_bits(10.0), 0x4900);
    assert_eq!(f16_bits(-2.0), 0xc000);
    assert_eq!(f16_bits(65504.0), 0x7bff);
    assert_eq!(f16_bits(1.0e6), 0x7c00);
    assert_eq!(f16_bits(1.0e-9), 0);
    // 1/3 is 0x3555 to nearest, not the truncated 0x3554.
    assert_eq!(f16_bits(1.0 / 3.0), 0x3555);
}

// req: ENG-REN-023
#[test]
#[ignore = "device: GPU"]
fn the_3d_image_renders_at_the_render_scale_and_is_upscaled_to_the_output() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    for (scale, image) in [(50, (960, 540)), (67, (1286, 723))] {
        let (stats, pixels) = render(
            &mut gpu,
            &mut passes,
            (1920, 1080),
            &settings(scale),
            |_, _| [0.18, 0.18, 0.18],
        );
        assert_eq!(
            stats,
            FrameStats {
                image,
                output: (1920, 1080)
            }
        );
        assert_eq!(passes.stats(), stats);
        assert_eq!(passes.output(0).unwrap().width(), 1920);
        assert_eq!(passes.output(0).unwrap().height(), 1080);
        assert_eq!(pixels.len(), 1920 * 1080);
        // The upscaled image covers the whole output.
        let first = pixels[0];
        assert!(first[0] > 50, "mid-gray is drawn, got {first:?}");
        assert!(
            pixels.iter().all(|p| *p == first),
            "a uniform 3D image upscales to a uniform output at {scale} %"
        );
    }
    assert_no_gpu_errors(&gpu);
}

// req: ENG-REN-026
#[test]
#[ignore = "device: GPU"]
fn the_3d_image_follows_the_output_size_from_the_next_frame() {
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    let full = settings(100);
    gpu.begin_frame();
    let stats = passes.draw(&mut gpu, (1280, 720), &full, 0);
    assert_eq!(stats.image, (1280, 720));
    gpu.wait_idle();
    let memory = gpu.memory();

    // A resize, then a move to a display with scale factor 1.5: the window's physical size
    // becomes 1.5 times its logical 1280x720.
    for output in [(1600, 900), (1920, 1080)] {
        gpu.begin_frame();
        let stats = passes.draw(&mut gpu, output, &full, 0);
        assert_eq!(
            stats.image, output,
            "the first frame after the change has its size"
        );
        assert_eq!(stats.output, output);
        assert_eq!(passes.output(0).unwrap().width(), output.0);
        assert!(
            gpu.pending_releases() > 0,
            "the old targets wait for their frames"
        );
    }
    gpu.wait_idle();
    assert_eq!(gpu.pending_releases(), 0);
    assert!(gpu.memory().textures > memory.textures);

    gpu.begin_frame();
    passes.draw(&mut gpu, (0, 0), &full, 0);
    assert_eq!(
        passes.stats().image,
        (1920, 1080),
        "a hidden window's empty size draws nothing and keeps the targets"
    );
    assert_no_gpu_errors(&gpu);
}

// req: ENG-REN-040
#[test]
#[ignore = "device: GPU"]
fn the_neutral_grading_table_changes_nothing() {
    assert!(
        !format!("{:?}", GraphicsSettings::default())
            .to_lowercase()
            .contains("grading"),
        "color grading isn't a graphics setting"
    );
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    // Every channel sweeps the tone-mapped range, at different rates.
    let ramp = |x: u32, y: u32| {
        [
            x as f32 / 32.0,
            y as f32 / 16.0,
            ((x * 7 + y * 3) % 64) as f32 / 40.0,
        ]
    };
    let (_, graded) = render(&mut gpu, &mut passes, (64, 64), &settings(100), ramp);
    passes.skip_grading(true);
    let (_, skipped) = render(&mut gpu, &mut passes, (64, 64), &settings(100), ramp);
    let distinct: std::collections::HashSet<_> = skipped.iter().map(|p| p[0]).collect();
    assert!(distinct.len() > 40, "the ramp covers many values");
    // 0.5 % of 255 is 1.275, so a pixel may differ by one step per channel.
    for (i, (a, b)) in graded.iter().zip(&skipped).enumerate() {
        for c in 0..3 {
            assert!(
                a[c].abs_diff(b[c]) <= 1,
                "pixel {i}: graded {a:?} against ungraded {b:?}"
            );
        }
    }
    assert_no_gpu_errors(&gpu);
}

// The test game's settings are the graphics settings, listed below without tone mapping or fog;
// distance fog hiding an object is checked in crate::sky::pass.
// req: ENG-REN-070
#[test]
#[ignore = "device: GPU"]
fn tone_mapping_draws_ten_times_white_below_full_white() {
    // The settings table's fields, and only these: a new setting fails to compile here.
    let GraphicsSettings {
        render_scale: _,
        anti_aliasing: _,
        shadow_cascades: _,
        shadowed_local_lights: _,
        ssao: _,
        bloom: _,
        texture_quality: _,
        draw_distance: _,
        vsync: _,
    } = GraphicsSettings::default();
    let mut gpu = gpu();
    let mut passes = Passes::new(&mut gpu);
    passes.fix_exposure(Some(1.0));
    let (_, pixels) = render(&mut gpu, &mut passes, (32, 32), &settings(100), |x, _| {
        if x < 16 { [10.0; 3] } else { [1.0; 3] }
    });
    let bright = pixels[0];
    let white = pixels[16];
    for c in 0..3 {
        assert!(
            bright[c] < 255 && bright[c] >= 250,
            "10 times white is drawn just below full white, got {bright:?}"
        );
        assert!(
            white[c] < bright[c],
            "display white stays below 10 times white"
        );
    }
    assert_no_gpu_errors(&gpu);
}
