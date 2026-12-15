//! The terrain cook: a terrain source and its images become the cooked terrain and its color
//! map (ENG-TER, Source files, Material layers, Failures). It is a function over bytes; the
//! world layer registers it as the terrain asset kind.

use std::collections::BTreeSet;
use std::io::Cursor;

use png::{BitDepth, ColorType};

use crate::color_map::{ColorMap, LayerLook, bake};
use crate::cooked::{Grid, Terrain, WeightPoint, valid_side};
use crate::quadtree::Quadtree;
use crate::source::{
    BOUND, MAX_COVER_TRIANGLES, MAX_SAMPLES, TerrainError, TerrainSource, parse_source,
};

/// What the cook reads besides the terrain source.
pub struct Inputs<'a> {
    /// Reads a file by its path under the content root; `None` if there is none.
    pub read: &'a dyn Fn(&str) -> Option<Vec<u8>>,
    /// The triangles of a ground cover mesh, by logical path; `None` if unknown, where the
    /// asset framework's own reference check reports a mesh that doesn't exist.
    pub triangles: &'a dyn Fn(&str) -> Option<u32>,
}

/// A cooked terrain with what the cooker records about it.
#[derive(Debug, Clone, PartialEq)]
pub struct Cooked {
    /// The terrain.
    pub terrain: Terrain,
    /// Its color map, baked from the layers' textures (ENG-TER-035).
    pub color_map: ColorMap,
    /// The image files the cook depends on, as paths under the content root: the terrain's
    /// images, and the layers' base color and `orm` textures that the color map bakes from,
    /// also those that don't exist yet, so that creating one cooks the terrain again.
    pub images: Vec<String>,
    /// The logical paths of the textures and meshes the terrain depends on.
    pub references: Vec<String>,
    /// Problems that don't fail the cook, such as a layer texture that doesn't decode.
    pub warnings: Vec<String>,
}

/// The file of an image named by a logical path: the logical path has no extension.
pub fn image_file(logical: &str) -> String {
    format!("{logical}.png")
}

struct Header {
    width: u32,
    height: u32,
    color: ColorType,
    depth: BitDepth,
}

fn decoder(bytes: &[u8]) -> png::Decoder<Cursor<&[u8]>> {
    let mut d = png::Decoder::new(Cursor::new(bytes));
    d.set_transformations(png::Transformations::IDENTITY);
    d
}

fn header(bytes: &[u8]) -> Result<Header, String> {
    let reader = decoder(bytes)
        .read_info()
        .map_err(|e| format!("isn't a PNG: {e}"))?;
    let info = reader.info();
    Ok(Header {
        width: info.width,
        height: info.height,
        color: info.color_type,
        depth: info.bit_depth,
    })
}

/// A PNG's samples, row by row without padding, as stored: one big-endian pair of bytes per
/// 16-bit sample.
fn decode(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut reader = decoder(bytes)
        .read_info()
        .map_err(|e| format!("isn't a PNG: {e}"))?;
    let size = reader.output_buffer_size().ok_or("is too large")?;
    let mut buf = vec![0; size];
    let frame = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("can't be decoded: {e}"))?;
    buf.truncate(frame.buffer_size());
    Ok(buf)
}

struct Cook<'a> {
    file: &'a str,
    inputs: &'a Inputs<'a>,
    errors: Vec<TerrainError>,
    images: Vec<String>,
}

/// The region-space X and Z of sample (0, 0): the source's, or the grid centered on the origin.
fn origin(src: &TerrainSource, width: u32, depth: u32) -> [f32; 2] {
    src.origin.unwrap_or_else(|| {
        let half = |samples: u32| -(f64::from(samples - 1) * f64::from(src.spacing) / 2.0) as f32;
        [half(width), half(depth)]
    })
}

