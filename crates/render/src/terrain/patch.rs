//! The previews of terrain strokes on the drawn terrain's GPU data (ENG-EDIT, Terrain sculpt
//! and paint): a stroke's heights, holes, or weight points written into the drawn terrain's
//! textures once, until the re-cooked terrain replaces it.
//!
//! The first hole or paint stroke on a terrain without a hole mask or weight images grows the
//! placeholder texture the terrain was created with to the grid's size, its untouched part
//! ground or layer 0 alone as the terrain drew it, and turns its use on in the uniform. Hole
//! texels pack 32 cells, so render keeps the mask's texels on the CPU to write a patch's
//! texels whole.

use std::sync::Arc;

use mudwright_terrain::{HeightPatch, HolePatch, Terrain, WeightPatch, WeightPoint};

use super::{GpuTerrain, create_2d, texture_usage, upload};
use crate::gpu::{Gpu, GpuTexture};

/// The uniform's byte offset of the hole flag, then of the weight points along X and Z.
const FLAGS_OFFSET: usize = 48;
const POINTS_OFFSET: usize = 56;

/// A terrain stroke previewed on the drawn terrain until a re-cook replaces it: the heights,
/// the holes, or the weight points it changed.
#[derive(Debug, Clone)]
pub enum TerrainPatch {
    /// A sculpting stroke's heights.
    Heights(Arc<HeightPatch>),
    /// A hole stroke's cells.
    Holes(Arc<HolePatch>),
    /// A paint stroke's weight points.
    Weights(Arc<WeightPatch>),
}

/// What the drawn terrain keeps to take patches.
pub(super) struct Patched {
    /// How many of the scene's patches its GPU data holds.
    count: usize,
    /// The cells along X and Z.
    cells: (u32, u32),
    /// The weight points along X and Z.
    points: (u32, u32),
    /// The hole texture's texels, row by row; empty while it is the placeholder of a terrain
    /// without holes.
    hole_words: Vec<u32>,
    /// Whether the weight textures hold every weight point, not the one point of a terrain
    /// without weight images.
    weighted: bool,
}

impl Patched {
    /// The state of a terrain's GPU data as created, before any patch.
    pub(super) fn new(t: &Terrain) -> Self {
        let cells = (t.cells_x(), t.cells_z());
        let hole_words = match t.grid() {
            Some(g) if !g.holes.is_empty() => (0..cells.1)
                .flat_map(|z| {
                    let g = &g;
                    (0..cells.0.div_ceil(32)).map(move |k| upload::hole_word(t, g, z, k))
                })
                .collect(),
            _ => Vec::new(),
        };
        Self {
            count: 0,
            cells,
            points: t.weight_points(),
            hole_words,
            weighted: t.has_weights(),
        }
    }
}

impl GpuTerrain {
    /// Writes the patches it doesn't hold yet into its textures, in order.
    pub(super) fn patch(&mut self, gpu: &mut Gpu, patches: &[TerrainPatch]) {
        if patches.len() < self.patched.count {
            self.patched.count = 0;
        }
        for p in &patches[self.patched.count..] {
            match p {
                TerrainPatch::Heights(p) => self.patch_heights(gpu, p),
                TerrainPatch::Holes(p) => self.patch_holes(gpu, p),
                TerrainPatch::Weights(p) => self.patch_weights(gpu, p),
            }
        }
        self.patched.count = patches.len();
    }

    /// Culling keeps the quadtree's bounds from the cook, so a block raised above them may be
    /// culled at the view's edge until the re-cooked terrain replaces the preview.
    fn patch_heights(&self, gpu: &Gpu, p: &HeightPatch) {
        let texture = &self.heights;
        let fits = p.x + p.width <= texture.texture.width()
            && p.z + p.depth <= texture.texture.height()
            && p.heights.len() == p.width as usize * p.depth as usize;
        if fits {
            let bytes: Vec<u8> = p.heights.iter().flat_map(|h| h.to_le_bytes()).collect();
            write_rect(gpu, texture, (p.x, p.z), (p.width, p.depth), &bytes);
        }
    }

