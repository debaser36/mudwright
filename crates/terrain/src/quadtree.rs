//! The quadtree of square blocks that drawing culls and picks levels of detail by, and the
//! height bounds of its nodes, which the cooker stores (ENG-TER, Drawing and level of detail).

use crate::source::BLOCK_CELLS;

/// The cells per side of a block at a level; level 0 is the finest.
pub fn block_cells(level: u32) -> u32 {
    BLOCK_CELLS << level
}

/// The quadtree's coarsest level for a grid of `cells_x` × `cells_z` cells: the coarsest whose
/// blocks fit along the shorter side. A side that isn't a power of two times 32 cells gives
/// several root blocks, and blocks at the grid's far edges may be partly outside it.
pub fn root_level(cells_x: u32, cells_z: u32) -> u32 {
    (cells_x.min(cells_z) / BLOCK_CELLS).max(1).ilog2()
}

/// The node counts along X and Z at each level, from the finest.
fn node_counts(cells_x: u32, cells_z: u32) -> Vec<(u32, u32)> {
    (0..=root_level(cells_x, cells_z))
        .map(|l| {
            (
                cells_x.div_ceil(block_cells(l)),
                cells_z.div_ceil(block_cells(l)),
            )
        })
        .collect()
}

/// The height bounds of every quadtree node: per level from the finest, the lowest and highest
/// stored height among the samples inside the grid that each node covers, its edges included.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Quadtree {
    levels: Vec<Level>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Level {
    nodes: (u32, u32),
    /// Row by row from Z = 0.
    bounds: Vec<[u16; 2]>,
}

impl Quadtree {
    /// The bounds of a `width` × `depth` sample grid whose heights are stored row by row.
    pub fn build(width: u32, depth: u32, heights: &[u16]) -> Self {
        let (cells_x, cells_z) = (width.saturating_sub(1), depth.saturating_sub(1));
        let counts = node_counts(cells_x, cells_z);
        let mut levels: Vec<Level> = Vec::with_capacity(counts.len());
        let (nx, nz) = counts[0];
        let mut finest = vec![[u16::MAX, 0]; nx as usize * nz as usize];
        let w = width as usize;
        // A node covers the samples on its edges too, which it shares with its neighbors.
        let span = |n: u32, cells: u32| {
            (n * BLOCK_CELLS) as usize..=((n + 1) * BLOCK_CELLS).min(cells) as usize
        };
        for z in 0..nz {
            for x in 0..nx {
                let b = &mut finest[(z * nx + x) as usize];
                let xs = span(x, cells_x);
                for sz in span(z, cells_z) {
                    let row = heights.get(sz * w + xs.start()..=sz * w + xs.end());
                    for &h in row.unwrap_or(&[]) {
                        *b = [b[0].min(h), b[1].max(h)];
                    }
                }
            }
        }
        levels.push(Level {
            nodes: (nx, nz),
            bounds: finest,
        });
        for &(nx, nz) in &counts[1..] {
            let finer = &levels[levels.len() - 1];
            let mut bounds = vec![[u16::MAX, 0]; nx as usize * nz as usize];
            for z in 0..finer.nodes.1 {
                for x in 0..finer.nodes.0 {
                    let child = finer.bounds[(z * finer.nodes.0 + x) as usize];
                    let b = &mut bounds[((z / 2) * nx + x / 2) as usize];
                    *b = [b[0].min(child[0]), b[1].max(child[1])];
                }
            }
            levels.push(Level {
                nodes: (nx, nz),
                bounds,
            });
        }
        Self { levels }
    }

    /// The number of levels: the root level plus one.
    pub fn levels(&self) -> u32 {
        self.levels.len() as u32
    }

    /// The node counts along X and Z at a level.
    pub fn nodes(&self, level: u32) -> (u32, u32) {
        self.levels.get(level as usize).map_or((0, 0), |l| l.nodes)
    }

    /// The lowest and highest stored height of a node.
    pub fn bounds(&self, level: u32, nx: u32, nz: u32) -> Option<[u16; 2]> {
        let l = self.levels.get(level as usize)?;
        if nx >= l.nodes.0 || nz >= l.nodes.1 {
            return None;
        }
        l.bounds.get((nz * l.nodes.0 + nx) as usize).copied()
    }

    /// The stored bytes' length for a grid of `cells_x` × `cells_z` cells.
    pub(crate) fn byte_len(cells_x: u32, cells_z: u32) -> usize {
        node_counts(cells_x, cells_z)
            .iter()
            .map(|&(x, z)| x as usize * z as usize * 4)
            .sum()
    }

    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        for b in self.levels.iter().flat_map(|l| &l.bounds) {
            out.extend_from_slice(&b[0].to_le_bytes());
            out.extend_from_slice(&b[1].to_le_bytes());
        }
    }

    /// Reads the bounds of a grid of `cells_x` × `cells_z` cells from exactly
    /// [`Quadtree::byte_len`] bytes.
    pub(crate) fn read(cells_x: u32, cells_z: u32, bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() != Self::byte_len(cells_x, cells_z) {
            return Err("the quadtree bounds have the wrong length".into());
        }
        let mut pairs = bytes.as_chunks::<4>().0.iter().map(|c| {
            [
                u16::from_le_bytes([c[0], c[1]]),
                u16::from_le_bytes([c[2], c[3]]),
            ]
        });
        let mut levels = Vec::new();
        for (nx, nz) in node_counts(cells_x, cells_z) {
            let bounds: Vec<[u16; 2]> = pairs.by_ref().take((nx * nz) as usize).collect();
            if bounds.iter().any(|b| b[0] > b[1]) {
                return Err("a quadtree node's lowest height is above its highest".into());
            }
            levels.push(Level {
                nodes: (nx, nz),
                bounds,
            });
        }
        Ok(Self { levels })
    }
}
