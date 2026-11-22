//! The engine's own cloud and star textures, which a region without its own uses (ENG-REN, Sky
//! and weather), generated at Boot from a fixed seed.
//!
//! The cloud texture is fractal value noise that repeats across its side, stretched to the full
//! range, so that cloud cover can map it from clear to overcast. The star texture holds about
//! 5,000 stars of varied brightness and tint, fewer per row toward its poles, where its texels
//! span less sky, so that the stars spread evenly over the sky. Both have full mip chains, each
//! level the average of the finer one.

use std::f64::consts::PI;

use crate::gpu::{Gpu, GpuTexture};

/// The cloud texture's side in texels.
pub(crate) const CLOUD_SIDE: u32 = 256;
/// The star texture's size: azimuth across, zenith angle down.
pub(crate) const STAR_SIZE: (u32, u32) = (1024, 512);
/// The octaves of the cloud noise; the first has 4 cells across the texture.
const OCTAVES: u32 = 5;
/// The share of a star texture row's texels that hold a star, at the horizon.
const STAR_SHARE: f64 = 0.015;
const SEED: u64 = 0x6d75_6477_7269_6768;

/// SplitMix64's finalizer.
fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// A value in `[0, 1)` that `keys` fix.
fn unit(keys: [u64; 3]) -> f64 {
    let h = keys.iter().fold(SEED, |h, &k| mix(h ^ k));
    (h >> 11) as f64 / (1u64 << 53) as f64
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

fn smooth(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

/// The cloud texture's mip levels in R8, finest first.
pub(crate) fn cloud_levels() -> Vec<Vec<u8>> {
    let side = CLOUD_SIDE as usize;
    let mut values = vec![0.0f64; side * side];
    for octave in 0..OCTAVES {
        let cells = 4u64 << octave;
        let amplitude = 0.5f64.powi(octave as i32);
        let at = |x: u64, y: u64| unit([u64::from(octave), x % cells, y % cells]);
        for (i, v) in values.iter_mut().enumerate() {
            let fx = (i % side) as f64 / side as f64 * cells as f64;
            let fy = (i / side) as f64 / side as f64 * cells as f64;
            let (x, y) = (fx.floor() as u64, fy.floor() as u64);
            let (tx, ty) = (smooth(fx.fract()), smooth(fy.fract()));
            let top = lerp(at(x, y), at(x + 1, y), tx);
            let bottom = lerp(at(x, y + 1), at(x + 1, y + 1), tx);
            *v += amplitude * lerp(top, bottom, ty);
        }
    }
    let low = values.iter().copied().fold(f64::INFINITY, f64::min);
    let high = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let finest: Vec<u8> = values
        .iter()
        .map(|v| ((v - low) / (high - low) * 255.0).round() as u8)
        .collect();
    mips(finest, (side, side), 1)
}

/// The mip chain of a `width`×`height` level of `channels` bytes per texel, finest first: each
/// level averages 2×2 texels of the finer one, or 2×1 where only one side halves.
fn mips(finest: Vec<u8>, (width, height): (usize, usize), channels: usize) -> Vec<Vec<u8>> {
    let mut levels = vec![finest];
    let (mut w, mut h) = (width, height);
    while w > 1 || h > 1 {
        let Some(last) = levels.last() else { break };
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let mut next = vec![0u8; nw * nh * channels];
        for (i, out) in next.iter_mut().enumerate() {
            let (texel, c) = (i / channels, i % channels);
            let (x, y) = (texel % nw * (w / nw), texel / nw * (h / nh));
            let xs = if w > 1 { [x, x + 1] } else { [x, x] };
            let ys = if h > 1 { [y, y + 1] } else { [y, y] };
            let sum: u32 = ys
                .iter()
                .flat_map(|&y| xs.iter().map(move |&x| (y * w + x) * channels + c))
                .map(|at| u32::from(last[at]))
                .sum();
            *out = ((sum + 2) / 4) as u8;
        }
        levels.push(next);
        (w, h) = (nw, nh);
    }
    levels
}

/// The star texture's finest level in linear RGBA8.
pub(crate) fn star_texels() -> Vec<u8> {
    let (w, h) = STAR_SIZE;
    let mut out = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let zenith = (f64::from(y) + 0.5) / f64::from(h) * PI;
        let share = STAR_SHARE * zenith.sin();
        for x in 0..w {
            let keys = |k| [k, u64::from(x), u64::from(y)];
            if unit(keys(100)) >= share {
                continue;
            }
            // Mostly faint stars, a few bright ones.
            let brightness = 0.05 + 0.95 * unit(keys(101)).powi(4);
            let tint = unit(keys(102));
            let color = [lerp(1.0, 0.75, tint), 0.85, lerp(0.7, 1.0, tint)];
            let at = ((y * w + x) * 4) as usize;
            for (c, value) in color.iter().enumerate() {
                out[at + c] = (value * brightness * 255.0).round() as u8;
            }
            out[at + 3] = 255;
        }
    }
    out
}

/// A built-in texture on the GPU and its view.
pub(crate) struct Builtin {
    #[expect(dead_code, reason = "held so that render's memory count includes it")]
    texture: GpuTexture,
    pub(crate) view: wgpu::TextureView,
}

/// Uploads the `levels` of a `side`×`height` texture of `format`, finest first.
fn upload(
    gpu: &mut Gpu,
    label: &str,
    format: wgpu::TextureFormat,
    (width, height): (u32, u32),
    levels: &[Vec<u8>],
) -> Builtin {
    let texel = format.block_copy_size(None).unwrap_or(4);
    let texture = gpu.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: levels.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (level, bytes) in (0u32..).zip(levels) {
        let size = wgpu::Extent3d {
            width: (width >> level).max(1),
            height: (height >> level).max(1),
            depth_or_array_layers: 1,
        };
        gpu.queue().write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture.texture,
                mip_level: level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size.width * texel),
                rows_per_image: Some(size.height),
            },
            size,
        );
    }
    let view = texture
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    Builtin { texture, view }
}

