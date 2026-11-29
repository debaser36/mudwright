//! The texture kind's cook, parts, and placeholder.

use std::path::Path;

use mudwright_assets::{CookInput, Setting};

use super::bc::{BC7_WEIGHTS, bc4_palette, bc7_lerp};
use super::*;

/// A PNG of `width`×`height` RGBA texels.
fn png(width: u32, height: u32, texels: &[[u8; 4]]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer
        .write_image_data(&texels.iter().flatten().copied().collect::<Vec<_>>())
        .unwrap();
    writer.finish().unwrap();
    out
}

/// A smooth color gradient with some noise, seeded, like a photographed surface.
fn gradient(width: u32, height: u32) -> Vec<[u8; 4]> {
    let mut seed = 0x2545_f491_u32;
    (0..width * height)
        .map(|i| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let noise = (seed % 9) as i32 - 4;
            let (x, y) = (i % width, i / width);
            let c = |v: u32| (v as i32 + noise).clamp(0, 255) as u8;
            [
                c(x * 255 / width),
                c(y * 255 / height),
                c((x + y) * 127 / (width + height)),
                255,
            ]
        })
        .collect()
}

/// Decodes one BC7 mode 6 block.
fn decode_bc7(block: &[u8]) -> [[u8; 4]; 16] {
    let bits = u128::from_le_bytes(block.try_into().unwrap());
    assert_eq!(bits & 0x7f, 1 << 6, "mode 6");
    let field = |at: u32, n: u32| ((bits >> at) & ((1 << n) - 1)) as u32;
    let p = [field(63, 1), field(64, 1)];
    let e: [[u32; 4]; 2] = std::array::from_fn(|i| {
        std::array::from_fn(|c| field(7 + 14 * c as u32 + 7 * i as u32, 7) * 2 + p[i])
    });
    std::array::from_fn(|t| {
        let index = if t == 0 {
            field(65, 3)
        } else {
            field(68 + 4 * (t as u32 - 1), 4)
        };
        std::array::from_fn(|c| bc7_lerp(e[0][c], e[1][c], BC7_WEIGHTS[index as usize]) as u8)
    })
}

/// Decodes one BC4 block.
fn decode_bc4(block: &[u8]) -> [u8; 16] {
    let (r0, r1) = (block[0], block[1]);
    let palette = if r0 > r1 {
        bc4_palette(r0, r1)
    } else {
        let mut p = [r0, r1, 0, 0, 0, 0, 0, 255];
        for (k, v) in p.iter_mut().enumerate().take(6).skip(2) {
            let k = k as u32;
            *v = ((u32::from(r0) * (6 - k) + u32::from(r1) * (k - 1)) / 5) as u8;
        }
        p
    };
    let mut b = [0u8; 8];
    b[..6].copy_from_slice(&block[2..8]);
    let bits = u64::from_le_bytes(b);
    std::array::from_fn(|i| palette[((bits >> (3 * i)) & 7) as usize])
}

/// Decodes a level of `width`×`height` texels block by block with `block`, which gives a
/// block's texels for its bytes.
fn decode_level<const N: usize>(
    bytes: &[u8],
    width: u32,
    height: u32,
    block: impl Fn(&[u8]) -> [[u8; 4]; 16],
) -> Vec<[u8; 4]> {
    let bw = width.div_ceil(4);
    let mut out = vec![[0; 4]; (width * height) as usize];
    for (b, data) in bytes.as_chunks::<N>().0.iter().enumerate() {
        let (bx, by) = (b as u32 % bw, b as u32 / bw);
        for (i, t) in block(data.as_slice()).into_iter().enumerate() {
            let (x, y) = (bx * 4 + i as u32 % 4, by * 4 + i as u32 / 4);
            if x < width && y < height {
                out[(y * width + x) as usize] = t;
            }
        }
    }
    out
}

/// The mean absolute error per channel, in 8-bit steps, over `channels`.
fn mean_error(a: &[[u8; 4]], b: &[[u8; 4]], channels: usize) -> f64 {
    let sum: u64 = a
        .iter()
        .zip(b)
        .map(|(x, y)| {
            (0..channels)
                .map(|c| u64::from(x[c].abs_diff(y[c])))
                .sum::<u64>()
        })
        .sum();
    sum as f64 / (a.len() * channels) as f64
}

/// Cooks a PNG through the kind's cook function with the given import settings.
fn cook(
    bytes: &[u8],
    settings: &[(&str, Setting)],
) -> Result<mudwright_assets::CookOutput, String> {
    let kind = texture_kind();
    let mut resolved = kind.settings.clone();
    for (k, v) in settings {
        resolved.insert((*k).to_owned(), v.clone());
    }
    let input = CookInput {
        bytes,
        file: Path::new("textures/test.png"),
        settings: &resolved,
    };
    (kind.cook)(&input, &|_| None)
}

