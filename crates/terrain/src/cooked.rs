//! The cooked terrain: plain data, its byte form, and the lookups that need no other crate
//! (ENG-TER, Cooked form and memory).

use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard};

use crate::quadtree::Quadtree;
use crate::source::{
    BLOCK_CELLS, Cover, Layer, MAX_COVER_KINDS, MAX_LAYERS, MAX_SAMPLES, WeightResolution,
};

/// The cooked format's version; the kind's cook version moves with it.
pub const FORMAT_VERSION: u32 = 3;
const MAGIC: [u8; 4] = *b"MWTR";

/// One weight point in 5 bytes: four 4-bit layer indices and three 8-bit weights, the fourth
/// weight being the rest to 1 (ENG-TER, Material layers). Slot 0 holds the strongest layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WeightPoint(pub [u8; 5]);

impl WeightPoint {
    /// A point from four layer indices below 16 and the first three weights.
    pub fn new(layers: [u8; 4], weights: [u8; 3]) -> Self {
        let l = u16::from(layers[0] & 15)
            | u16::from(layers[1] & 15) << 4
            | u16::from(layers[2] & 15) << 8
            | u16::from(layers[3] & 15) << 12;
        let l = l.to_le_bytes();
        Self([l[0], l[1], weights[0], weights[1], weights[2]])
    }

    /// The four layer indices, strongest first.
    pub fn layers(self) -> [u8; 4] {
        let l = u16::from_le_bytes([self.0[0], self.0[1]]);
        [
            (l & 15) as u8,
            (l >> 4 & 15) as u8,
            (l >> 8 & 15) as u8,
            (l >> 12) as u8,
        ]
    }

    /// The four weights as stored, in units of 1/255, summing to 255.
    pub fn raw_weights(self) -> [u8; 4] {
        let [_, _, a, b, c] = self.0;
        [a, b, c, 255 - a.saturating_add(b).saturating_add(c)]
    }

    /// The four weights, summing to 1.
    pub fn weights(self) -> [f32; 4] {
        self.raw_weights().map(|w| f32::from(w) / 255.0)
    }

    /// The point the cook makes of a weight-image pixel's layer weights, `w[n]` being layer
    /// n's, on a terrain of `layers` layers (ENG-TER-006, ENG-TER-030).
    pub fn of_layer_weights(w: &[u8; 16], layers: usize) -> Self {
        crate::cook::top_four(w, layers).0
    }
}

/// A cooked terrain (ENG-TER, Cooked form and memory).
#[derive(Debug, Clone, PartialEq)]
pub struct Terrain {
    /// The samples along +X.
    pub width: u32,
    /// The samples along +Z.
    pub depth: u32,
    /// The distance between neighboring samples, in meters.
    pub spacing: f32,
    /// The region-space X and Z of sample (0, 0).
    pub origin: [f32; 2],
    /// The heights of stored value 0 and 65,535, in meters.
    pub height_range: (f32, f32),
    /// The heights, the hole mask, and the weight points, until they are released.
    pub grid: GridSlot,
    /// The height bounds of the quadtree's nodes.
    pub quadtree: Quadtree,
    /// How many weight points the terrain has per cell.
    pub weight_resolution: WeightResolution,
    /// The strongest layer at each weight point; empty exactly when the grid has no weights.
    /// The [`LayerMap`]s made from the terrain share it.
    pub strongest: Arc<[u8]>,
    /// The layers: entry n is layer n.
    pub layers: Vec<Layer>,
    /// The distance in meters beyond which terrain shades from the color map alone.
    pub far_shading_distance: f32,
    /// The distance in meters within which ground cover grows.
    pub cover_distance: f32,
    /// The logical path of the color map, the texture sub-asset that the asset kind cooks with
    /// the terrain (ENG-TER-035); `None` for a terrain cooked without one.
    pub color_map: Option<String>,
}

