//! Source images for the texture cooker: PNG decoding, halving, resampling, and mip chains.

use std::sync::OnceLock;

use super::{MAX_SOURCE_SIDE, TextureUsage};

/// The most bytes PNG decoding may allocate: a 16-bit RGBA image of 8192×8192 texels.
const PNG_LIMIT: usize = 8192 * 8192 * 8;

/// An RGBA8 image, rows top to bottom.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    /// The width in texels.
    pub width: u32,
    /// The height in texels.
    pub height: u32,
    /// The texels, row by row.
    pub texels: Vec<[u8; 4]>,
}

/// sRGB-encoded 8-bit values to linear.
fn to_linear() -> &'static [f32; 256] {
    static TABLE: OnceLock<[f32; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        std::array::from_fn(|i| {
            let c = i as f32 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        })
    })
}

/// A linear value to sRGB-encoded 8 bits.
fn to_srgb(l: f32) -> u8 {
    let l = l.clamp(0.0, 1.0);
    let c = if l <= 0.003_130_8 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    };
    (c * 255.0).round() as u8
}

/// Averages texels the way `usage` stores them: color in linear light with linear alpha, a
/// normal map's vectors renormalized, other data as is.
fn average(texels: &[[u8; 4]], usage: TextureUsage) -> [u8; 4] {
    let n = texels.len().max(1) as f32;
    let sum = |f: &dyn Fn(&[u8; 4]) -> f32| texels.iter().map(f).sum::<f32>() / n;
    let byte = |v: f32| v.round().clamp(0.0, 255.0) as u8;
    match usage {
        TextureUsage::Color | TextureUsage::Ui => {
            let lin = to_linear();
            [
                to_srgb(sum(&|t| lin[usize::from(t[0])])),
                to_srgb(sum(&|t| lin[usize::from(t[1])])),
                to_srgb(sum(&|t| lin[usize::from(t[2])])),
                byte(sum(&|t| f32::from(t[3]))),
            ]
        }
        TextureUsage::Normal => {
            let unit = |b: u8| f32::from(b) / 127.5 - 1.0;
            let v: [f32; 3] = std::array::from_fn(|c| sum(&|t| unit(t[c])));
            let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            let v = if len > 1e-6 {
                v.map(|x| x / len)
            } else {
                [0.0, 0.0, 1.0]
            };
            let [x, y, z] = v.map(|x| byte((x + 1.0) * 127.5));
            [x, y, z, byte(sum(&|t| f32::from(t[3])))]
        }
        TextureUsage::Mask | TextureUsage::Data => {
            std::array::from_fn(|c| byte(sum(&|t| f32::from(t[c]))))
        }
    }
}

/// A PNG's width and height, from its header.
pub(crate) fn png_size(bytes: &[u8]) -> Result<(u32, u32), String> {
    let limits = png::Limits { bytes: PNG_LIMIT };
    let decoder = png::Decoder::new_with_limits(std::io::Cursor::new(bytes), limits);
    let reader = decoder.read_info().map_err(|e| format!("bad PNG: {e}"))?;
    Ok((reader.info().width, reader.info().height))
}

impl Image {
    /// Decodes a PNG of any color type and bit depth to RGBA8.
    pub fn decode_png(bytes: &[u8]) -> Result<Self, String> {
        let mut decoder = png::Decoder::new_with_limits(
            std::io::Cursor::new(bytes),
            png::Limits { bytes: PNG_LIMIT },
        );
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().map_err(|e| format!("bad PNG: {e}"))?;
        let (width, height) = (reader.info().width, reader.info().height);
        if width > MAX_SOURCE_SIDE || height > MAX_SOURCE_SIDE {
            return Err(format!(
                "the image is {width}×{height} texels, over the limit of {MAX_SOURCE_SIDE} on each side"
            ));
        }
        let size = reader.output_buffer_size().ok_or("PNG too large")?;
        let mut buf = vec![0; size];
        let info = reader
            .next_frame(&mut buf)
            .map_err(|e| format!("bad PNG: {e}"))?;
        let channels = match info.color_type {
            png::ColorType::Grayscale => 1,
            png::ColorType::GrayscaleAlpha => 2,
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            png::ColorType::Indexed => return Err("PNG palette not expanded".into()),
        };
        let mut texels = Vec::with_capacity(info.width as usize * info.height as usize);
        for row in buf.chunks(info.line_size).take(info.height as usize) {
            for t in row.chunks_exact(channels).take(info.width as usize) {
                texels.push(match *t {
                    [g] => [g, g, g, 255],
                    [g, a] => [g, g, g, a],
                    [r, g, b] => [r, g, b, 255],
                    [r, g, b, a] => [r, g, b, a],
                    _ => [0, 0, 0, 255],
                });
            }
        }
        if texels.len() != info.width as usize * info.height as usize {
            return Err("PNG truncated".into());
        }
        Ok(Self {
            width: info.width,
            height: info.height,
            texels,
        })
    }

    fn at(&self, x: u32, y: u32) -> [u8; 4] {
        let (x, y) = (x.min(self.width - 1), y.min(self.height - 1));
        self.texels[(y * self.width + x) as usize]
    }

    /// The next mip level: half the size, at least 1, each texel the average of the 2×2
    /// texels it covers.
    pub fn half(&self, usage: TextureUsage) -> Self {
        let (w, h) = ((self.width / 2).max(1), (self.height / 2).max(1));
        let texels = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w * 2, i / w * 2);
                let quad = [
                    self.at(x, y),
                    self.at(x + 1, y),
                    self.at(x, y + 1),
                    self.at(x + 1, y + 1),
                ];
                average(&quad, usage)
            })
            .collect();
        Self {
            width: w,
            height: h,
            texels,
        }
    }

    /// The image resampled bilinearly to `width`×`height`.
    pub fn resized(&self, width: u32, height: u32) -> Self {
        let sx = self.width as f32 / width as f32;
        let sy = self.height as f32 / height as f32;
        let texels = (0..width * height)
            .map(|i| {
                let fx = ((i % width) as f32 + 0.5) * sx - 0.5;
                let fy = ((i / width) as f32 + 0.5) * sy - 0.5;
                let (x0, y0) = (fx.floor().max(0.0), fy.floor().max(0.0));
                let (tx, ty) = ((fx - x0).clamp(0.0, 1.0), (fy - y0).clamp(0.0, 1.0));
                let (x0, y0) = (x0 as u32, y0 as u32);
                let (a, b) = (self.at(x0, y0), self.at(x0 + 1, y0));
                let (c, d) = (self.at(x0, y0 + 1), self.at(x0 + 1, y0 + 1));
                std::array::from_fn(|k| {
                    let top = f32::from(a[k]) * (1.0 - tx) + f32::from(b[k]) * tx;
                    let bottom = f32::from(c[k]) * (1.0 - tx) + f32::from(d[k]) * tx;
                    (top * (1.0 - ty) + bottom * ty).round() as u8
                })
            })
            .collect();
        Self {
            width,
            height,
            texels,
        }
    }

    /// The image and each level below it, down to 1×1.
    pub fn mip_chain(self, usage: TextureUsage) -> Vec<Self> {
        let mut chain = vec![self];
        while let Some(last) = chain.last().filter(|l| l.width > 1 || l.height > 1) {
            let next = last.half(usage);
            chain.push(next);
        }
        chain
    }
}
