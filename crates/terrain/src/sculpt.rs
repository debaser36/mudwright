//! Sculpting the heightmap (ENG-EDIT, Terrain sculpt and paint): the brush that edit mode's
//! raise, lower, smooth, and flatten tools stroke the source heightmap with, and the
//! rectangle of samples a stroke changes, which the editor writes to the heightmap and
//! previews in drawing and collision until the re-cooked terrain replaces it. Only the
//! editor feature builds it.

use mudwright_core::math::Vec2;

use crate::{Terrain, WeightPoint};

/// A rectangle of the grid's samples with their heights as stored: what a stroke changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeightPatch {
    /// The first sample's column, along +X.
    pub x: u32,
    /// The first sample's row, along +Z.
    pub z: u32,
    /// The samples along X.
    pub width: u32,
    /// The samples along Z.
    pub depth: u32,
    /// The heights, row by row.
    pub heights: Vec<u16>,
}

impl HeightPatch {
    /// The rectangle of `heights`, a grid `grid_width` samples wide, with what it holds now:
    /// such as the heights an undo writes back.
    pub fn read(heights: &[u16], grid_width: u32, x: u32, z: u32, width: u32, depth: u32) -> Self {
        let mut out = Vec::with_capacity(width as usize * depth as usize);
        for r in z..z + depth {
            let start = r as usize * grid_width as usize + x as usize;
            out.extend_from_slice(heights.get(start..start + width as usize).unwrap_or(&[]));
        }
        Self {
            x,
            z,
            width,
            depth,
            heights: out,
        }
    }

    /// The stored height of sample (`sx`, `sz`), if the patch holds it.
    pub fn get(&self, sx: u32, sz: u32) -> Option<u16> {
        let (cx, cz) = (sx.checked_sub(self.x)?, sz.checked_sub(self.z)?);
        if cx >= self.width || cz >= self.depth {
            return None;
        }
        self.heights
            .get(cz as usize * self.width as usize + cx as usize)
            .copied()
    }

    /// Writes the patch into `heights`, a grid `grid_width` samples wide.
    pub fn apply(&self, heights: &mut [u16], grid_width: u32) {
        for (r, row) in self.heights.chunks(self.width.max(1) as usize).enumerate() {
            let start = (self.z as usize + r) * grid_width as usize + self.x as usize;
            if let Some(out) = heights.get_mut(start..start + row.len()) {
                out.copy_from_slice(row);
            }
        }
    }

    /// Whether the terrain's grid holds the patch's heights, as a re-cook that includes the
    /// stroke does; a released grid holds none.
    pub fn matches(&self, terrain: &Terrain) -> bool {
        let Some(grid) = terrain.grid() else {
            return false;
        };
        self.heights.len() == self.width as usize * self.depth as usize
            && self.x + self.width <= terrain.width
            && self.z + self.depth <= terrain.depth
            && (0..self.depth).all(|r| {
                let start = (self.z + r) as usize * terrain.width as usize + self.x as usize;
                let row = r as usize * self.width as usize;
                grid.heights.get(start..start + self.width as usize)
                    == self.heights.get(row..row + self.width as usize)
            })
    }
}

/// A rectangle of the grid's cells with whether each is a hole: what a hole stroke changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HolePatch {
    /// The first cell's column, along +X.
    pub x: u32,
    /// The first cell's row, along +Z.
    pub z: u32,
    /// The cells along X.
    pub width: u32,
    /// The cells along Z.
    pub depth: u32,
    /// Whether each cell is a hole, row by row.
    pub holes: Vec<bool>,
}

impl HolePatch {
    /// Whether cell (`cx`, `cz`) is a hole, if the patch holds it.
    pub fn get(&self, cx: u32, cz: u32) -> Option<bool> {
        let (dx, dz) = (cx.checked_sub(self.x)?, cz.checked_sub(self.z)?);
        if dx >= self.width || dz >= self.depth {
            return None;
        }
        self.holes
            .get(dz as usize * self.width as usize + dx as usize)
            .copied()
    }

