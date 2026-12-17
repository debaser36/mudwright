//! The texture asset kind (ENG-REN, Asset kinds; Texture residency and VRAM): PNG sources
//! cooked to a mip chain in a block-compressed format, split into a base part with the levels
//! of [`BASE_SIDE`] texels and smaller and one detail part per finer level, and the
//! checkerboard placeholder of a texture that fails to load.

mod bc;
mod image;

use std::sync::Arc;

use mudwright_assets::{AssetKind, CookFn, CookOutput, CookedPart, LoadFn, Setting};

use crate::residency::{BASE_SIDE, TextureInfo};

pub use image::Image;
pub(crate) use image::png_size;

/// The texture kind's name.
pub const TEXTURE_KIND: &str = "texture";
/// The texture cook version.
pub const TEXTURE_COOK_VERSION: u32 = 2;
/// The import setting that says what a texture holds (see [`TextureUsage`]).
pub const USAGE_SETTING: &str = "usage";
/// The import setting that caps a texture's largest side in texels.
pub const MAX_SIZE_SETTING: &str = "max_size";
/// The default of [`MAX_SIZE_SETTING`]: the largest 2D texture side render's device takes.
pub const DEFAULT_MAX_SIZE: u32 = 8192;
/// The longest side a source image may have; a larger one fails before it is decoded
/// (ENG-MOD-023).
pub const MAX_SOURCE_SIDE: u32 = 16_384;
/// The side of the placeholder checkerboard in texels.
pub const PLACEHOLDER_TEXELS: u32 = 64;
/// The side of one placeholder checkerboard square in texels.
pub const PLACEHOLDER_SQUARE: u32 = 8;
/// The placeholder's light squares, sRGB; the others are black.
pub const PLACEHOLDER_MAGENTA: [u8; 4] = [255, 0, 255, 255];

const MAGIC: [u8; 4] = *b"MWTX";
const DETAIL_MAGIC: [u8; 4] = *b"MWTD";

/// What a texture holds, which picks its cooked format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureUsage {
    /// Color with alpha, in sRGB: BC7.
    Color,
    /// A tangent-space normal map: X and Y in BC5, Z rebuilt when sampled.
    Normal,
    /// A single channel, the source's red: BC4.
    Mask,
    /// Packed linear channels, such as glTF's metallic-roughness: BC7 without sRGB.
    Data,
    /// A UI image: uncompressed sRGB RGBA.
    Ui,
}

impl TextureUsage {
    /// The usage an import setting value names.
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "color" => Self::Color,
            "normal" => Self::Normal,
            "mask" => Self::Mask,
            "data" => Self::Data,
            "ui" => Self::Ui,
            _ => return None,
        })
    }

    /// The cooked format.
    pub fn format(self) -> TextureFormat {
        match self {
            Self::Color => TextureFormat::Bc7Srgb,
            Self::Normal => TextureFormat::Bc5,
            Self::Mask => TextureFormat::Bc4,
            Self::Data => TextureFormat::Bc7,
            Self::Ui => TextureFormat::Rgba8Srgb,
        }
    }
}

/// A cooked texture's GPU format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureFormat {
    /// BC7, sRGB.
    Bc7Srgb,
    /// BC5, two linear channels.
    Bc5,
    /// BC4, one linear channel.
    Bc4,
    /// BC7, linear.
    Bc7,
    /// Uncompressed RGBA8, sRGB.
    Rgba8Srgb,
}

impl TextureFormat {
    const ALL: [Self; 5] = [
        Self::Bc7Srgb,
        Self::Bc5,
        Self::Bc4,
        Self::Rgba8Srgb,
        Self::Bc7,
    ];

    /// The wgpu format.
    pub fn wgpu(self) -> wgpu::TextureFormat {
        match self {
            Self::Bc7Srgb => wgpu::TextureFormat::Bc7RgbaUnormSrgb,
            Self::Bc5 => wgpu::TextureFormat::Bc5RgUnorm,
            Self::Bc4 => wgpu::TextureFormat::Bc4RUnorm,
            Self::Bc7 => wgpu::TextureFormat::Bc7RgbaUnorm,
            Self::Rgba8Srgb => wgpu::TextureFormat::Rgba8UnormSrgb,
        }
    }

    /// Whether it stores 4×4 blocks, so the finest level's sides must be multiples of 4.
    pub fn compressed(self) -> bool {
        self != Self::Rgba8Srgb
    }