/// Uploads the built-in cloud texture.
pub(crate) fn clouds(gpu: &mut Gpu) -> Builtin {
    let side = (CLOUD_SIDE, CLOUD_SIDE);
    upload(
        gpu,
        "built-in clouds",
        wgpu::TextureFormat::R8Unorm,
        side,
        &cloud_levels(),
    )
}

/// Uploads the built-in star texture.
pub(crate) fn stars(gpu: &mut Gpu) -> Builtin {
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let size = (STAR_SIZE.0 as usize, STAR_SIZE.1 as usize);
    upload(
        gpu,
        "built-in stars",
        format,
        STAR_SIZE,
        &mips(star_texels(), size, 4),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cloud_texture_repeats_without_a_seam_and_spans_the_full_range() {
        let levels = cloud_levels();
        assert_eq!(levels.len(), 9, "256 down to 1");
        let side = CLOUD_SIDE as usize;
        let v = |x: usize, y: usize| f64::from(levels[0][y % side * side + x % side]);
        // Across the seam the texture changes no more than between any two neighbors.
        let largest_step = |seam: bool| {
            (0..side)
                .flat_map(|a| (0..side).map(move |b| (a, b)))
                .filter(|&(_, b)| (b == side - 1) == seam)
                .map(|(a, b)| {
                    (v(b, a) - v(b + 1, a))
                        .abs()
                        .max((v(a, b) - v(a, b + 1)).abs())
                })
                .fold(0.0, f64::max)
        };
        assert!(largest_step(true) <= largest_step(false));
        assert_eq!(levels[0].iter().min(), Some(&0));
        assert_eq!(levels[0].iter().max(), Some(&255));
    }

    #[test]
    fn each_star_level_averages_the_finer_one() {
        let finest = star_texels();
        let levels = mips(finest, (STAR_SIZE.0 as usize, STAR_SIZE.1 as usize), 4);
        assert_eq!(levels.len(), 11, "1024×512 down to 1×1");
        assert_eq!(levels[10].len(), 4);
        // The red channel's mean stays within rounding from level to level.
        let mean = |l: &[u8]| {
            l.iter().step_by(4).map(|&v| f64::from(v)).sum::<f64>() / (l.len() / 4) as f64
        };
        for pair in levels.windows(2) {
            assert!((mean(&pair[0]) - mean(&pair[1])).abs() < 0.5);
        }
    }

    #[test]
    fn the_star_texture_holds_about_5000_stars_spread_evenly_over_the_sky() {
        let texels = star_texels();
        let (w, h) = STAR_SIZE;
        let star = |i: usize| texels[i * 4 + 3] > 0;
        let total = (0..(w * h) as usize).filter(|&i| star(i)).count();
        assert!((4_000..6_000).contains(&total), "{total} stars");
        // As many stars per steradian near the zenith as near the horizon, within 25 %.
        let per_steradian = |rows: std::ops::Range<u32>| {
            let count = rows
                .clone()
                .flat_map(|y| (0..w).map(move |x| (y * w + x) as usize))
                .filter(|&i| star(i))
                .count();
            let angle = |y: u32| f64::from(y) / f64::from(h) * PI;
            let area = 2.0 * PI * (angle(rows.start).cos() - angle(rows.end).cos());
            count as f64 / area
        };
        let (top, middle) = (per_steradian(10..90), per_steradian(216..296));
        assert!((top / middle - 1.0).abs() < 0.25, "{top} against {middle}");
    }
}