impl Cook<'_> {
    fn image_error(&mut self, image: &str, problem: impl Into<String>) {
        self.errors
            .push(TerrainError::in_image(self.file, image, problem));
    }

    /// An image's bytes and header, checked against the format it must have.
    fn open(
        &mut self,
        logical: &str,
        what: &str,
        color: ColorType,
        depth: BitDepth,
    ) -> Option<(Vec<u8>, Header)> {
        let file = image_file(logical);
        let Some(bytes) = (self.inputs.read)(&file) else {
            self.image_error(
                logical,
                format!("resolves to no asset: there is no `{file}`"),
            );
            return None;
        };
        self.images.push(file);
        match header(&bytes) {
            Err(problem) => self.image_error(logical, problem),
            Ok(h) if h.color != color || h.depth != depth => {
                self.image_error(logical, format!("isn't {what}"));
            }
            Ok(h) => return Some((bytes, h)),
        }
        None
    }

    fn expect_size(&mut self, logical: &str, h: &Header, (w, d): (u32, u32), why: &str) -> bool {
        if (h.width, h.height) == (w, d) {
            return true;
        }
        self.image_error(
            logical,
            format!(
                "is {} × {} pixels, {w} × {d} needed for {why}",
                h.width, h.height
            ),
        );
        false
    }

    /// The heightmap's bytes and size, checked against the grid rules and the region's bound
    /// (ENG-TER-003).
    fn grid(&mut self, src: &TerrainSource) -> Option<(u32, u32, Vec<u8>)> {
        let path = src.heightmap.as_str();
        let (bytes, h) = self.open(
            path,
            "a 16-bit grayscale PNG",
            ColorType::Grayscale,
            BitDepth::Sixteen,
        )?;
        let (width, depth) = (h.width, h.height);
        if !valid_side(width) || !valid_side(depth) {
            self.image_error(
                path,
                format!(
                    "is {width} × {depth} samples: each side needs a multiple of 32 cells plus one sample, at most {MAX_SAMPLES}"
                ),
            );
            return None;
        }
        let o = origin(src, width, depth);
        let extent = |samples: u32| f64::from(samples - 1) * f64::from(src.spacing);
        let outside = |o: f32, samples: u32| {
            f64::from(o) < -f64::from(BOUND) || f64::from(o) + extent(samples) > f64::from(BOUND)
        };
        if outside(o[0], width) || outside(o[1], depth) {
            self.errors.push(TerrainError::new(
                self.file,
                format!(
                    "the grid, from ({}, {}) over {} × {} m, reaches outside the region's bound of ±{BOUND} m",
                    o[0],
                    o[1],
                    extent(width),
                    extent(depth)
                ),
            ));
            return None;
        }
        Some((width, depth, bytes))
    }

    /// The weight points and their strongest layers, from the decoded weight images
    /// (ENG-TER-006, ENG-TER-029, ENG-TER-030).
    fn weights(
        &mut self,
        layer_count: usize,
        images: &[(&str, Vec<u8>)],
        (nx, nz): (u32, u32),
    ) -> Option<(Vec<WeightPoint>, Vec<u8>)> {
        let mut decoded = Vec::new();
        for (path, bytes) in images {
            match decode(bytes) {
                Ok(data) => decoded.push((*path, data)),
                Err(problem) => self.image_error(path, problem),
            }
        }
        for (i, (path, data)) in decoded.iter().enumerate() {
            for k in 0..4 {
                let layer = 4 * i + k;
                let at = data.iter().skip(k).step_by(4).position(|&v| v != 0);
                if let Some(at) = at.filter(|_| layer >= layer_count) {
                    let (x, z) = (at as u32 % nx, at as u32 / nx);
                    self.image_error(
                        path,
                        format!(
                            "holds a nonzero weight for layer {layer} in channel {k} at pixel ({x}, {z}), but the terrain has {layer_count} layers"
                        ),
                    );
                }
            }
        }
        if !self.errors.is_empty() {
            return None;
        }
        let points = nx as usize * nz as usize;
        let (mut weights, mut strongest) = (Vec::new(), Vec::new());
        if decoded.is_empty() {
            return Some((weights, strongest));
        }
        weights.reserve(points);
        strongest.reserve(points);
        for p in 0..points {
            let mut w = [0u8; 16];
            for (i, (_, data)) in decoded.iter().enumerate() {
                if let Some(px) = data.get(p * 4..p * 4 + 4) {
                    w[4 * i..4 * i + 4].copy_from_slice(px);
                }
            }
            let (point, layer) = top_four(&w, layer_count);
            weights.push(point);
            strongest.push(layer);
        }
        Some((weights, strongest))
    }
}