    /// The bytes of one level of `width`×`height` texels.
    pub fn level_bytes(self, width: u32, height: u32) -> usize {
        let (w, h) = (width.max(1) as usize, height.max(1) as usize);
        match self {
            Self::Rgba8Srgb => w * h * 4,
            Self::Bc4 => w.div_ceil(4) * h.div_ceil(4) * 8,
            Self::Bc7Srgb | Self::Bc7 | Self::Bc5 => w.div_ceil(4) * h.div_ceil(4) * 16,
        }
    }

    fn code(self) -> u8 {
        match self {
            Self::Bc7Srgb => 0,
            Self::Bc5 => 1,
            Self::Bc4 => 2,
            Self::Rgba8Srgb => 3,
            Self::Bc7 => 4,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.code() == code)
    }

    /// Encodes one level of RGBA8 texels.
    fn encode(self, image: &Image) -> Vec<u8> {
        let (t, w, h) = (&image.texels, image.width, image.height);
        match self {
            Self::Bc7Srgb | Self::Bc7 => bc::bc7(t, w, h),
            Self::Bc5 => bc::bc5(t, w, h),
            Self::Bc4 => bc::bc4(t, w, h),
            Self::Rgba8Srgb => t.iter().flatten().copied().collect(),
        }
    }
}

/// The side of mip level `level` of a texture whose finest level has side `side`.
pub fn level_side(side: u32, level: u8) -> u32 {
    side.checked_shr(u32::from(level)).unwrap_or(0).max(1)
}

/// The number of mip levels of a `width`×`height` texture, down to 1×1.
pub fn level_count(width: u32, height: u32) -> u8 {
    (32 - width.max(height).max(1).leading_zeros()) as u8
}

/// The finest level of the base part: the first of [`BASE_SIDE`] texels or smaller.
pub fn base_level(width: u32, height: u32) -> u8 {
    (0..level_count(width, height))
        .find(|&l| level_side(width, l).max(level_side(height, l)) <= BASE_SIDE)
        .unwrap_or(0)
}

/// The detail part that holds level `level` of a texture whose base part starts at `base`:
/// part 1 holds the level just finer than the base part, and so on.
pub fn detail_part(base: u8, level: u8) -> Option<usize> {
    (level < base).then(|| usize::from(base - level))
}

/// A texture's base part: its size, format, and the levels from its base level down to 1×1.
#[derive(Clone, Debug, PartialEq)]
pub struct TextureData {
    /// The cooked format.
    pub format: TextureFormat,
    /// The width of the finest level, level 0, in texels.
    pub width: u32,
    /// The height of level 0 in texels.
    pub height: u32,
    /// The finest level in the base part.
    pub base: u8,
    /// The encoded levels from `base` down to 1×1, finest first.
    pub levels: Vec<Vec<u8>>,
}

/// A texture's detail part: one mip level finer than the base part.
#[derive(Clone, Debug, PartialEq)]
pub struct TextureLevel {
    /// The mip level, 0 the finest.
    pub level: u8,
    /// Its format.
    pub format: TextureFormat,
    /// Its width in texels.
    pub width: u32,
    /// Its height in texels.
    pub height: u32,
    /// The encoded level.
    pub bytes: Vec<u8>,
}

impl TextureData {
    /// The number of mip levels down to 1×1.
    pub fn level_count(&self) -> u8 {
        level_count(self.width, self.height)
    }

    /// The width and height of mip level `level`.
    pub fn level_size(&self, level: u8) -> (u32, u32) {
        (
            level_side(self.width, level),
            level_side(self.height, level),
        )
    }

    /// The levels as the residency policy sees them, with their encoded sizes.
    pub fn info(&self) -> TextureInfo {
        TextureInfo {
            width: self.width,
            levels: (0..self.level_count())
                .map(|l| {
                    let (w, h) = self.level_size(l);
                    self.format.level_bytes(w, h) as u64
                })
                .collect(),
            base: self.base,
        }
    }

