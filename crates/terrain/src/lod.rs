//! Levels of detail (ENG-TER, Drawing and level of detail): the CDLOD block selection that the
//! CPU runs for each pass of each frame, and the position that the vertex shader gives each
//! vertex of the shared block mesh, which render's shader follows step for step.
//!
//! A vertex of a block at level L blends toward level L + 1's grid over the last 30 % of level
//! L's range, then on toward level L + 2's over the last 30 % of level L + 1's, and so on. The
//! drawn ground at a point therefore depends only on the point and the camera, never on the
//! level of the block that draws it: a block drawn where a coarser level would do is fully
//! blended into that level's shape, so blocks of different levels meet without cracks and a
//! block that splits or merges doesn't move the ground.

use mudwright_core::math::{Vec3, Vec4};

use crate::cooked::Terrain;
use crate::quadtree::{block_cells, root_level};
use crate::source::BLOCK_CELLS;

#[cfg(test)]
mod tests;

/// The quads per side of the mesh that every block is drawn with.
pub const MESH_QUADS: u32 = BLOCK_CELLS;
/// The finest drawn level's range, in cells; each coarser level's is twice the previous one's.
pub const FINEST_RANGE_CELLS: f32 = 64.0;
/// The last part of each level's range, over which vertices blend toward the next level.
pub const BLEND_FRACTION: f32 = 0.3;
/// How far, in meters, a block must lie beyond the next finer level's range to be drawn at its
/// own level, so that rounding never leaves a vertex on its edge short of the full blend that
/// a finer neighbor's vertex there reaches.
const SPLIT_MARGIN: f32 = 0.01;

/// The shared mesh's triangles, counterclockwise seen from above: vertex (i, j), with i along
/// X and j along Z, both from 0 to 32, is vertex j × 33 + i. Each quad is split along the
/// diagonal that physics splits a cell along (ENG-TER, Collision).
pub fn mesh_indices() -> Vec<u32> {
    let row = MESH_QUADS + 1;
    let mut out = Vec::with_capacity((MESH_QUADS * MESH_QUADS * 6) as usize);
    for j in 0..MESH_QUADS {
        for i in 0..MESH_QUADS {
            let v = |di: u32, dj: u32| (j + dj) * row + i + di;
            // The diagonal joins the corner at the highest X and lowest Z, (i + 1, j), to the
            // one at the lowest X and highest Z, (i, j + 1).
            out.extend([v(0, 0), v(0, 1), v(1, 0), v(1, 0), v(0, 1), v(1, 1)]);
        }
    }
    out
}

/// What one pass draws terrain for.
#[derive(Debug, Clone, Copy)]
pub struct LodView<'a> {
    /// The camera's region-space position, by whose distance levels are picked.
    pub camera: Vec3,
    /// The culling volume's planes, the view frustum's or a shadow cascade's: a point p is
    /// inside when `plane.xyz · p + plane.w >= 0` for every plane. Empty culls nothing.
    pub planes: &'a [Vec4],
    /// The region's view distance in meters.
    pub view_distance: f32,
    /// The finest level drawn: 0 for the main view, 1 for shadow cascades, which draw terrain
    /// one level coarser.
    pub finest_level: u32,
}

/// One block to draw: its level and its first cell along X and Z.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Block {
    /// The level of detail, 0 the finest.
    pub level: u32,
    /// The first cell along X.
    pub x: u32,
    /// The first cell along Z.
    pub z: u32,
}

impl Block {
    /// The cells between neighboring vertices of the block's mesh.
    pub fn step(self) -> u32 {
        1 << self.level
    }

    /// The cells per side.
    pub fn cells(self) -> u32 {
        block_cells(self.level)
    }
}

/// The levels' ranges for one pass over one terrain.
#[derive(Debug, Clone, PartialEq)]
pub struct Lod {
    finest: u32,
    root: u32,
    /// In meters, by level; zero below the finest level and infinite at the root.
    ranges: Vec<f32>,
}

impl Lod {
    /// The ranges over `terrain` for a pass whose finest level is `finest_level`.
    pub fn new(terrain: &Terrain, finest_level: u32) -> Self {
        let root = root_level(terrain.cells_x(), terrain.cells_z());
        let finest = finest_level.min(root);
        let ranges = (0..=root)
            .map(|level| match level {
                l if l == root => f32::INFINITY,
                l if l < finest => 0.0,
                l => FINEST_RANGE_CELLS * terrain.spacing * (1u32 << (l - finest)) as f32,
            })
            .collect();
        Self {
            finest,
            root,
            ranges,
        }
    }

    /// The finest level drawn.
    pub fn finest(&self) -> u32 {
        self.finest
    }

    /// The coarsest level, which is drawn at any distance and never blends.
    pub fn root(&self) -> u32 {
        self.root
    }