/// The four strongest of a point's layer weights, renormalized to sum to 1 and stored as
/// three 8-bit weights, with the strongest layer. The lower layer index wins a tie; a point
/// whose weights are all zero is layer 0 alone (ENG-TER-006, ENG-TER-030).
pub(crate) fn top_four(w: &[u8; 16], layers: usize) -> (WeightPoint, u8) {
    let mut picked = [(0u8, 0u8); 4];
    let mut taken = [false; 16];
    for slot in picked.iter_mut().take(layers) {
        let mut best: Option<usize> = None;
        for l in 0..layers.min(16) {
            if !taken[l] && best.is_none_or(|b| w[l] > w[b]) {
                best = Some(l);
            }
        }
        if let Some(b) = best {
            taken[b] = true;
            *slot = (b as u8, w[b]);
        }
    }
    let sum: u32 = picked.iter().map(|p| u32::from(p.1)).sum();
    if sum == 0 {
        return (WeightPoint::new([0; 4], [255, 0, 0]), 0);
    }
    let share = |v: u8| (u32::from(v) * 255 + sum / 2) / sum;
    let mut q = [share(picked[0].1), share(picked[1].1), share(picked[2].1)];
    let mut over = (q[0] + q[1] + q[2]).saturating_sub(255);
    for v in q.iter_mut().rev() {
        let cut = over.min(*v);
        *v -= cut;
        over -= cut;
    }
    // A slot without weight names the strongest layer, so points that shade alike hold equal bytes.
    let rest = 255 - q.iter().sum::<u32>().min(255);
    let weights = [q[0], q[1], q[2], rest];
    let layers: [u8; 4] = std::array::from_fn(|i| {
        if weights[i] == 0 {
            picked[0].0
        } else {
            picked[i].0
        }
    });
    (
        WeightPoint::new(layers, [q[0] as u8, q[1] as u8, q[2] as u8]),
        picked[0].0,
    )
}

/// The hole mask's bits: one per cell, set where the pixel at the cell's first sample is
/// nonzero; empty if no cell is a hole.
fn pack_holes(mask: &[u8], width: u32, depth: u32) -> Vec<u8> {
    let (cx, cz) = ((width - 1) as usize, (depth - 1) as usize);
    let mut bits = vec![0u8; (cx * cz).div_ceil(8)];
    let mut any = false;
    for z in 0..cz {
        for x in 0..cx {
            if mask.get(z * width as usize + x).is_some_and(|&v| v != 0) {
                let bit = z * cx + x;
                bits[bit / 8] |= 1 << (bit % 8);
                any = true;
            }
        }
    }
    if any { bits } else { Vec::new() }
}

/// Each layer's look from afar, from its base color and `orm` textures, which join `images`.
/// A texture that doesn't exist shades as the neutral surface without a warning, since the
/// asset framework reports a reference that resolves to no asset; one that doesn't decode
/// shades as the neutral surface with a warning, as it shows its kind's placeholder (ENG-TER,
/// Failures).
fn layer_looks(
    src: &TerrainSource,
    inputs: &Inputs<'_>,
    images: &mut Vec<String>,
    warnings: &mut Vec<String>,
) -> Vec<LayerLook> {
    src.layers
        .iter()
        .map(|layer| {
            let mut read = |logical: &str| {
                let file = image_file(logical);
                let bytes = (inputs.read)(&file);
                if !images.contains(&file) {
                    images.push(file);
                }
                bytes
            };
            let (color, orm) = (read(&layer.base_color), read(&layer.orm));
            let (look, problems) = LayerLook::of(color.as_deref(), orm.as_deref());
            for (logical, problem) in [&layer.base_color, &layer.orm].into_iter().zip(problems) {
                if let Some(problem) = problem {
                    warnings.push(format!(
                        "the layer texture `{logical}` {problem}: the color map shades it as a neutral surface"
                    ));
                }
            }
            look
        })
        .collect()
}