    /// The texture kind's placeholder: a magenta and black checkerboard of
    /// [`PLACEHOLDER_TEXELS`] texels with squares of [`PLACEHOLDER_SQUARE`], uncompressed, with
    /// its full mip chain in the base part.
    pub fn placeholder() -> Self {
        let side = PLACEHOLDER_TEXELS;
        let texels = (0..side * side)
            .map(|i| {
                let (x, y) = (i % side / PLACEHOLDER_SQUARE, i / side / PLACEHOLDER_SQUARE);
                if (x + y) % 2 == 0 {
                    PLACEHOLDER_MAGENTA
                } else {
                    [0, 0, 0, 255]
                }
            })
            .collect();
        let top = Image {
            width: side,
            height: side,
            texels,
        };
        let format = TextureFormat::Rgba8Srgb;
        Self {
            format,
            width: side,
            height: side,
            base: 0,
            levels: top
                .mip_chain(TextureUsage::Ui)
                .iter()
                .map(|l| format.encode(l))
                .collect(),
        }
    }

    /// The base part's bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.push(self.format.code());
        out.extend_from_slice(&self.width.to_le_bytes());
        out.extend_from_slice(&self.height.to_le_bytes());
        out.push(self.base);
        for level in &self.levels {
            out.extend_from_slice(level);
        }
        out
    }

    /// Decodes a base part, checking that every level has its exact size.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        let (format, width, height, rest) = header(bytes, MAGIC)?;
        let (&base, mut rest) = rest.split_first().ok_or("truncated texture header")?;
        if base >= level_count(width, height) {
            return Err(format!("base level {base} past the texture's mip chain"));
        }
        let mut levels = Vec::new();
        for level in base..level_count(width, height) {
            let n = format.level_bytes(level_side(width, level), level_side(height, level));
            let (data, tail) = rest
                .split_at_checked(n)
                .ok_or_else(|| format!("texture level {level} truncated"))?;
            levels.push(data.to_vec());
            rest = tail;
        }
        if !rest.is_empty() {
            return Err("trailing bytes after the texture".into());
        }
        Ok(Self {
            format,
            width,
            height,
            base,
            levels,
        })
    }
}

impl TextureLevel {
    /// The detail part's bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = DETAIL_MAGIC.to_vec();
        out.push(self.format.code());
        out.extend_from_slice(&self.width.to_le_bytes());
        out.extend_from_slice(&self.height.to_le_bytes());
        out.push(self.level);
        out.extend_from_slice(&self.bytes);
        out
    }

    /// Decodes a detail part, checking that the level has its exact size.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        let (format, width, height, rest) = header(bytes, DETAIL_MAGIC)?;
        let (&level, data) = rest.split_first().ok_or("truncated texture level header")?;
        if data.len() != format.level_bytes(width, height) {
            return Err(format!("texture level {level} has the wrong size"));
        }
        Ok(Self {
            level,
            format,
            width,
            height,
            bytes: data.to_vec(),
        })
    }
}

/// Reads a part's magic, format, and size.
fn header(bytes: &[u8], magic: [u8; 4]) -> Result<(TextureFormat, u32, u32, &[u8]), String> {
    let (head, rest) = bytes
        .split_at_checked(13)
        .ok_or("truncated texture header")?;
    if head[..4] != magic {
        return Err("not a cooked texture".into());
    }
    let format = TextureFormat::from_code(head[4]).ok_or("unknown texture format")?;
    let size = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
    let (width, height) = (size(5), size(9));
    if width == 0 || height == 0 || width.max(height) > 1 << 15 {
        return Err(format!("bad texture size {width}×{height}"));
    }
    Ok((format, width, height, rest))
}

/// Cooks a PNG source: decodes it, halves it until its largest side is at most `max_size`,
/// resamples a compressed texture's sides up to multiples of 4, builds its mip chain, and
/// encodes every level. Returns the base part, the detail parts finest last, and warnings.
pub fn cook_texture(
    png: &[u8],
    usage: TextureUsage,
    max_size: u32,
) -> Result<(TextureData, Vec<TextureLevel>, Vec<String>), String> {
    Ok(cook_image(Image::decode_png(png)?, usage, max_size))
}

