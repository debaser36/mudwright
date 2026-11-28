//! Ground cover's scatter (ENG-TER, Ground cover): where each kind's instances lie around the
//! camera in one frame. Render runs the scatter on the GPU every frame, step for step as
//! [`scatter`] runs it here, so this is the reference the GPU's scatter is tested against, and
//! the instances other crates' tests check.
//!
//! Each kind tiles the grid's extent with square candidate cells of one over its density square
//! meters each, anchored at sample (0, 0), and has one candidate in every cell. A candidate's
//! place in its cell, its thinning value, its scale, and its rotation come from a hash of the
//! kind's index and the cell's coordinates alone, so placement depends on position only
//! (ENG-TER-014). A candidate grows where the ground is drawn: inside the grid, outside hole
//! cells, and where its layer's weight, blended as shading blends it, is above zero and at least
//! the kind's minimum weight. Its **key** is its distance from the camera divided by
//! `1 - THIN_FRACTION * t`, t being its thinning value, so every candidate within the inner
//! 70 % of the cover distance grows and the share that grows falls linearly to none at the edge.
//!
//! The candidates whose key is within the cover distance fall into [`BINS`] equal bins by key.
//! When they number more than the cap, the effective cover distance drops to the upper edge of
//! the last bin that keeps the count within it, and only candidates in the bins below it grow:
//! the nearest stay, and the thinning follows the new edge (ENG-TER-032).

use std::f32::consts::TAU;

use mudwright_core::math::{Vec2, Vec3};

use crate::cooked::Terrain;
use crate::source::{MAX_COVER_KINDS, MAX_LAYERS};

/// The most ground cover instances scattered in one frame (ENG-TER-032).
pub const MAX_INSTANCES: u32 = 200_000;
/// The share of the cover distance, at its far end, over which ground cover thins out.
pub const THIN_FRACTION: f32 = 0.3;
/// The bins by key that the cap lowers the effective cover distance by.
pub const BINS: u32 = 256;
/// The most kinds of ground cover a terrain has: four per layer.
pub const MAX_KINDS: usize = MAX_LAYERS * MAX_COVER_KINDS;

/// One kind of ground cover as the scatter uses it; kinds are numbered layer by layer, in the
/// order of each layer's entries.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoverKind {
    /// The layer it grows on.
    pub layer: u8,
    /// The side of its candidate cells, in meters.
    pub cell: f32,
    /// The smallest and largest scale.
    pub size: (f32, f32),
    /// The layer weight at which it starts to grow.
    pub min_weight: f32,
}

/// The kinds of ground cover of a terrain's layers.
pub fn kinds(terrain: &Terrain) -> Vec<CoverKind> {
    let mut out = Vec::new();
    for (n, layer) in terrain.layers.iter().enumerate().take(MAX_LAYERS) {
        for c in layer.cover.iter().take(MAX_COVER_KINDS) {
            out.push(CoverKind {
                layer: u8::try_from(n).unwrap_or(u8::MAX),
                cell: 1.0 / c.density.sqrt(),
                size: c.size,
                min_weight: c.min_weight,
            });
        }
    }
    out
}

/// One scattered instance of ground cover.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoverInstance {
    /// Its kind's index.
    pub kind: u32,
    /// Its candidate cell along X and Z.
    pub cell: [u32; 2],
    /// Its region-space position on the ground.
    pub position: Vec3,
    /// Its scale.
    pub scale: f32,
    /// Its rotation about +Y, in radians.
    pub yaw: f32,
}

/// One frame's scatter.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scatter {
    /// The instances, kind by kind.
    pub instances: Vec<CoverInstance>,
    /// The frame's effective cover distance in meters: the cover distance, or less where the cap
    /// lowered it.
    pub distance: f32,
}

/// The integer hash both scatters use: PCG's output permutation of one LCG step.
pub fn hash(v: u32) -> u32 {
    let state = v.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let word = ((state >> ((state >> 28) + 4)) ^ state).wrapping_mul(277_803_737);
    (word >> 22) ^ word
}

/// A hash's top 24 bits as a number in [0, 1), exactly.
fn unit(h: u32) -> f32 {
    (h >> 8) as f32 * (1.0 / 16_777_216.0)
}