    /// The distance in meters within which a level is drawn.
    pub fn range(&self, level: u32) -> f32 {
        self.ranges
            .get(level as usize)
            .copied()
            .unwrap_or(f32::INFINITY)
    }

    /// How far a vertex `distance` meters from the camera has blended from `level`'s grid
    /// toward the next coarser level's: 0 within the first 70 % of the level's range, 1 at
    /// its end and beyond.
    pub fn blend(&self, level: u32, distance: f32) -> f32 {
        let range = self.range(level);
        if !range.is_finite() {
            return 0.0;
        }
        if range <= 0.0 {
            return 1.0;
        }
        ((distance - (1.0 - BLEND_FRACTION) * range) / (BLEND_FRACTION * range)).clamp(0.0, 1.0)
    }

    /// The blocks a pass draws: the quadtree's nodes, split while a node lies within the next
    /// finer level's range, without the nodes wholly outside the culling volume or wholly
    /// beyond the view distance (ENG-TER-011). `out` is cleared first.
    pub fn select(&self, terrain: &Terrain, view: &LodView<'_>, out: &mut Vec<Block>) {
        out.clear();
        let (nx, nz) = terrain.quadtree.nodes(self.root);
        for z in 0..nz {
            for x in 0..nx {
                self.visit(terrain, view, self.root, x, z, out);
            }
        }
    }

    fn visit(
        &self,
        terrain: &Terrain,
        view: &LodView<'_>,
        level: u32,
        nx: u32,
        nz: u32,
        out: &mut Vec<Block>,
    ) {
        let Some([lo, hi]) = terrain.quadtree.bounds(level, nx, nz) else {
            return;
        };
        let cells = block_cells(level);
        let (x0, z0) = (nx * cells, nz * cells);
        let corner = |x: u32, z: u32, y: f32| {
            let [px, pz] = terrain.sample_position(x, z);
            Vec3::new(px, y, pz)
        };
        let min = corner(x0, z0, terrain.height_of(lo));
        let hi = terrain.height_of(hi);
        // The part inside the grid is all that is drawn; the whole node bounds every vertex of
        // its mesh, those beyond the grid included, which take the heights at its edge.
        let drawn_max = corner(
            (x0 + cells).min(terrain.cells_x()),
            (z0 + cells).min(terrain.cells_z()),
            hi,
        );
        if box_distance(min, drawn_max, view.camera) > view.view_distance
            || !box_inside(min, drawn_max, view.planes)
        {
            return;
        }
        let whole_max = corner(x0 + cells, z0 + cells, hi);
        if level > self.finest
            && box_distance(min, whole_max, view.camera) < self.range(level - 1) + SPLIT_MARGIN
        {
            for (cx, cz) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                self.visit(terrain, view, level - 1, nx * 2 + cx, nz * 2 + cz, out);
            }
            return;
        }
        out.push(Block {
            level,
            x: x0,
            z: z0,
        });
    }

    /// The region-space position that the vertex shader gives vertex (i, j) of a block's mesh,
    /// both from 0 to 32, for a camera at `camera`: its grid position, blended level by level
    /// toward each coarser level's grid by its distance from the camera, on the ground there.
    pub fn vertex(&self, terrain: &Terrain, camera: Vec3, block: Block, i: u32, j: u32) -> Vec3 {
        let step = block.step();
        let mut p = [(block.x + i * step) as f32, (block.z + j * step) as f32];
        for level in block.level..self.root {
            let k = self.blend(level, (ground(terrain, p) - camera).length());
            if k == 0.0 {
                break;
            }
            // Odd vertices of the level's grid slide toward their even neighbor below them,
            // which is a vertex of the next level's grid; even ones stay.
            let two = (2u32 << level) as f32;
            for c in &mut p {
                *c -= (*c / two).fract() * two * k;
            }
        }
        ground(terrain, p)
    }
}

/// The region-space point on the ground at grid position `p`, in cells.
fn ground(terrain: &Terrain, p: [f32; 2]) -> Vec3 {
    Vec3::new(
        terrain.origin[0] + p[0] * terrain.spacing,
        terrain.ground_height(p[0], p[1]),
        terrain.origin[1] + p[1] * terrain.spacing,
    )
}

/// The distance from `p` to the nearest point of the box from `min` to `max`.
fn box_distance(min: Vec3, max: Vec3, p: Vec3) -> f32 {
    (min - p).max(p - max).max(Vec3::ZERO).length()
}

/// Whether some of the box from `min` to `max` may lie inside every plane.
fn box_inside(min: Vec3, max: Vec3, planes: &[Vec4]) -> bool {
    planes.iter().all(|plane| {
        let n = plane.truncate();
        let far = Vec3::select(n.cmpge(Vec3::ZERO), max, min);
        n.dot(far) + plane.w >= 0.0
    })
}