/// The heights, the hole mask, and the weight points of a terrain: the data that physics and
/// render take their own copies of (ENG-TER, Cooked form and memory).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Grid {
    /// The heights as stored, row by row from Z = 0.
    pub heights: Vec<u16>,
    /// One bit per cell, row by row, lowest bit first, set for a hole; empty without holes.
    pub holes: Vec<u8>,
    /// The weight points, row by row; empty without weight images, where all is layer 0.
    pub weights: Vec<WeightPoint>,
}

/// A terrain's grid until it is released. Physics builds its height field from the grid and
/// render uploads it; then the world layer releases it, so that each copy exists once while
/// the region is active (ENG-TER, Cooked form and memory). A released grid reads as an empty
/// one: no heights, no holes, and no weight points.
///
/// Cloning shares the grid, and releasing a clone's leaves the original's in place.
#[derive(Default)]
pub struct GridSlot(RwLock<Option<Arc<Grid>>>);

impl GridSlot {
    fn read(&self) -> RwLockReadGuard<'_, Option<Arc<Grid>>> {
        // Only a release writes the slot, and it can't leave it half written.
        self.0.read().unwrap_or_else(PoisonError::into_inner)
    }
}

impl From<Grid> for GridSlot {
    fn from(grid: Grid) -> Self {
        Self(RwLock::new(Some(Arc::new(grid))))
    }
}

impl Clone for GridSlot {
    fn clone(&self) -> Self {
        Self(RwLock::new(self.read().clone()))
    }
}

impl PartialEq for GridSlot {
    fn eq(&self, other: &Self) -> bool {
        *self.read() == *other.read()
    }
}

impl std::fmt::Debug for GridSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.read().as_deref() {
            Some(g) => f
                .debug_struct("GridSlot")
                .field("heights", &g.heights.len())
                .field("holes", &g.holes.len())
                .field("weights", &g.weights.len())
                .finish(),
            None => f.write_str("GridSlot(released)"),
        }
    }
}

/// Where the weight points lie: the region-space X and Z of point (0, 0), the distance between
/// points, and their counts along X and Z.
#[derive(Debug, Clone, Copy, PartialEq)]
struct LayerGrid {
    origin: [f32; 2],
    step: f32,
    points: (u32, u32),
}

/// The strongest layer at each weight point, one byte per point (ENG-TER-017).
#[derive(Debug, Clone, PartialEq)]
pub struct LayerMap {
    grid: LayerGrid,
    strongest: Arc<[u8]>,
}

impl LayerMap {
    /// The strongest layer at the weight point nearest a region-space position; `None` beyond
    /// the grid's extent.
    pub fn layer_at(&self, x: f32, z: f32) -> Option<u8> {
        nearest_layer(self.grid, &self.strongest, x, z)
    }
}

/// The entry of `strongest` at the weight point nearest (x, z); without entries, layer 0 alone
/// everywhere in the extent (ENG-TER-030).
fn nearest_layer(grid: LayerGrid, strongest: &[u8], x: f32, z: f32) -> Option<u8> {
    let step = f64::from(grid.step);
    let nearest = |p: f32, origin: f32, points: u32| -> Option<u32> {
        let i = ((f64::from(p) - f64::from(origin)) / step + 0.5).floor();
        (i >= 0.0 && i < f64::from(points)).then_some(i as u32)
    };
    let (nx, nz) = grid.points;
    let px = nearest(x, grid.origin[0], nx)?;
    let pz = nearest(z, grid.origin[1], nz)?;
    if strongest.is_empty() {
        return Some(0);
    }
    strongest
        .get(pz as usize * nx as usize + px as usize)
        .copied()
}

/// Whether a grid side of `samples` samples follows the grid rules: a multiple of 32 cells
/// plus one sample, at most 8,001 samples (ENG-TER-003).
pub fn valid_side(samples: u32) -> bool {
    (BLOCK_CELLS + 1..=MAX_SAMPLES).contains(&samples) && (samples - 1).is_multiple_of(BLOCK_CELLS)
}

