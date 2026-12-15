//! The terrain's collider: a height field built from the cooked heights and hole mask on
//! workers, in the two stages of ENG-TER (Cooked form and memory), then moved into the world.

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use mudwright_core::math::Vec3;
use mudwright_terrain::Terrain;
use parry3d::shape::{HeightField as ParryField, HeightFieldCellStatus};
use parry3d::utils::Array2;
use rapier3d::prelude as rp;

use crate::shape::ShapeError;

/// The samples one expansion job writes at most, so that a job stays far within ENG-ASSET's job
/// length (ENG-TER-034): 16 Ki floats are 64 KiB of writes, tens of microseconds.
pub const EXPAND_SAMPLES: usize = 1 << 14;

/// The 32-bit height matrix in parry's layout, filled by block jobs (stage 1) and turned into
/// the collider by the height field job (stage 2).
///
/// Parry stores the matrix column by column, with the samples of one X column along Z next to
/// each other, so a block is a run of whole columns and the blocks write disjoint parts of
/// it. A block job expands its heights into a buffer of its own and copies them in under the
/// matrix's lock, which it holds only for that copy, so jobs on several workers share the
/// matrix through an `Arc` without a second copy of it.
pub struct HeightMatrix {
    rows: usize,
    columns: usize,
    data: Mutex<Vec<f32>>,
}

/// One expansion job: a run of whole columns of the matrix (stage 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeightBlock {
    first_column: usize,
    columns: usize,
    rows: usize,
}

impl HeightMatrix {
    /// An empty matrix for `terrain`'s grid; the zeroed allocation is the only large step.
    pub fn new(terrain: &Terrain) -> Self {
        let (columns, rows) = (terrain.width as usize, terrain.depth as usize);
        HeightMatrix {
            rows,
            columns,
            data: Mutex::new(vec![0.0; columns * rows]),
        }
    }

    /// The RAM the matrix holds.
    pub fn bytes(&self) -> usize {
        self.rows * self.columns * size_of::<f32>()
    }

    /// The RAM the field holds once [`Self::finish`] makes it from the matrix: the matrix and
    /// a status per cell.
    pub fn field_bytes(&self) -> usize {
        let cells = self.rows.saturating_sub(1) * self.columns.saturating_sub(1);
        self.bytes() + cells * size_of::<HeightFieldCellStatus>()
    }