    /// Whether the terrain's grid holds the patch's holes, as a re-cook that includes the
    /// stroke does; a released grid holds none.
    pub fn matches(&self, terrain: &Terrain) -> bool {
        terrain.grid().is_some()
            && self.holes.len() == self.width as usize * self.depth as usize
            && self.x + self.width <= terrain.cells_x()
            && self.z + self.depth <= terrain.cells_z()
            && (0..self.depth).all(|dz| {
                (0..self.width).all(|dx| {
                    self.get(self.x + dx, self.z + dz)
                        == Some(terrain.is_hole(self.x + dx, self.z + dz))
                })
            })
    }
}

/// A rectangle of the weight grid's points as the cook makes them: what a paint stroke changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeightPatch {
    /// The first point's column, along +X.
    pub x: u32,
    /// The first point's row, along +Z.
    pub z: u32,
    /// The points along X.
    pub width: u32,
    /// The points along Z.
    pub depth: u32,
    /// The points, row by row.
    pub points: Vec<WeightPoint>,
}

impl WeightPatch {
    /// The point at (`px`, `pz`) of the weight grid, if the patch holds it.
    pub fn get(&self, px: u32, pz: u32) -> Option<WeightPoint> {
        let (dx, dz) = (px.checked_sub(self.x)?, pz.checked_sub(self.z)?);
        if dx >= self.width || dz >= self.depth {
            return None;
        }
        self.points
            .get(dz as usize * self.width as usize + dx as usize)
            .copied()
    }

    /// Whether the terrain's grid holds the patch's points, as a re-cook that includes the
    /// stroke does; a released grid holds none, and a grid without weight points holds layer
    /// 0 alone at each point.
    pub fn matches(&self, terrain: &Terrain) -> bool {
        let (nx, nz) = terrain.weight_points();
        terrain.grid().is_some()
            && self.points.len() == self.width as usize * self.depth as usize
            && self.x + self.width <= nx
            && self.z + self.depth <= nz
            && (0..self.depth).all(|dz| {
                (0..self.width).all(|dx| {
                    let (px, pz) = (self.x + dx, self.z + dz);
                    self.get(px, pz) == terrain.weight_point(px, pz)
                })
            })
    }
}

/// What a sculpting stroke does to the heights under the brush.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sculpt {
    /// Raises them by the strength, in meters, at each of the brush's centers.
    Raise,
    /// Lowers them by the strength, in meters, at each of the brush's centers.
    Lower,
    /// Moves each toward the mean of its neighbors by the strength, from 0 to 1.
    Smooth,
    /// Moves each toward a height in meters by the strength, from 0 to 1.
    Flatten(f32),
}

/// How the brush's effect falls off from its center to its radius.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Falloff {
    /// The full effect up to the radius.
    Constant,
    /// Linearly to nothing at the radius.
    Linear,
    /// Along a smoothstep curve to nothing at the radius.
    #[default]
    Smooth,
}

impl Falloff {
    /// The effect at `t`, the distance from the center over the radius.
    pub fn at(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Falloff::Constant => 1.0,
            Falloff::Linear => 1.0 - t,
            Falloff::Smooth => 1.0 - t * t * (3.0 - 2.0 * t),
        }
    }
}

/// The sculpting brush.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Brush {
    /// Its radius, in meters.
    pub radius: f32,
    /// Its strength at the center: meters for raise and lower, a fraction from 0 to 1 for
    /// smooth and flatten.
    pub strength: f32,
    /// How its effect falls off toward the radius.
    pub falloff: Falloff,
}