fn load(
    part: usize,
    bytes: &[u8],
) -> Result<std::sync::Arc<dyn std::any::Any + Send + Sync>, String> {
    let kind = texture_kind();
    (kind.load.unwrap())(part, bytes.to_vec().into())
}

#[test]
fn a_color_texture_cooks_to_bc7_with_its_base_part_and_one_detail_part_per_finer_level() {
    let texels = gradient(512, 256);
    let out = cook(&png(512, 256, &texels), &[]).unwrap();
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let parts = &out.assets[0].parts;
    // 512×256 and 256×128 are detail parts; 128×64 down to 1×1 is the base part.
    assert_eq!(parts.len(), 3);
    let base = load(0, &parts[0])
        .unwrap()
        .downcast::<TextureData>()
        .unwrap();
    assert_eq!(
        (base.format, base.width, base.height, base.base),
        (TextureFormat::Bc7Srgb, 512, 256, 2)
    );
    assert_eq!(base.levels.len(), 8, "128×64 down to 1×1");
    let info = base.info();
    assert_eq!(info.levels[0], 512 / 4 * 256 / 4 * 16);
    assert_eq!(info.base, 2);
    assert_eq!(*info.levels.last().unwrap(), 16, "a 1×1 level is one block");

    for (part, level) in [(1, 1), (2, 0)] {
        assert_eq!(detail_part(base.base, level), Some(part));
        let detail = load(part, &parts[part])
            .unwrap()
            .downcast::<TextureLevel>()
            .unwrap();
        assert_eq!(detail.level, level);
        assert_eq!((detail.width, detail.height), base.level_size(level));
    }
    assert_eq!(detail_part(base.base, 2), None, "the base part's levels");

    // The finest level decodes close to the source.
    let top = TextureLevel::decode(&parts[2]).unwrap();
    let decoded = decode_level::<16>(&top.bytes, 512, 256, decode_bc7);
    let error = mean_error(&decoded, &texels, 4);
    assert!(error < 2.0, "mean error {error:.2} steps");
}

#[test]
fn mip_levels_of_a_color_texture_average_in_linear_light() {
    // A black and white checkerboard of single texels averages to linear 0.5, sRGB 188.
    let texels: Vec<_> = (0..16u32)
        .map(|i| {
            if (i % 4 + i / 4) % 2 == 0 {
                [255; 4]
            } else {
                [0, 0, 0, 255]
            }
        })
        .collect();
    let out = cook(
        &png(4, 4, &texels),
        &[(USAGE_SETTING, Setting::String("ui".into()))],
    )
    .unwrap();
    let base = TextureData::decode(&out.assets[0].parts[0]).unwrap();
    assert_eq!(base.format, TextureFormat::Rgba8Srgb);
    assert_eq!(
        base.levels[0],
        texels.iter().flatten().copied().collect::<Vec<_>>()
    );
    assert_eq!(&base.levels[1][..4], &[188, 188, 188, 255]);
}

#[test]
fn normal_maps_cook_to_bc5_and_masks_to_bc4() {
    let texels = gradient(64, 64);
    let normal = cook(
        &png(64, 64, &texels),
        &[(USAGE_SETTING, Setting::String("normal".into()))],
    )
    .unwrap();
    let base = TextureData::decode(&normal.assets[0].parts[0]).unwrap();
    assert_eq!(base.format, TextureFormat::Bc5);
    assert_eq!(base.format.wgpu(), wgpu::TextureFormat::Bc5RgUnorm);
    let decoded = decode_level::<16>(&base.levels[0], 64, 64, |b| {
        let (r, g) = (decode_bc4(&b[..8]), decode_bc4(&b[8..]));
        std::array::from_fn(|i| [r[i], g[i], 0, 0])
    });
    assert!(mean_error(&decoded, &texels, 2) < 2.0);

    let mask = cook(
        &png(64, 64, &texels),
        &[(USAGE_SETTING, Setting::String("mask".into()))],
    )
    .unwrap();
    let base = TextureData::decode(&mask.assets[0].parts[0]).unwrap();
    assert_eq!(base.format, TextureFormat::Bc4);
    assert_eq!(base.levels[0].len(), 16 * 16 * 8);
    let decoded = decode_level::<8>(&base.levels[0], 64, 64, |b| {
        decode_bc4(b).map(|r| [r, 0, 0, 0])
    });
    assert!(mean_error(&decoded, &texels, 1) < 2.0);
}