    /// The expansion jobs, which together cover the matrix once; run them in any order, on any
    /// threads, with the same `terrain`.
    pub fn blocks(&self) -> Vec<HeightBlock> {
        let rows = self.rows;
        let per_block = (EXPAND_SAMPLES / rows.max(1)).max(1);
        (0..self.columns)
            .step_by(per_block)
            .map(|first_column| HeightBlock {
                first_column,
                columns: per_block.min(self.columns - first_column),
                rows,
            })
            .collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<f32>> {
        // A worker that panicked aborts the process (ENG-ARCH, Error handling and panics), so
        // a poisoned lock holds a matrix that is still consistent.
        self.data.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The height field job: hands the matrix to parry's constructor, which scans every height
    /// for the bounds and allocates a status per cell in one call, and marks the hole cells.
    /// It can't be split, so it is the one job exempt from the job length (ENG-TER-034). The
    /// matrix moves into the collider; nothing is copied. A terrain whose grid is released has
    /// no field.
    pub fn finish(self, terrain: &Terrain) -> Result<TerrainField, ShapeError> {
        let grid = terrain.grid().ok_or(ShapeError::HeightField)?;
        let (columns, rows) = (self.columns, self.rows);
        if columns < 2
            || rows < 2
            || (columns, rows) != (terrain.width as usize, terrain.depth as usize)
        {
            return Err(ShapeError::HeightField);
        }
        let extent = Vec3::new(
            (columns - 1) as f32 * terrain.spacing,
            0.0,
            (rows - 1) as f32 * terrain.spacing,
        );
        let data = self
            .data
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        let mut field = ParryField::new(
            Array2::new(rows, columns, data),
            rp::Vector::new(extent.x, 1.0, extent.z),
        );
        // The mask's set bits, one per cell, row by row; whole bytes without holes are skipped.
        let cells_x = terrain.cells_x() as usize;
        let cells = cells_x * terrain.cells_z() as usize;
        for (byte, &bits) in grid.holes.iter().enumerate().filter(|(_, b)| **b != 0) {
            for bit in (0..8).filter(|b| bits >> b & 1 == 1) {
                let cell = byte * 8 + bit;
                if cell < cells {
                    field.set_cell_status(
                        cell / cells_x,
                        cell % cells_x,
                        HeightFieldCellStatus::CELL_REMOVED,
                    );
                }
            }
        }
        Ok(TerrainField {
            shape: rp::SharedShape::new(field),
            extent,
            origin: terrain.origin,
        })
    }
}

impl HeightBlock {
    /// Expands the block's stored 16-bit heights into 32-bit meters in `matrix` (stage 1); a
    /// released grid's stay 0.
    pub fn expand(self, terrain: &Terrain, matrix: &HeightMatrix) {
        let Some(grid) = terrain.grid() else { return };
        let width = terrain.width as usize;
        let mut out = vec![0.0; self.columns * self.rows];
        for (k, column) in out.chunks_exact_mut(self.rows.max(1)).enumerate() {
            let x = self.first_column + k;
            for (z, out) in column.iter_mut().enumerate() {
                *out = grid
                    .heights
                    .get(z * width + x)
                    .map_or(0.0, |&raw| terrain.height_of(raw));
            }
        }
        let start = self.first_column * self.rows;
        if let Some(part) = matrix.lock().get_mut(start..start + out.len()) {
            part.copy_from_slice(&out);
        }
    }

    /// The first column and the number of columns the block covers.
    pub fn columns(&self) -> (usize, usize) {
        (self.first_column, self.columns)
    }
}

/// A built terrain height field, ready to become the terrain's body: use
/// [`crate::PhysicsWorld::add_terrain`]. Cloning shares the field.
#[derive(Clone)]
pub struct TerrainField {
    pub(crate) shape: rp::SharedShape,
    /// The full extent of the grid along X and Z, in meters.
    pub(crate) extent: Vec3,
    /// The region-space X and Z of sample (0, 0).
    pub(crate) origin: [f32; 2],
}

impl TerrainField {
    /// The RAM the field holds: its heights and its cells' statuses.
    pub fn bytes(&self) -> usize {
        self.shape.as_heightfield().map_or(0, |f| {
            size_of_val(f.heights().data()) + size_of_val(f.cells_statuses().data())
        })
    }

    /// The region-space X and Z of the field's sample (0, 0).
    pub fn origin(&self) -> [f32; 2] {
        self.origin
    }

    /// The height of the field's top surface at a region-space X and Z, where a ray straight
    /// down meets it; `None` beyond the grid and over a hole. The world layer reads an old
    /// field's ground with it, once the terrain's grid is released (ENG-TER, Hot reload).
    pub fn height_at(&self, x: f32, z: f32) -> Option<f32> {
        let aabb = self.shape.compute_local_aabb();
        let top = aabb.maxs.y + 1.0;
        let local = rp::Vector::new(
            x - self.origin[0] - self.extent.x * 0.5,
            top,
            z - self.origin[1] - self.extent.z * 0.5,
        );
        let ray = rp::Ray::new(local, -rp::Vector::Y);
        let toi = self
            .shape
            .cast_local_ray(&ray, top - aabb.mins.y + 1.0, true)?;
        Some(top - toi)
    }

    /// The field with the heights of `patch`, stored values of `terrain`'s grid, in place of
    /// its own: a terrain stroke's preview in collision (ENG-EDIT, Terrain sculpt and paint).
    /// The new field copies the heights and the holes, so its cost grows with the grid.
    #[cfg(feature = "editor")]
    pub fn patched(&self, terrain: &Terrain, patch: &mudwright_terrain::HeightPatch) -> Self {
        let Some(old) = self.shape.as_heightfield() else {
            return self.clone();
        };
        let mut heights = old.heights().clone();
        let rows = heights.nrows();
        for (i, raw) in patch.heights.iter().enumerate() {
            let width = patch.width.max(1) as usize;
            let (x, z) = (patch.x as usize + i % width, patch.z as usize + i / width);
            if z < rows && x < heights.ncols() {
                heights[(z, x)] = terrain.height_of(*raw);
            }
        }
        let mut field = ParryField::with_flags(heights, old.scale(), old.flags());
        *field.cells_statuses_mut() = old.cells_statuses().clone();
        Self {
            shape: rp::SharedShape::new(field),
            extent: self.extent,
            origin: self.origin,
        }
    }

    /// The field with the cells of `patch` made holes or ground as it says: a hole stroke's
    /// preview in collision (ENG-EDIT, Terrain sculpt and paint). The new field copies the
    /// heights and the holes, so its cost grows with the grid.
    #[cfg(feature = "editor")]
    pub fn holed(&self, patch: &mudwright_terrain::HolePatch) -> Self {
        let Some(old) = self.shape.as_heightfield() else {
            return self.clone();
        };
        let mut field = ParryField::with_flags(old.heights().clone(), old.scale(), old.flags());
        *field.cells_statuses_mut() = old.cells_statuses().clone();
        let (rows, columns) = (old.nrows(), old.ncols());
        for dz in 0..patch.depth {
            for dx in 0..patch.width {
                let (cx, cz) = (patch.x + dx, patch.z + dz);
                let (Some(hole), true) = (
                    patch.get(cx, cz),
                    (cz as usize) < rows && (cx as usize) < columns,
                ) else {
                    continue;
                };
                let status = if hole {
                    HeightFieldCellStatus::CELL_REMOVED
                } else {
                    HeightFieldCellStatus::empty()
                };
                field.set_cell_status(cz as usize, cx as usize, status);
            }
        }
        Self {
            shape: rp::SharedShape::new(field),
            extent: self.extent,
            origin: self.origin,
        }
    }

    /// The rapier shape and the offset that centers it on the part's origin as rapier's are.
    pub(crate) fn to_rapier(&self) -> (rp::SharedShape, Vec3) {
        (self.shape.clone(), self.extent * 0.5)
    }
}

impl PartialEq for TerrainField {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.shape.0, &other.shape.0)
            && self.extent == other.extent
            && self.origin == other.origin
    }
}

impl fmt::Debug for TerrainField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TerrainField")
            .field("extent", &self.extent)
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