impl Terrain {
    /// The cells along +X.
    pub fn cells_x(&self) -> u32 {
        self.width - 1
    }

    /// The cells along +Z.
    pub fn cells_z(&self) -> u32 {
        self.depth - 1
    }

    /// The weight points along X and Z.
    pub fn weight_points(&self) -> (u32, u32) {
        (
            self.weight_resolution.points(self.cells_x()),
            self.weight_resolution.points(self.cells_z()),
        )
    }

    /// The region-space X and Z of a sample.
    pub fn sample_position(&self, sx: u32, sz: u32) -> [f32; 2] {
        [
            self.origin[0] + sx as f32 * self.spacing,
            self.origin[1] + sz as f32 * self.spacing,
        ]
    }

    /// The grid, until it is released.
    pub fn grid(&self) -> Option<Arc<Grid>> {
        self.grid.read().clone()
    }

    /// The grid to change, as a cook or a test does; a released one comes back empty. Changing
    /// a grid that a clone shares copies it first.
    pub fn grid_mut(&mut self) -> &mut Grid {
        let slot = self
            .grid
            .0
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        Arc::make_mut(slot.get_or_insert_with(Arc::default))
    }

    /// Releases the grid, once physics and render hold their copies of it; the memory goes
    /// with the last of the [`Self::grid`]s still held.
    pub fn release_grid(&self) {
        drop(self.take_grid());
    }