    fn patch_holes(&mut self, gpu: &mut Gpu, p: &HolePatch) {
        let (cx, cz) = self.patched.cells;
        let fits = p.x + p.width <= cx
            && p.z + p.depth <= cz
            && p.holes.len() == p.width as usize * p.depth as usize;
        if !fits || p.width == 0 || p.depth == 0 {
            return;
        }
        let words = cx.div_ceil(32);
        if self.patched.hole_words.is_empty() {
            let size = (words, cz);
            let texture = create_2d(
                gpu,
                "terrain holes",
                size,
                wgpu::TextureFormat::R32Uint,
                texture_usage(),
            );
            self.patched.hole_words = vec![0; (words * cz) as usize];
            let zeros = vec![0u8; 4 * self.patched.hole_words.len()];
            write_rect(gpu, &texture, (0, 0), size, &zeros);
            gpu.release_texture(std::mem::replace(&mut self.holes, texture));
            self.uniform[FLAGS_OFFSET..FLAGS_OFFSET + 4].copy_from_slice(&1u32.to_le_bytes());
        }
        let hole_words = &mut self.patched.hole_words;
        for dz in 0..p.depth {
            for dx in 0..p.width {
                let (x, z) = (p.x + dx, p.z + dz);
                let word = &mut hole_words[(z * words + x / 32) as usize];
                let bit = 1u32 << (x % 32);
                if p.get(x, z) == Some(true) {
                    *word |= bit;
                } else {
                    *word &= !bit;
                }
            }
        }
        let (k0, k1) = (p.x / 32, (p.x + p.width - 1) / 32);
        let bytes: Vec<u8> = (p.z..p.z + p.depth)
            .flat_map(|z| (k0..=k1).map(move |k| (z * words + k) as usize))
            .flat_map(|i| hole_words[i].to_le_bytes())
            .collect();
        write_rect(gpu, &self.holes, (k0, p.z), (k1 - k0 + 1, p.depth), &bytes);
    }

    fn patch_weights(&mut self, gpu: &mut Gpu, p: &WeightPatch) {
        let (nx, nz) = self.patched.points;
        let fits = p.x + p.width <= nx
            && p.z + p.depth <= nz
            && p.points.len() == p.width as usize * p.depth as usize;
        if !fits || p.width == 0 || p.depth == 0 {
            return;
        }
        if !self.patched.weighted {
            let alone = WeightPoint::of_layer_weights(&[0; 16], 1);
            let all = vec![alone; (nx * nz) as usize];
            let (weights, third) = weight_textures(gpu, (nx, nz), &all);
            gpu.release_texture(std::mem::replace(&mut self.weights, weights));
            gpu.release_texture(std::mem::replace(&mut self.third, third));
            let points = [nx, nz].map(u32::to_le_bytes).concat();
            self.uniform[POINTS_OFFSET..POINTS_OFFSET + 8].copy_from_slice(&points);
            self.patched.weighted = true;
        }
        let (bytes, third) = weight_bytes(&p.points);
        write_rect(gpu, &self.weights, (p.x, p.z), (p.width, p.depth), &bytes);
        write_rect(gpu, &self.third, (p.x, p.z), (p.width, p.depth), &third);
    }
}

/// The weight and third-weight textures of `size` points, filled with `points`.
fn weight_textures(
    gpu: &mut Gpu,
    size: (u32, u32),
    points: &[WeightPoint],
) -> (GpuTexture, GpuTexture) {
    let mut texture = |label, format| create_2d(gpu, label, size, format, texture_usage());
    let weights = texture("terrain weights", wgpu::TextureFormat::R32Uint);
    let third = texture("terrain third weights", wgpu::TextureFormat::R8Uint);
    let (bytes, thirds) = weight_bytes(points);
    write_rect(gpu, &weights, (0, 0), size, &bytes);
    write_rect(gpu, &third, (0, 0), size, &thirds);
    (weights, third)
}

/// The points' bytes as uploaded: the layer indices and first two weights, then the third.
fn weight_bytes(points: &[WeightPoint]) -> (Vec<u8>, Vec<u8>) {
    let bytes = points.iter().flat_map(|p| &p.0[..4]).copied().collect();
    let third = points.iter().map(|p| p.0[4]).collect();
    (bytes, third)
}

/// Writes the texels of a rectangle at `origin` of `size`, row by row.
fn write_rect(gpu: &Gpu, texture: &GpuTexture, origin: (u32, u32), size: (u32, u32), bytes: &[u8]) {
    gpu.queue().write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture.texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: origin.0,
                y: origin.1,
                z: 0,
            },
            aspect: wgpu::TextureAspect::All,
        },
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(bytes.len() as u32 / size.1),
            rows_per_image: Some(size.1),
        },
        wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
    );
}