/// Cooks the terrain source `file` (ENG-TER-028: every error names it and, where one is at
/// fault, the image).
pub fn cook(file: &str, source: &[u8], inputs: &Inputs<'_>) -> Result<Cooked, Vec<TerrainError>> {
    let src = parse_source(file, source)?;
    let mut c = Cook {
        file,
        inputs,
        errors: Vec::new(),
        images: Vec::new(),
    };
    for cover in src.layers.iter().flat_map(|l| &l.cover) {
        if let Some(n) = (inputs.triangles)(&cover.mesh).filter(|&n| n > MAX_COVER_TRIANGLES) {
            c.errors.push(TerrainError::new(
                file,
                format!(
                    "the ground cover mesh `{}` has {n} triangles, at most {MAX_COVER_TRIANGLES} allowed",
                    cover.mesh
                ),
            ));
        }
    }
    let grid = c.grid(&src);
    let size = grid.as_ref().map(|g| (g.0, g.1));
    let hole_mask = src.hole_mask.as_deref().and_then(|m| {
        let (bytes, h) = c.open(
            m,
            "an 8-bit grayscale PNG",
            ColorType::Grayscale,
            BitDepth::Eight,
        )?;
        let size = size?;
        c.expect_size(m, &h, size, "the heightmap's size")
            .then_some(bytes)
    });
    let weight_size = size.map(|(w, d)| {
        (
            src.weight_resolution.points(w - 1),
            src.weight_resolution.points(d - 1),
        )
    });
    let mut weight_images = Vec::new();
    for path in &src.weight_images {
        let Some((bytes, h)) = c.open(path, "an 8-bit RGBA PNG", ColorType::Rgba, BitDepth::Eight)
        else {
            continue;
        };
        if let Some(size) = weight_size
            && c.expect_size(path, &h, size, "the weight resolution")
        {
            weight_images.push((path.as_str(), bytes));
        }
    }
    let (Some((width, depth, height_bytes)), Some(weight_size)) = (grid, weight_size) else {
        return Err(c.errors);
    };
    if !c.errors.is_empty() {
        return Err(c.errors);
    }
    let Some((weights, strongest)) = c.weights(src.layers.len(), &weight_images, weight_size)
    else {
        return Err(c.errors);
    };
    let heights = match decode(&height_bytes) {
        Ok(data) => data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| u16::from_be_bytes(*p))
            .collect::<Vec<u16>>(),
        Err(problem) => {
            c.image_error(&src.heightmap, problem);
            return Err(c.errors);
        }
    };
    let holes = match (&src.hole_mask, hole_mask) {
        (Some(path), Some(bytes)) => match decode(&bytes) {
            Ok(mask) => pack_holes(&mask, width, depth),
            Err(problem) => {
                c.image_error(path, problem);
                return Err(c.errors);
            }
        },
        _ => Vec::new(),
    };
    let references: BTreeSet<String> = src
        .layers
        .iter()
        .flat_map(|l| {
            [&l.base_color, &l.normal, &l.orm]
                .into_iter()
                .chain(l.cover.iter().map(|c| &c.mesh))
        })
        .cloned()
        .collect();
    let mut images = c.images;
    let mut warnings = Vec::new();
    let looks = layer_looks(&src, inputs, &mut images, &mut warnings);
    let terrain = Terrain {
        width,
        depth,
        spacing: src.spacing,
        origin: origin(&src, width, depth),
        height_range: src.height_range,
        quadtree: Quadtree::build(width, depth, &heights),
        grid: Grid {
            heights,
            holes,
            weights,
        }
        .into(),
        weight_resolution: src.weight_resolution,
        strongest: strongest.into(),
        layers: src.layers,
        far_shading_distance: src.far_shading_distance,
        cover_distance: src.cover_distance,
        color_map: None,
    };
    let color_map = bake(&terrain, &looks);
    Ok(Cooked {
        terrain,
        color_map,
        images,
        references: references.into_iter().collect(),
        warnings,
    })
}
