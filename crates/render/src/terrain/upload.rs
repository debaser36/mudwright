//! The terrain's chunked upload (ENG-TER, Uploads). When a terrain joins the scene, its
//! textures are created whole, then filled a run of whole rows at a time, at most the scene's
//! cap of bytes per frame: the heights, the hole mask, the weight points' first texels, then
//! their third weights. Each run's bytes are made from the cooked data as it is written, so no
//! full-size copy of the GPU data waits in RAM.

use std::sync::Arc;

use mudwright_terrain::{Grid, Terrain, WeightPoint};

use super::GpuTerrain;
use crate::gpu::{Gpu, GpuTexture};

/// Terrain uploads' cap per frame in Loading and Hold, in bytes (ENG-TER-031).
pub const TERRAIN_UPLOAD_CAP_LOADING: u64 = 64_000_000;

/// Terrain uploads' cap per frame in every other state, in bytes: a hot reload's (ENG-TER-031).
pub const TERRAIN_UPLOAD_CAP_OTHER: u64 = 4_000_000;

/// The textures an upload fills, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Heights,
    Holes,
    Weights,
    Third,
}

const PARTS: [Part; 4] = [Part::Heights, Part::Holes, Part::Weights, Part::Third];

/// A terrain whose GPU data is being uploaded.
pub(super) struct Upload {
    pub(super) terrain: Arc<Terrain>,
    /// The terrain's grid, held until the last row is written; a released one uploads as
    /// empty.
    grid: Arc<Grid>,
    pub(super) gpu: GpuTerrain,
    /// The part being filled, an index into `PARTS`, and the rows of it written.
    part: usize,
    row: u32,
}

impl Upload {
    /// Starts the upload of `terrain`: its textures exist, and nothing is written yet.
    pub(super) fn new(gpu: &mut Gpu, terrain: &Arc<Terrain>) -> Self {
        Self {
            terrain: Arc::clone(terrain),
            grid: terrain.grid().unwrap_or_default(),
            gpu: super::create(gpu, terrain),
            part: 0,
            row: 0,
        }
    }

    /// Whether every texture is filled.
    pub(super) fn done(&self) -> bool {
        self.part >= PARTS.len()
    }

    /// Writes the next runs of whole rows, `cap` bytes at most; a frame whose cap holds less
    /// than one row still writes one, so the upload ends. Returns the bytes written.
    pub(super) fn step(&mut self, gpu: &Gpu, cap: u64) -> u64 {
        let mut written = 0;
        while let Some(&part) = PARTS.get(self.part) {
            let texture = self.texture(part);
            let rows = texture.texture.height();
            let row_bytes = u64::from(texture.texture.width() * texel_bytes(part));
            let fit = (cap.saturating_sub(written) / row_bytes).min(u64::from(rows - self.row));
            let n = match u32::try_from(fit).unwrap_or(u32::MAX) {
                0 if written == 0 => 1,
                0 => break,
                n => n,
            };
            let bytes = self.rows(part, self.row, self.row + n);
            write_rows(gpu, texture, &bytes, self.row, n);
            written += bytes.len() as u64;
            self.row += n;
            if self.row == rows {
                self.part += 1;
                self.row = 0;
            }
        }
        if self.done() {
            // The GPU holds its copy now (ENG-TER, Cooked form and memory).
            self.grid = Arc::default();
        }
        written
    }

    fn texture(&self, part: Part) -> &GpuTexture {
        match part {
            Part::Heights => &self.gpu.heights,
            Part::Holes => &self.gpu.holes,
            Part::Weights => &self.gpu.weights,
            Part::Third => &self.gpu.third,
        }
    }

    /// The bytes of a part's rows `from..to`.
    fn rows(&self, part: Part, from: u32, to: u32) -> Vec<u8> {
        let (t, g) = (&*self.terrain, &*self.grid);
        let width = self.texture(part).texture.width();
        let span = (from * width) as usize..(to * width) as usize;
        match part {
            // A released grid has no heights: its texture is written with zeros.
            Part::Heights => match g.heights.get(span.clone()) {
                Some(heights) => heights.iter().flat_map(|h| h.to_le_bytes()).collect(),
                None => vec![0; 2 * span.len()],
            },
            Part::Holes if g.holes.is_empty() => vec![0; 4 * span.len()],
            Part::Holes => (from..to)
                .flat_map(|z| (0..width).map(move |k| hole_word(t, g, z, k)))
                .flat_map(u32::to_le_bytes)
                .collect(),
            Part::Weights => points(g)[span]
                .iter()
                .flat_map(|p| &p.0[..4])
                .copied()
                .collect(),
            Part::Third => points(g)[span].iter().map(|p| p.0[4]).collect(),
        }
    }
}

/// The bytes of one texel of a part's texture.
fn texel_bytes(part: Part) -> u32 {
    match part {
        Part::Heights => 2,
        Part::Holes | Part::Weights => 4,
        Part::Third => 1,
    }
}

/// The weight points as uploaded: without weight images, one point of layer 0 alone.
fn points(g: &Grid) -> &[WeightPoint] {
    // `WeightPoint::new([0; 4], [255, 0, 0])`, packed.
    const ALONE: [WeightPoint; 1] = [WeightPoint([0, 0, 255, 0, 0])];
    if g.weights.is_empty() {
        &ALONE
    } else {
        &g.weights
    }
}

/// The hole bits of cells `32k..32k + 32` along X in row `z`, the first in the lowest bit; the
/// cooked mask holds one bit per cell, row after row, the first in each byte's lowest bit.
pub(super) fn hole_word(t: &Terrain, g: &Grid, z: u32, k: u32) -> u32 {
    let cells = t.cells_x();
    let first = u64::from(z) * u64::from(cells) + u64::from(32 * k);
    let count = (cells - 32 * k).min(32);
    let byte = (first / 8) as usize;
    let mut window = [0u8; 8];
    let end = (byte + 5).min(g.holes.len());
    window[..end - byte].copy_from_slice(&g.holes[byte..end]);
    let bits = u64::from_le_bytes(window) >> (first % 8);
    let mask = if count == 32 {
        u32::MAX
    } else {
        (1 << count) - 1
    };
    (bits as u32) & mask
}

/// Writes `rows` whole rows of a texture from row `first` on.
pub(super) fn write_rows(gpu: &Gpu, texture: &GpuTexture, bytes: &[u8], first: u32, rows: u32) {
    let t = &texture.texture;
    gpu.queue().write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: t,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: 0,
                y: first,
                z: 0,
            },
            aspect: wgpu::TextureAspect::All,
        },
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(bytes.len() as u32 / rows),
            rows_per_image: Some(rows),
        },
        wgpu::Extent3d {
            width: t.width(),
            height: rows,
            depth_or_array_layers: 1,
        },
    );
}
