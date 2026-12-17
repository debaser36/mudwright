//! The color map (ENG-TER, Drawing and level of detail): a low-resolution texture of the
//! blended layers' base color and roughness, which shades distant ground. The cook bakes it
//! from each layer's mean look and the layers' blended weights (ENG-TER-035); the world layer
//! cooks it into a texture sub-asset of the terrain.

use std::io::Cursor;
use std::sync::OnceLock;

use crate::cooked::Terrain;

/// The color map's texel size in meters.
pub const COLOR_MAP_TEXEL: f64 = 2.0;

/// The longest side of a layer texture the color map bakes from, the largest texture render
/// takes, so the terrain's cook stays within the cook budget (ENG-MOD-034).
pub const MAX_LAYER_SIDE: u32 = 8192;

/// The most bytes decoding a layer texture may allocate: a 16-bit RGBA image of 8192 × 8192
/// texels, the largest texture render takes.
const PNG_LIMIT: usize = 8192 * 8192 * 8;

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

/// A linear value to its sRGB-encoded 8-bit value.
fn to_srgb(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let c = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (c * 255.0).round() as u8
}

/// What a layer looks like from afar: the means of its textures.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerLook {
    /// The mean base color, in linear light.
    pub color: [f32; 3],
    /// The mean roughness, the `orm` texture's green channel.
    pub roughness: f32,
}

impl LayerLook {
    /// The look of a layer whose textures can't be read: render's neutral surface, sRGB gray
    /// 188 with roughness 230/255, as render shades a layer without textures.
    pub fn neutral() -> Self {
        Self {
            color: [to_linear()[188]; 3],
            roughness: 230.0 / 255.0,
        }
    }

    /// The look of a layer from the PNG bytes of its base color and `orm` textures; a texture
    /// that is missing or doesn't decode gives the neutral surface's part of the look, and
    /// each that doesn't decode its problem.
    pub fn of(base_color: Option<&[u8]>, orm: Option<&[u8]>) -> (Self, [Option<String>; 2]) {
        let mut look = Self::neutral();
        let mut problems = [None, None];
        if let Some(bytes) = base_color {
            match rgba(bytes) {
                Ok(texels) => {
                    let lin = to_linear();
                    look.color = std::array::from_fn(|c| {
                        mean(&texels, |t| f64::from(lin[usize::from(t[c])]))
                    });
                }
                Err(problem) => problems[0] = Some(problem),
            }
        }
        if let Some(bytes) = orm {
            match rgba(bytes) {
                Ok(texels) => look.roughness = mean(&texels, |t| f64::from(t[1]) / 255.0),
                Err(problem) => problems[1] = Some(problem),
            }
        }
        (look, problems)
    }
}

/// The mean of `f` over texels, which are never empty.
fn mean(texels: &[[u8; 4]], f: impl Fn(&[u8; 4]) -> f64) -> f32 {
    let sum: f64 = texels.iter().map(f).sum();
    (sum / texels.len().max(1) as f64) as f32
}

/// A PNG of any color type and bit depth, decoded to RGBA8 texels.
fn rgba(bytes: &[u8]) -> Result<Vec<[u8; 4]>, String> {
    let mut decoder =
        png::Decoder::new_with_limits(Cursor::new(bytes), png::Limits { bytes: PNG_LIMIT });
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("isn't a PNG: {e}"))?;
    let (w, h) = (reader.info().width, reader.info().height);
    if w.max(h) > MAX_LAYER_SIDE {
        return Err(format!(
            "is {w} × {h} texels, over the {MAX_LAYER_SIDE} on a side that the color map bakes from"
        ));
    }
    let size = reader.output_buffer_size().ok_or("is too large")?;
    let mut buf = vec![0; size];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("can't be decoded: {e}"))?;
    let channels = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => return Err("has a palette that wasn't expanded".into()),
    };
    let (width, height) = (info.width as usize, info.height as usize);
    let mut texels = Vec::with_capacity(width * height);
    for row in buf.chunks(info.line_size).take(height) {
        for t in row.chunks_exact(channels).take(width) {
            texels.push(match *t {
                [g] => [g, g, g, 255],
                [g, a] => [g, g, g, a],
                [r, g, b] => [r, g, b, 255],
                [r, g, b, a] => [r, g, b, a],
                _ => [0, 0, 0, 255],
            });
        }
    }
    if texels.is_empty() || texels.len() != width * height {
        return Err("is cut short".into());
    }
    Ok(texels)
}

/// The baked color map: RGBA8 texels row by row from Z = 0, each the blended layers' mean base
/// color in sRGB and their mean roughness in alpha. It spans the grid's extent, so texel
/// (c, r) covers the grid from c / `width` to (c + 1) / `width` of its extent along X, and
/// likewise along Z.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColorMap {
    /// The texels along X.
    pub width: u32,
    /// The texels along Z.
    pub height: u32,
    /// The texels, row by row.
    pub texels: Vec<[u8; 4]>,
}

/// The color map's texels along a side of `extent` meters: one per 2 m, rounded up to whole
/// blocks of 4 texels so block compression needs no resampling. A spacing that is a multiple
/// of 0.5 m gives a side that is a multiple of 16 m, so exactly 2 m per texel.
pub fn color_map_side(extent: f64) -> u32 {
    let texels = (extent / COLOR_MAP_TEXEL - 1e-6).ceil().max(1.0) as u32;
    texels.next_multiple_of(4)
}

/// Bakes the color map of `terrain` from its layers' looks: each texel is the mean base color
/// and roughness of the layers blended at its center, weighted as shading weights them
/// (ENG-TER-035). A layer without a look shades as the neutral surface.
pub fn bake(terrain: &Terrain, looks: &[LayerLook]) -> ColorMap {
    let (cx, cz) = (f64::from(terrain.cells_x()), f64::from(terrain.cells_z()));
    let spacing = f64::from(terrain.spacing);
    let (width, height) = (color_map_side(cx * spacing), color_map_side(cz * spacing));
    let neutral = LayerLook::neutral();
    let look = |l: u8| looks.get(usize::from(l)).copied().unwrap_or(neutral);
    let texel = |blend: [(u8, f32); 4]| {
        let (mut color, mut roughness) = ([0.0f32; 3], 0.0f32);
        for (l, w) in blend.into_iter().filter(|(_, w)| *w > 0.0) {
            let look = look(l);
            for (c, v) in color.iter_mut().zip(look.color) {
                *c += w * v;
            }
            roughness += w * look.roughness;
        }
        let [r, g, b] = color.map(to_srgb);
        [r, g, b, (roughness.clamp(0.0, 1.0) * 255.0).round() as u8]
    };
    let count = width as usize * height as usize;
    let texels = if !terrain.has_weights() {
        vec![texel([(0, 1.0), (0, 0.0), (0, 0.0), (0, 0.0)]); count]
    } else {
        let mut texels = Vec::with_capacity(count);
        for r in 0..height {
            let gz = (f64::from(r) + 0.5) / f64::from(height) * cz;
            for c in 0..width {
                let gx = (f64::from(c) + 0.5) / f64::from(width) * cx;
                texels.push(texel(terrain.layer_blend(gx as f32, gz as f32)));
            }
        }
        texels
    };
    ColorMap {
        width,
        height,
        texels,
    }
}

#[cfg(test)]
mod tests;