/// One stroke of `tool` over a heightmap of `terrain`'s grid, given row by row as stored:
/// the brush is applied at each point of `path`, its centers in region-space X and Z, in
/// order. Heights stay within the 16-bit range, so within the terrain's height range.
/// Returns the rectangle of samples the brush covered with their new heights, `None` if the
/// stroke changed no height.
pub fn sculpt(
    terrain: &Terrain,
    heights: &[u16],
    tool: Sculpt,
    brush: &Brush,
    path: &[Vec2],
) -> Option<HeightPatch> {
    let (w, d) = (terrain.width, terrain.depth);
    if heights.len() != w as usize * d as usize || brush.radius <= 0.0 || w == 0 || d == 0 {
        return None;
    }
    let spacing = terrain.spacing;
    let origin = Vec2::from(terrain.origin);
    let grid = |p: Vec2| (p - origin) / spacing;
    let reach = brush.radius / spacing;
    let (mut lo, mut hi) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
    for p in path {
        lo = lo.min(grid(*p) - reach);
        hi = hi.max(grid(*p) + reach);
    }
    let last = Vec2::new((w - 1) as f32, (d - 1) as f32);
    let (lo, hi) = (lo.ceil().max(Vec2::ZERO), hi.floor().min(last));
    if !(lo.x <= hi.x && lo.y <= hi.y) {
        return None;
    }
    let (x0, z0, x1, z1) = (lo.x as u32, lo.y as u32, hi.x as u32, hi.y as u32);
    let (rw, rd) = (x1 - x0 + 1, z1 - z0 + 1);
    let (bottom, top) = (
        f64::from(terrain.height_range.0),
        f64::from(terrain.height_range.1),
    );
    let meters = |raw: u16| bottom + f64::from(raw) / 65535.0 * (top - bottom);
    let at = |x: u32, z: u32| heights[z as usize * w as usize + x as usize];
    let mut work: Vec<f64> = (z0..=z1)
        .flat_map(|z| (x0..=x1).map(move |x| (x, z)))
        .map(|(x, z)| meters(at(x, z)))
        .collect();
    let mut touched = vec![false; work.len()];
    for p in path {
        let center = grid(*p);
        // Smoothing reads the heights from before this stamp, beyond the rectangle the
        // source's.
        let before = matches!(tool, Sculpt::Smooth).then(|| work.clone());
        let height = |x: u32, z: u32| match &before {
            Some(b) if (x0..=x1).contains(&x) && (z0..=z1).contains(&z) => {
                b[((z - z0) * rw + (x - x0)) as usize]
            }
            _ => meters(at(x, z)),
        };
        for z in z0..=z1 {
            for x in x0..=x1 {
                let t = Vec2::new(x as f32, z as f32).distance(center) / reach;
                if t > 1.0 {
                    continue;
                }
                let effect = f64::from(brush.strength * brush.falloff.at(t));
                let i = ((z - z0) * rw + (x - x0)) as usize;
                let h = work[i];
                let toward = |target: f64| h + (target - h) * effect.clamp(0.0, 1.0);
                work[i] = match tool {
                    Sculpt::Raise => h + effect,
                    Sculpt::Lower => h - effect,
                    Sculpt::Flatten(target) => toward(f64::from(target)),
                    Sculpt::Smooth => {
                        let (mut sum, mut n) = (0.0, 0.0);
                        for (nx, nz) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                            let (nx, nz) = (x as i64 + nx, z as i64 + nz);
                            if (0..i64::from(w)).contains(&nx) && (0..i64::from(d)).contains(&nz) {
                                sum += height(nx as u32, nz as u32);
                                n += 1.0;
                            }
                        }
                        toward(if n > 0.0 { sum / n } else { h })
                    }
                }
                .clamp(bottom, top);
                touched[i] = true;
            }
        }
    }
    let mut patch = HeightPatch::read(heights, w, x0, z0, rw, rd);
    let scale = 65535.0 / (top - bottom);
    for ((out, h), touched) in patch.heights.iter_mut().zip(&work).zip(&touched) {
        if *touched {
            *out = ((h - bottom) * scale).round().clamp(0.0, 65535.0) as u16;
        }
    }
    let unchanged = HeightPatch::read(heights, w, x0, z0, rw, rd);
    (patch != unchanged).then_some(patch)
}

#[cfg(test)]
mod tests;
