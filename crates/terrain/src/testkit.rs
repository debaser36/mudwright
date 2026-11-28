//! Test helpers: PNG encoders, a file set to cook from, and terrain sources.

use std::collections::HashMap;

use png::{BitDepth, ColorType};

use crate::cook::{Cooked, Inputs, cook, image_file};
use crate::cooked::Terrain;
use crate::source::TerrainError;

/// The terrain source's file name in the tests.
pub const FILE: &str = "t.terrain";

fn encode(width: u32, height: u32, color: ColorType, depth: BitDepth, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(color);
    encoder.set_depth(depth);
    encoder.set_compression(png::Compression::Fast);
    encoder.set_filter(png::Filter::NoFilter);
    let written = encoder.write_header().and_then(|mut writer| {
        writer.write_image_data(data)?;
        writer.finish()
    });
    if let Err(e) = written {
        panic!("the test image doesn't encode: {e}");
    }
    out
}

/// A 16-bit grayscale PNG with `f(column, row)` as each pixel.
pub fn gray16(width: u32, height: u32, f: impl Fn(u32, u32) -> u16) -> Vec<u8> {
    let mut data = Vec::with_capacity(width as usize * height as usize * 2);
    for r in 0..height {
        for c in 0..width {
            data.extend_from_slice(&f(c, r).to_be_bytes());
        }
    }
    encode(
        width,
        height,
        ColorType::Grayscale,
        BitDepth::Sixteen,
        &data,
    )
}

/// An 8-bit grayscale PNG.
pub fn gray8(width: u32, height: u32, f: impl Fn(u32, u32) -> u8) -> Vec<u8> {
    let data: Vec<u8> = (0..height)
        .flat_map(|r| (0..width).map(move |c| (c, r)))
        .map(|(c, r)| f(c, r))
        .collect();
    encode(width, height, ColorType::Grayscale, BitDepth::Eight, &data)
}

/// An 8-bit RGBA PNG.
pub fn rgba8(width: u32, height: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let data: Vec<u8> = (0..height)
        .flat_map(|r| (0..width).map(move |c| (c, r)))
        .flat_map(|(c, r)| f(c, r))
        .collect();
    encode(width, height, ColorType::Rgba, BitDepth::Eight, &data)
}

/// The files a cook reads, by logical path, and the triangle counts of meshes.
#[derive(Default)]
pub struct Files {
    files: HashMap<String, Vec<u8>>,
    triangles: HashMap<String, u32>,
}

impl Files {
    /// The files of a flat terrain of `samples` × `samples` samples, named `t/height`.
    pub fn flat(samples: u32) -> Self {
        let mut f = Self::default();
        f.png("t/height", gray16(samples, samples, |_, _| 1000));
        f
    }

    /// Adds a PNG by logical path.
    pub fn png(&mut self, logical: &str, bytes: Vec<u8>) -> &mut Self {
        self.files.insert(image_file(logical), bytes);
        self
    }

    /// Sets a mesh's triangle count.
    pub fn mesh(&mut self, logical: &str, triangles: u32) -> &mut Self {
        self.triangles.insert(logical.to_owned(), triangles);
        self
    }

    /// Cooks `source` from these files.
    pub fn cook(&self, source: &str) -> Result<Cooked, Vec<TerrainError>> {
        let read = |path: &str| self.files.get(path).cloned();
        let triangles = |mesh: &str| self.triangles.get(mesh).copied();
        cook(
            FILE,
            source.as_bytes(),
            &Inputs {
                read: &read,
                triangles: &triangles,
            },
        )
    }
}

/// A layer table with the textures of layer `n` and the given extra lines.
pub fn layer(n: usize, extra: &str) -> String {
    format!(
        "[[layer]]\nbase_color = \"t/l{n}_color\"\nnormal = \"t/l{n}_normal\"\norm = \"t/l{n}_orm\"\ntiling = 4\n{extra}\n"
    )
}

/// A terrain source: `top` adds top-level fields, and there are `layers` plain layers.
pub fn source(top: &str, layers: usize) -> String {
    let tables: String = (0..layers).map(|n| layer(n, "")).collect();
    format!("heightmap = \"t/height\"\nheight_range = [-20.0, 380.0]\n{top}\n{tables}")
}

/// Weight images for `points` × `points` weight points, painted with `weights(x, z)`: the
/// weight of each of the `images` × 4 layers.
pub fn weight_pngs(
    points: u32,
    images: usize,
    weights: impl Fn(u32, u32) -> Vec<u8>,
) -> Vec<Vec<u8>> {
    (0..images)
        .map(|i| {
            rgba8(points, points, |x, z| {
                let w = weights(x, z);
                std::array::from_fn(|k| w.get(4 * i + k).copied().unwrap_or(0))
            })
        })
        .collect()
}

/// Adds weight images `t/w0`, `t/w1`, … to `files`; the result is the source line that names
/// them.
pub fn with_weights(files: &mut Files, images: Vec<Vec<u8>>) -> String {
    let names: Vec<String> = (0..images.len()).map(|i| format!("\"t/w{i}\"")).collect();
    for (i, png) in images.into_iter().enumerate() {
        files.png(&format!("t/w{i}"), png);
    }
    format!("weight_images = [{}]", names.join(", "))
}

/// A 33-sample terrain with 16 layers, one painted fully at each weight point, chosen by
/// `layer_of(x, z)` over the 17 × 17 weight points.
pub fn painted(layer_of: impl Fn(u32, u32) -> usize) -> Terrain {
    let mut files = Files::flat(33);
    let images = weight_pngs(17, 4, |x, z| {
        let mut w = vec![0; 16];
        w[layer_of(x, z)] = 255;
        w
    });
    let top = with_weights(&mut files, images);
    match files.cook(&source(&top, 16)) {
        Ok(cooked) => cooked.terrain,
        Err(e) => panic!("the painted terrain doesn't cook: {e:?}"),
    }
}