#[test]
fn data_textures_cook_to_linear_bc7_and_average_their_mips_as_stored() {
    // Half the texels at 0 and half at 200 in every channel: in linear light the mip would
    // be brighter than 100; as data it is the plain mean.
    let texels: Vec<[u8; 4]> = (0..16 * 16)
        .map(|i| {
            if (i % 16 + i / 16) % 2 == 0 {
                [0; 4]
            } else {
                [200; 4]
            }
        })
        .collect();
    let out = cook(
        &png(16, 16, &texels),
        &[(USAGE_SETTING, Setting::String("data".into()))],
    )
    .unwrap();
    let base = TextureData::decode(&out.assets[0].parts[0]).unwrap();
    assert_eq!(base.format, TextureFormat::Bc7);
    assert_eq!(base.format.wgpu(), wgpu::TextureFormat::Bc7RgbaUnorm);
    assert_eq!(base.levels[0].len(), 4 * 4 * 16);
    let decoded = decode_level::<16>(&base.levels[0], 16, 16, decode_bc7);
    assert!(mean_error(&decoded, &texels, 4) < 2.0);
    // Level 1 is 8×8 of the mean.
    let mip = decode_level::<16>(&base.levels[1], 8, 8, decode_bc7);
    assert!(mean_error(&mip, &[[100; 4]; 64], 4) < 2.0);
}

#[test]
fn max_size_halves_a_texture_until_it_fits_and_odd_sides_are_resampled_to_whole_blocks() {
    let out = cook(
        &png(1024, 512, &gradient(1024, 512)),
        &[(MAX_SIZE_SETTING, Setting::Integer(256))],
    )
    .unwrap();
    let base = TextureData::decode(&out.assets[0].parts[0]).unwrap();
    assert_eq!((base.width, base.height), (256, 128));
    assert_eq!(out.assets[0].parts.len(), 2);

    let out = cook(&png(30, 18, &gradient(30, 18)), &[]).unwrap();
    let base = TextureData::decode(&out.assets[0].parts[0]).unwrap();
    assert_eq!((base.width, base.height), (32, 20));
    assert_eq!(out.warnings.len(), 1);
    assert!(out.warnings[0].contains("30×18"), "{}", out.warnings[0]);

    // Uncompressed textures keep any size.
    let out = cook(
        &png(30, 18, &gradient(30, 18)),
        &[(USAGE_SETTING, Setting::String("ui".into()))],
    )
    .unwrap();
    assert!(out.warnings.is_empty());
}

#[test]
fn a_bad_setting_or_a_truncated_source_fails_the_cook_and_a_corrupt_part_fails_to_load() {
    let bytes = png(64, 64, &gradient(64, 64));
    let err = cook(&bytes, &[(USAGE_SETTING, Setting::String("albedo".into()))]).unwrap_err();
    assert!(err.contains("usage"), "{err}");
    assert!(cook(&bytes, &[(MAX_SIZE_SETTING, Setting::Integer(0))]).is_err());
    assert!(cook(&bytes[..bytes.len() / 2], &[]).is_err());

    let parts = cook(&png(256, 256, &gradient(256, 256)), &[])
        .unwrap()
        .assets[0]
        .parts
        .clone();
    let base = &parts[0];
    assert!(load(0, &base[..base.len() - 1]).is_err());
    assert!(load(0, &[base.as_slice(), &[0]].concat()).is_err());
    let mut bad_format = base.clone();
    bad_format[4] = 9;
    assert!(load(0, &bad_format).is_err());
    assert!(load(1, &parts[1][..100]).is_err());
    assert!(texture_kind().placeholder);
}

#[test]
fn cooking_is_deterministic() {
    let bytes = png(256, 128, &gradient(256, 128));
    assert_eq!(cook(&bytes, &[]).unwrap(), cook(&bytes, &[]).unwrap());
}

#[test]
fn the_placeholder_is_a_magenta_and_black_checkerboard() {
    let p = TextureData::placeholder();
    assert_eq!(
        (p.width, p.height, p.base),
        (PLACEHOLDER_TEXELS, PLACEHOLDER_TEXELS, 0)
    );
    assert_eq!(p.levels.len(), usize::from(p.level_count()));
    let top = &p.levels[0];
    let texel = |x: u32, y: u32| {
        let i = ((y * PLACEHOLDER_TEXELS + x) * 4) as usize;
        [top[i], top[i + 1], top[i + 2], top[i + 3]]
    };
    assert_eq!(texel(0, 0), PLACEHOLDER_MAGENTA);
    assert_eq!(texel(PLACEHOLDER_SQUARE, 0), [0, 0, 0, 255]);
    assert_eq!(
        texel(PLACEHOLDER_SQUARE, PLACEHOLDER_SQUARE),
        PLACEHOLDER_MAGENTA
    );
    // It survives its own encoding, so it can stand in wherever a base part can.
    assert_eq!(TextureData::decode(&p.encode()).unwrap(), p);
}