/// Cooks a decoded image as [`cook_texture`] cooks a PNG source.
fn cook_image(
    mut top: Image,
    usage: TextureUsage,
    max_size: u32,
) -> (TextureData, Vec<TextureLevel>, Vec<String>) {
    let mut warnings = Vec::new();
    while top.width.max(top.height) > max_size.max(1) {
        top = top.half(usage);
    }
    let format = usage.format();
    if format.compressed() && (!top.width.is_multiple_of(4) || !top.height.is_multiple_of(4)) {
        let (w, h) = (
            top.width.next_multiple_of(4),
            top.height.next_multiple_of(4),
        );
        warnings.push(format!(
            "resampled from {}×{} to {w}×{h}: block compression needs sides that are multiples of 4",
            top.width, top.height
        ));
        top = top.resized(w, h);
    }
    let (width, height) = (top.width, top.height);
    let base = base_level(width, height);
    let mut encoded: Vec<Vec<u8>> = top
        .mip_chain(usage)
        .iter()
        .map(|l| format.encode(l))
        .collect();
    let levels = encoded.split_off(usize::from(base));
    let details = encoded
        .into_iter()
        .enumerate()
        .rev()
        .map(|(level, bytes)| {
            let level = level as u8;
            TextureLevel {
                level,
                format,
                width: level_side(width, level),
                height: level_side(height, level),
                bytes,
            }
        })
        .collect();
    let data = TextureData {
        format,
        width,
        height,
        base,
        levels,
    };
    (data, details, warnings)
}

/// A texture's cooked parts, base part first.
fn encode_parts(data: &TextureData, details: &[TextureLevel]) -> Vec<Vec<u8>> {
    let mut parts = vec![data.encode()];
    parts.extend(details.iter().map(TextureLevel::encode));
    parts
}

/// A PNG source cooked to a texture asset's parts, base part first, and warnings.
pub(crate) fn texture_parts(
    png: &[u8],
    usage: TextureUsage,
    max_size: u32,
) -> Result<(Vec<Vec<u8>>, Vec<String>), String> {
    let (data, details, warnings) = cook_texture(png, usage, max_size)?;
    Ok((encode_parts(&data, &details), warnings))
}

/// An image made by another kind's cook, such as a terrain's color map, cooked to the parts of
/// a texture sub-asset, base part first, and warnings: the same cooked form as a PNG source's.
pub fn image_texture_parts(
    image: Image,
    usage: TextureUsage,
    max_size: u32,
) -> (Vec<Vec<u8>>, Vec<String>) {
    let (data, details, warnings) = cook_image(image, usage, max_size);
    (encode_parts(&data, &details), warnings)
}

/// The texture asset kind, cooking `.png` files, for registering with the assets crate. A
/// failed texture has a placeholder; the load function gives a [`TextureData`] for the base
/// part and a [`TextureLevel`] for each detail part.
pub fn texture_kind() -> AssetKind {
    let cook: CookFn = Box::new(|input, _read| {
        let usage = match input.settings.get(USAGE_SETTING) {
            None => TextureUsage::Color,
            Some(v) => v.as_str().and_then(TextureUsage::parse).ok_or(
                "the `usage` import setting must be \"color\", \"normal\", \"mask\", \"data\", or \"ui\"",
            )?,
        };
        let max_size = match input.settings.get(MAX_SIZE_SETTING) {
            None => DEFAULT_MAX_SIZE,
            Some(v) => v
                .as_integer()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|&n| n > 0)
                .ok_or("the `max_size` import setting must be a positive number of texels")?
                .min(DEFAULT_MAX_SIZE),
        };
        let (parts, warnings) = texture_parts(input.bytes, usage, max_size)?;
        Ok(CookOutput {
            assets: vec![CookedPart {
                sub_asset: None,
                parts,
                references: Vec::new(),
                kind: None,
            }],
            other_files: Vec::new(),
            warnings,
        })
    });
    let load: LoadFn = Arc::new(|part, bytes| {
        let bytes = bytes.into_vec();
        let value: Arc<dyn std::any::Any + Send + Sync> = if part == 0 {
            Arc::new(TextureData::decode(&bytes)?)
        } else {
            Arc::new(TextureLevel::decode(&bytes)?)
        };
        Ok(value)
    });
    AssetKind {
        name: TEXTURE_KIND.to_owned(),
        extensions: vec!["png".to_owned()],
        cook_version: TEXTURE_COOK_VERSION,
        settings: [
            (
                USAGE_SETTING.to_owned(),
                Setting::String("color".to_owned()),
            ),
            (
                MAX_SIZE_SETTING.to_owned(),
                Setting::Integer(i64::from(DEFAULT_MAX_SIZE)),
            ),
        ]
        .into(),
        cook,
        load: Some(load),
        placeholder: true,
        adds_to: None,
    }
}

#[cfg(test)]
mod tests;