    /// Releases the grid as [`Self::release_grid`] does, and hands over this terrain's share of
    /// it, so the caller chooses the thread that frees it.
    pub fn take_grid(&self) -> Option<Arc<Grid>> {
        self.grid
            .0
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// Whether the grid has a hole mask; a released one has none.
    pub fn has_holes(&self) -> bool {
        self.grid
            .read()
            .as_ref()
            .is_some_and(|g| !g.holes.is_empty())
    }

    /// Whether the grid has weight points; a released one has none.
    pub fn has_weights(&self) -> bool {
        self.grid
            .read()
            .as_ref()
            .is_some_and(|g| !g.weights.is_empty())
    }

    /// The height of a sample in meters, or `None` outside the grid.
    pub fn sample_height(&self, sx: u32, sz: u32) -> Option<f32> {
        self.sample_in(self.grid.read().as_deref()?, sx, sz)
    }

    fn sample_in(&self, grid: &Grid, sx: u32, sz: u32) -> Option<f32> {
        if sx >= self.width || sz >= self.depth {
            return None;
        }
        let raw = *grid
            .heights
            .get(sz as usize * self.width as usize + sx as usize)?;
        Some(self.height_of(raw))
    }

    /// The height in meters of a stored 16-bit value: the one conversion that drawing, physics,
    /// and these lookups share.
    pub fn height_of(&self, raw: u16) -> f32 {
        let (lo, hi) = (
            f64::from(self.height_range.0),
            f64::from(self.height_range.1),
        );
        (lo + f64::from(raw) / 65535.0 * (hi - lo)) as f32
    }

    /// The height in meters of the ground at grid position (`gx`, `gz`), in cells from sample
    /// (0, 0): on the cell's two triangles, split along the diagonal from its corner at the
    /// highest X and lowest Z to its corner at the lowest X and highest Z, as physics splits it
    /// (ENG-TER, Collision). Beyond the grid, the height at its nearest edge.
    pub fn ground_height(&self, gx: f32, gz: f32) -> f32 {
        let (cx, cz) = (self.cells_x(), self.cells_z());
        let (x, z) = (gx.clamp(0.0, cx as f32), gz.clamp(0.0, cz as f32));
        // The cell: the last one for a point on the grid's far edges.
        let (sx, sz) = (
            (x as u32).min(cx.saturating_sub(1)),
            (z as u32).min(cz.saturating_sub(1)),
        );
        let (fx, fz) = (x - sx as f32, z - sz as f32);
        let grid = self.grid.read();
        let h = |dx: u32, dz: u32| {
            grid.as_deref()
                .and_then(|g| self.sample_in(g, sx + dx, sz + dz))
                .unwrap_or(0.0)
        };
        if fx + fz <= 1.0 {
            h(0, 0) + fx * (h(1, 0) - h(0, 0)) + fz * (h(0, 1) - h(0, 0))
        } else {
            h(1, 1) + (1.0 - fx) * (h(0, 1) - h(1, 1)) + (1.0 - fz) * (h(1, 0) - h(1, 1))
        }
    }

    /// Whether a cell is a hole; a cell beyond the grid is not.
    pub fn is_hole(&self, cx: u32, cz: u32) -> bool {
        if cx >= self.cells_x() || cz >= self.cells_z() {
            return false;
        }
        let bit = cz as usize * self.cells_x() as usize + cx as usize;
        self.grid.read().as_ref().is_some_and(|g| {
            g.holes
                .get(bit / 8)
                .is_some_and(|b| b >> (bit % 8) & 1 == 1)
        })
    }

    /// The weight point at a position of the weight grid; without weight images, layer 0 alone.
    pub fn weight_point(&self, px: u32, pz: u32) -> Option<WeightPoint> {
        let grid = self.grid.read();
        self.point_in(grid.as_deref().map_or(&[], |g| &g.weights), px, pz)
    }

    fn point_in(&self, weights: &[WeightPoint], px: u32, pz: u32) -> Option<WeightPoint> {
        let (nx, nz) = self.weight_points();
        if px >= nx || pz >= nz {
            return None;
        }
        if weights.is_empty() {
            return Some(WeightPoint::new([0; 4], [255, 0, 0]));
        }
        weights
            .get(pz as usize * nx as usize + px as usize)
            .copied()
    }

    /// The layers blended at grid position (`gx`, `gz`), in cells, as shading blends them: the
    /// four weight points around it weighted by their bilinear shares, the four strongest layers
    /// kept and renormalized, the lower layer index first between equal weights (ENG-TER,
    /// Material layers). Each entry is a layer and its weight; the weights sum to 1, and an
    /// unused entry has weight 0.
    pub fn layer_blend(&self, gx: f32, gz: f32) -> [(u8, f32); 4] {
        let grid = self.grid.read();
        let weights = grid.as_deref().map_or(&[][..], |g| &g.weights);
        let (nx, nz) = if weights.is_empty() {
            (1, 1)
        } else {
            self.weight_points()
        };
        let last = [nx.saturating_sub(1), nz.saturating_sub(1)];
        let divisor = self.weight_resolution.divisor() as f32;
        let p = [
            (gx / divisor).clamp(0.0, last[0] as f32),
            (gz / divisor).clamp(0.0, last[1] as f32),
        ];
        let p0 = [(p[0] as u32).min(last[0]), (p[1] as u32).min(last[1])];
        let p1 = [(p0[0] + 1).min(last[0]), (p0[1] + 1).min(last[1])];
        let f = [p[0] - p0[0] as f32, p[1] - p0[1] as f32];
        // Four points of four layers each: at most 16 distinct layers.
        let mut sums = [(0u8, 0.0f32); 16];
        let mut count = 0;
        for corner in 0..4u32 {
            let (dx, dz) = (corner & 1 == 1, corner >> 1 == 1);
            let share = if dx { f[0] } else { 1.0 - f[0] } * if dz { f[1] } else { 1.0 - f[1] };
            if share <= 0.0 {
                continue;
            }
            let at = [
                if dx { p1[0] } else { p0[0] },
                if dz { p1[1] } else { p0[1] },
            ];
            let Some(point) = self.point_in(weights, at[0], at[1]) else {
                continue;
            };
            for (l, w) in point.layers().into_iter().zip(point.weights()) {
                let w = share * w;
                if w <= 0.0 {
                    continue;
                }
                match sums[..count].iter_mut().find(|(id, _)| *id == l) {
                    Some((_, sum)) => *sum += w,
                    None => {
                        sums[count] = (l, w);
                        count += 1;
                    }
                }
            }
        }
        let mut blend = [(0u8, 0.0f32); 4];
        let mut total = 0.0;
        for slot in &mut blend {
            let mut best: Option<usize> = None;
            for (n, &(id, w)) in sums[..count].iter().enumerate() {
                if w <= 0.0 {
                    continue;
                }
                let better = best.is_none_or(|b| {
                    let (bid, bw) = sums[b];
                    w > bw || (w == bw && id < bid)
                });
                if better {
                    best = Some(n);
                }
            }
            let Some(b) = best else { break };
            *slot = sums[b];
            total += sums[b].1;
            sums[b].1 = 0.0;
        }
        if total > 0.0 {
            for slot in &mut blend {
                slot.1 /= total;
            }
        } else {
            blend[0] = (0, 1.0);
        }
        blend
    }

    /// The strongest layer at the weight point nearest a region-space position, which is what a
    /// query hit names (ENG-TER-017); `None` beyond the grid's extent.
    pub fn strongest_layer_at(&self, x: f32, z: f32) -> Option<u8> {
        nearest_layer(self.layer_grid(), &self.strongest, x, z)
    }

    /// The map of the strongest layer at each weight point, which physics holds to name a
    /// hit's layer; it shares the terrain's, so the loaded asset and physics hold one copy
    /// (ENG-TER, Cooked form and memory).
    pub fn layer_map(&self) -> LayerMap {
        LayerMap {
            grid: self.layer_grid(),
            strongest: self.strongest.clone(),
        }
    }

    fn layer_grid(&self) -> LayerGrid {
        LayerGrid {
            origin: self.origin,
            step: self.spacing * self.weight_resolution.divisor() as f32,
            points: self.weight_points(),
        }
    }

    /// The cooked bytes: the asset's one base part, of a terrain whose grid is in place.
    pub fn to_bytes(&self) -> Vec<u8> {
        let (grid, empty) = (self.grid(), Grid::default());
        let g = grid.as_deref().unwrap_or(&empty);
        let mut out = Vec::with_capacity(g.heights.len() * 2 + g.holes.len() + 1024);
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        for v in [self.width, self.depth] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in [
            self.spacing,
            self.origin[0],
            self.origin[1],
            self.height_range.0,
            self.height_range.1,
            self.far_shading_distance,
            self.cover_distance,
        ] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.push(match self.weight_resolution {
            WeightResolution::Full => 0,
            WeightResolution::Half => 1,
            WeightResolution::Quarter => 2,
        });
        out.push(u8::from(!g.holes.is_empty()));
        out.push(u8::from(!g.weights.is_empty()));
        out.push(self.layers.len() as u8);
        for layer in &self.layers {
            for s in [&layer.base_color, &layer.normal, &layer.orm] {
                put_text(&mut out, s);
            }
            out.extend_from_slice(&layer.tiling.to_le_bytes());
            out.push(u8::from(layer.surface.is_some()));
            put_text(&mut out, layer.surface.as_deref().unwrap_or(""));
            out.push(layer.cover.len() as u8);
            for c in &layer.cover {
                put_text(&mut out, &c.mesh);
                for v in [c.density, c.size.0, c.size.1, c.min_weight] {
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
        out.push(u8::from(self.color_map.is_some()));
        put_text(&mut out, self.color_map.as_deref().unwrap_or(""));
        for h in &g.heights {
            out.extend_from_slice(&h.to_le_bytes());
        }
        out.extend_from_slice(&g.holes);
        self.quadtree.write(&mut out);
        for w in &g.weights {
            out.extend_from_slice(&w.0);
        }
        out.extend_from_slice(&self.strongest);
        out
    }

    /// Reads cooked bytes. Fails, without panicking, on bytes that aren't a cooked terrain.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        Self::from_blocks([bytes.to_vec()])
    }

    /// Reads cooked bytes from the blocks they were stored in, in order, dropping each block
    /// once read, so the terrain's buffers fill without a whole copy of the bytes (ENG-TER,
    /// Cooked form and memory). Fails as [`Self::from_bytes`] does.
    pub fn from_blocks(blocks: impl IntoIterator<Item = Vec<u8>>) -> Result<Self, String> {
        let mut r = Reader {
            blocks: blocks.into_iter(),
            block: Vec::new(),
            at: 0,
        };
        if r.take(4)? != MAGIC {
            return Err("not a cooked terrain".into());
        }
        let version = r.u32()?;
        if version != FORMAT_VERSION {
            return Err(format!(
                "cooked terrain format {version}, {FORMAT_VERSION} needed"
            ));
        }
        let (width, depth) = (r.u32()?, r.u32()?);
        if !valid_side(width) || !valid_side(depth) {
            return Err(format!("a {width} × {depth} grid breaks the grid rules"));
        }
        let spacing = r.f32()?;
        let origin = [r.f32()?, r.f32()?];
        let height_range = (r.f32()?, r.f32()?);
        let far_shading_distance = r.f32()?;
        let cover_distance = r.f32()?;
        let weight_resolution = match r.u8()? {
            0 => WeightResolution::Full,
            1 => WeightResolution::Half,
            2 => WeightResolution::Quarter,
            n => return Err(format!("weight resolution {n} doesn't exist")),
        };
        let (has_holes, has_weights) = (r.flag()?, r.flag()?);
        let layer_count = usize::from(r.u8()?);
        if layer_count == 0 || layer_count > MAX_LAYERS {
            return Err(format!("{layer_count} layers"));
        }
        let mut layers = Vec::with_capacity(layer_count);
        for _ in 0..layer_count {
            let (base_color, normal, orm) = (r.text()?, r.text()?, r.text()?);
            let tiling = r.f32()?;
            let has_surface = r.flag()?;
            let surface = r.text()?;
            let cover_count = usize::from(r.u8()?);
            if cover_count > MAX_COVER_KINDS {
                return Err(format!("{cover_count} ground cover entries in a layer"));
            }
            let mut cover = Vec::with_capacity(cover_count);
            for _ in 0..cover_count {
                cover.push(Cover {
                    mesh: r.text()?,
                    density: r.f32()?,
                    size: (r.f32()?, r.f32()?),
                    min_weight: r.f32()?,
                });
            }
            layers.push(Layer {
                base_color,
                normal,
                orm,
                tiling,
                cover,
                surface: has_surface.then_some(surface),
            });
        }
        let has_color_map = r.flag()?;
        let color_map = r.text()?;
        let (w, d) = (width as usize, depth as usize);
        let heights = r.elements(w * d, u16::from_le_bytes)?;
        let holes = if has_holes {
            r.take(((w - 1) * (d - 1)).div_ceil(8))?
        } else {
            Vec::new()
        };
        let quadtree = Quadtree::read(
            width - 1,
            depth - 1,
            &r.take(Quadtree::byte_len(width - 1, depth - 1))?,
        )?;
        let mut grid = Grid {
            heights,
            holes,
            weights: Vec::new(),
        };
        let mut terrain = Self {
            width,
            depth,
            spacing,
            origin,
            height_range,
            grid: GridSlot::default(),
            quadtree,
            weight_resolution,
            strongest: Arc::default(),
            layers,
            far_shading_distance,
            cover_distance,
            color_map: has_color_map.then_some(color_map),
        };
        if has_weights {
            let (nx, nz) = terrain.weight_points();
            let n = nx as usize * nz as usize;
            grid.weights = r.elements(n, WeightPoint)?;
            terrain.strongest = r.take(n)?.into();
            let layers = layer_count as u8;
            if terrain.strongest.iter().any(|&l| l >= layers)
                || grid
                    .weights
                    .iter()
                    .any(|w| w.layers().iter().any(|&l| l >= layers))
            {
                return Err("a weight point names a layer that doesn't exist".into());
            }
        }
        terrain.grid = grid.into();
        if !r.at_end() {
            return Err("bytes left after the terrain".into());
        }
        Ok(terrain)
    }

    /// The RAM the terrain holds: its grid until it is released, the quadtree's bounds, and
    /// the strongest-layer map (ENG-TER, Cooked form and memory).
    pub fn memory(&self) -> usize {
        let grid = self.grid().map_or(0, |g| {
            g.heights.len() * 2 + g.holes.len() + g.weights.len() * size_of::<WeightPoint>()
        });
        grid + Quadtree::byte_len(self.cells_x(), self.cells_z()) + self.strongest.len()
    }
}

fn put_text(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&(text.len().min(usize::from(u16::MAX)) as u16).to_le_bytes());
    out.extend_from_slice(&text.as_bytes()[..text.len().min(usize::from(u16::MAX))]);
}

/// Reads cooked bytes from blocks in order; a block is dropped once it is read.
struct Reader<I> {
    blocks: I,
    block: Vec<u8>,
    at: usize,
}

const CUT_SHORT: &str = "the cooked terrain is cut short";

impl<I: Iterator<Item = Vec<u8>>> Reader<I> {
    /// Moves on to the next block that has bytes left once the current one is read; false
    /// once every block is.
    fn advance(&mut self) -> bool {
        while self.at == self.block.len() {
            match self.blocks.next() {
                Some(block) => (self.block, self.at) = (block, 0),
                None => return false,
            }
        }
        true
    }

    /// Whether every byte is read.
    fn at_end(&mut self) -> bool {
        !self.advance()
    }

    /// Fills `out` with the next bytes, across blocks.
    fn fill(&mut self, out: &mut [u8]) -> Result<(), String> {
        let mut done = 0;
        while done < out.len() {
            if !self.advance() {
                return Err(CUT_SHORT.into());
            }
            let n = (out.len() - done).min(self.block.len() - self.at);
            out[done..done + n].copy_from_slice(&self.block[self.at..self.at + n]);
            (self.at, done) = (self.at + n, done + n);
        }
        Ok(())
    }

    fn take(&mut self, n: usize) -> Result<Vec<u8>, String> {
        let mut out = vec![0; n];
        self.fill(&mut out)?;
        Ok(out)
    }

    /// The next `count` elements of `N` bytes each, as `f` makes them: whole runs of a block
    /// at a time, and an element split between two blocks on its own.
    fn elements<const N: usize, T>(
        &mut self,
        count: usize,
        f: impl Fn([u8; N]) -> T,
    ) -> Result<Vec<T>, String> {
        let mut out = Vec::with_capacity(count);
        while out.len() < count {
            if !self.advance() {
                return Err(CUT_SHORT.into());
            }
            let run = ((self.block.len() - self.at) / N).min(count - out.len());
            let bytes = &self.block[self.at..self.at + run * N];
            out.extend(bytes.as_chunks::<N>().0.iter().map(|c| f(*c)));
            self.at += run * N;
            if out.len() < count && self.block.len() - self.at < N {
                let mut element = [0; N];
                self.fill(&mut element)?;
                out.push(f(element));
            }
        }
        Ok(out)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn flag(&mut self) -> Result<bool, String> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            n => Err(format!("flag {n} isn't 0 or 1")),
        }
    }

    fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn f32(&mut self) -> Result<f32, String> {
        self.u32().map(f32::from_bits)
    }

    fn text(&mut self) -> Result<String, String> {
        let b = self.take(2)?;
        let len = usize::from(u16::from_le_bytes([b[0], b[1]]));
        String::from_utf8(self.take(len)?).map_err(|_| "text isn't UTF-8".to_owned())
    }
}