/// Layer `layer`'s weight at grid position (gx, gz), in cells, as shading blends the layers:
/// the four weight points around it weighted by their bilinear shares, the four strongest
/// layers kept and renormalized, and 0 for a layer that isn't among them.
pub fn layer_weight(terrain: &Terrain, gx: f32, gz: f32, layer: u8) -> f32 {
    let (nx, nz) = if terrain.weights.is_empty() {
        (1, 1)
    } else {
        terrain.weight_points()
    };
    let last = [nx.saturating_sub(1), nz.saturating_sub(1)];
    let divisor = terrain.weight_resolution.divisor() as f32;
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
        let Some(point) = terrain.weight_point(at[0], at[1]) else {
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
    let (mut total, mut mine) = (0.0, 0.0);
    for _ in 0..4 {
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
        total += sums[b].1;
        if sums[b].0 == layer {
            mine = sums[b].1;
        }
        sums[b].1 = 0.0;
    }
    if total > 0.0 {
        mine / total
    } else {
        f32::from(layer == 0)
    }
}

/// A candidate that grows, before the cover distance and the cap.
struct Candidate {
    instance: CoverInstance,
    /// What its distance is divided by for its key: `1 - THIN_FRACTION * t`.
    thinning: f32,
}

/// What a frame's candidates are measured from: the camera, its grid-local X and Z, and the
/// frame's cover distance.
struct Around {
    camera: Vec3,
    local: Vec2,
    distance: f32,
}

/// Kind `k`'s candidate in cell (i, j), if it grows there within the ground distance.
fn candidate(
    terrain: &Terrain,
    kind: &CoverKind,
    around: &Around,
    (k, i, j): (u32, u32, u32),
) -> Option<Candidate> {
    let h0 = hash(k ^ hash(i ^ hash(j)));
    let h1 = hash(h0);
    let h2 = hash(h1);
    let h3 = hash(h2);
    let h4 = hash(h3);
    let local = [
        (i as f32 + unit(h0)) * kind.cell,
        (j as f32 + unit(h1)) * kind.cell,
    ];
    let inverse = 1.0 / terrain.spacing;
    let g = [local[0] * inverse, local[1] * inverse];
    if g[0] >= terrain.cells_x() as f32 || g[1] >= terrain.cells_z() as f32 {
        return None;
    }
    if terrain.is_hole(g[0] as u32, g[1] as u32) {
        return None;
    }
    // Beyond the distance along the ground, the key is too.
    if (Vec2::from(local) - around.local).length() >= around.distance {
        return None;
    }
    let weight = layer_weight(terrain, g[0], g[1], kind.layer);
    if weight <= 0.0 || weight < kind.min_weight {
        return None;
    }
    let position = Vec3::new(
        terrain.origin[0] + local[0],
        terrain.ground_height(g[0], g[1]),
        terrain.origin[1] + local[1],
    );
    let (lo, hi) = kind.size;
    Some(Candidate {
        instance: CoverInstance {
            kind: k,
            cell: [i, j],
            position,
            scale: lo + (hi - lo) * unit(h3),
            yaw: TAU * unit(h4),
        },
        thinning: 1.0 - THIN_FRACTION * unit(h2),
    })
}

/// The candidate cells of a kind of cell side `cell` that can lie within `distance` of the
/// camera at grid-local X or Z `camera`, along an axis of `extent` meters: a cell of margin on
/// each side.
fn cell_window(camera: f32, distance: f32, cell: f32, extent: f32) -> std::ops::Range<u32> {
    let first = ((camera - distance) / cell).floor() - 1.0;
    let last = ((camera + distance) / cell).floor() + 1.0;
    let end = (extent / cell).floor();
    let first = first.max(0.0);
    let last = last.min(end);
    if last < first {
        return 0..0;
    }
    first as u32..last as u32 + 1
}

/// The frame's scatter around `camera` within `distance`, the cover distance scaled by the draw
/// distance scale, with at most `cap` instances (see the module's description).
pub fn scatter(terrain: &Terrain, camera: Vec3, distance: f32, cap: u32) -> Scatter {
    let kinds = kinds(terrain);
    if distance <= 0.0 || kinds.is_empty() {
        return Scatter::default();
    }
    let per_meter = BINS as f32 / distance;
    let around = Around {
        camera,
        local: Vec2::new(camera.x - terrain.origin[0], camera.z - terrain.origin[1]),
        distance,
    };
    let extent = [
        terrain.cells_x() as f32 * terrain.spacing,
        terrain.cells_z() as f32 * terrain.spacing,
    ];
    let mut histogram = vec![0u32; kinds.len() * BINS as usize];
    let mut grown = Vec::new();
    for (k, kind) in kinds.iter().enumerate() {
        let index = u32::try_from(k).unwrap_or(u32::MAX);
        for j in cell_window(around.local.y, distance, kind.cell, extent[1]) {
            for i in cell_window(around.local.x, distance, kind.cell, extent[0]) {
                let Some(c) = candidate(terrain, kind, &around, (index, i, j)) else {
                    continue;
                };
                let key = c.instance.position.distance(around.camera) / c.thinning;
                if key >= distance {
                    continue;
                }
                let bin = (key * per_meter) as u32;
                if bin >= BINS {
                    continue;
                }
                histogram[k * BINS as usize + bin as usize] += 1;
                grown.push((bin, c.instance));
            }
        }
    }
    let mut kept = BINS;
    let mut running = 0u64;
    for b in 0..BINS as usize {
        let total: u64 = (0..kinds.len())
            .map(|k| u64::from(histogram[k * BINS as usize + b]))
            .sum();
        if running + total > u64::from(cap) {
            kept = b as u32;
            break;
        }
        running += total;
    }
    Scatter {
        instances: grown
            .into_iter()
            .filter(|&(bin, _)| bin < kept)
            .map(|(_, i)| i)
            .collect(),
        distance: distance * kept as f32 / BINS as f32,
    }
}

#[cfg(test)]
mod tests;
