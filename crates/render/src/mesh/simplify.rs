//! Generated levels of detail (ENG-REN, Culling and level of detail): the cooker simplifies a
//! mesh whose source has no levels of its own with meshoptimizer's simplifier, through
//! meshopt-pure, its pure-Rust port.
//!
//! Simplification only collapses edges onto existing vertices, so every vertex of a generated
//! level is a vertex of the finest level, with its normal, texture coordinates, and bone
//! influences. Vertices at one position collapse together, so a level keeps the finest level's
//! seams closed and a skinned level deforms without detached vertices (ENG-REN-013).

use std::collections::HashMap;

use meshoptimizer as mo;

use super::{Level, MeshData, Vertex};

/// A mesh with fewer triangles than this gets no generated levels.
pub const MIN_SOURCE_TRIANGLES: usize = 500;
/// Generation stops at a level that would have fewer triangles than this.
pub const MIN_LEVEL_TRIANGLES: usize = 100;
/// The share of the finest level's triangles each generated level keeps.
pub const LEVEL_SHARES: [f64; 3] = [0.5, 0.25, 0.125];
/// A level that keeps more than this share of the previous level's triangles is dropped,
/// with the coarser ones, since the simplifier couldn't reach its target.
pub const MAX_LEVEL_STEP: f64 = 0.55;

/// The weight of normals against positions in the simplifier's error metric.
const NORMAL_WEIGHT: f32 = 0.5;
/// The error the simplifier may reach, relative to the mesh's extents: high enough that the
/// triangle count decides.
const TARGET_ERROR: f32 = 1.0;

/// Adds generated levels to every primitive of a mesh whose primitives all have one level and
/// that has at least [`MIN_SOURCE_TRIANGLES`]; every primitive gets the same number of levels.
/// A level the simplifier can't bring within [`MAX_LEVEL_STEP`] ends generation with a warning.
pub(super) fn generate_levels(mesh: &mut MeshData, warnings: &mut Vec<String>) {
    if mesh.primitives.iter().any(|p| p.levels.len() != 1) {
        return;
    }
    let finest: Vec<Level> = mesh.primitives.iter().map(|p| weld(&p.levels[0])).collect();
    let total: usize = finest.iter().map(Level::triangles).sum();
    if total < MIN_SOURCE_TRIANGLES {
        return;
    }
    // Primitives of one node share borders where their materials meet; those stay locked
    // while that still reaches the target, so the parts don't open gaps between them.
    let shares_node = |i: usize| {
        let node = mesh.primitives[i].node;
        mesh.primitives
            .iter()
            .enumerate()
            .any(|(k, p)| k != i && p.node == node)
    };
    let lock: Vec<bool> = (0..finest.len()).map(shares_node).collect();
    let mut previous = total;
    for share in LEVEL_SHARES {
        let wanted = (total as f64 * share).round() as usize;
        if wanted < MIN_LEVEL_TRIANGLES {
            break;
        }
        let levels: Vec<Level> = finest
            .iter()
            .zip(&lock)
            .map(|(level, &lock)| {
                let target = (level.triangles() as f64 * share).round() as usize;
                simplify(level, target, lock)
            })
            .collect();
        let got: usize = levels.iter().map(Level::triangles).sum();
        if got as f64 > previous as f64 * MAX_LEVEL_STEP {
            warnings.push(format!(
                "generated levels of detail stop after {}: simplifying to {wanted} triangles \
                 kept {got}",
                mesh.primitives[0].levels.len() - 1
            ));
            break;
        }
        for (p, level) in mesh.primitives.iter_mut().zip(levels) {
            p.levels.push(level);
        }
        previous = got;
    }
}

/// One vertex per distinct vertex, so that only real seams count as seams.
fn weld(level: &Level) -> Level {
    let mut map: HashMap<[u32; 16], u32> = HashMap::new();
    let mut out = Level::default();
    let mut remap = Vec::with_capacity(level.vertices.len());
    for v in &level.vertices {
        let next = u32::try_from(out.vertices.len()).unwrap_or(u32::MAX);
        let at = *map.entry(key(v)).or_insert_with(|| {
            out.vertices.push(*v);
            next
        });
        remap.push(at);
    }
    out.indices = level
        .indices
        .iter()
        .filter_map(|&i| remap.get(i as usize).copied())
        .collect();
    out
}

/// A vertex's bits, for welding.
fn key(v: &Vertex) -> [u32; 16] {
    let mut k = [0; 16];
    let floats = v
        .position
        .to_array()
        .into_iter()
        .chain(v.normal.to_array())
        .chain(v.uv.to_array())
        .chain(v.weights);
    for (slot, x) in k.iter_mut().zip(floats) {
        // -0.0 and 0.0 are the same vertex.
        *slot = (x + 0.0).to_bits();
    }
    for (slot, j) in k[12..16].iter_mut().zip(v.joints) {
        *slot = u32::from(j);
    }
    k
}

/// A level simplified toward `target` triangles; one that can't reach it keeps what the
/// simplifier reached, which [`generate_levels`] then judges.
fn simplify(level: &Level, target: usize, lock_border: bool) -> Level {
    let reached = |indices: &[u32]| indices.len() / 3 <= target + target / 10;
    let positions: Vec<f32> = level
        .vertices
        .iter()
        .flat_map(|v| v.position.to_array())
        .collect();
    let normals: Vec<f32> = level
        .vertices
        .iter()
        .flat_map(|v| v.normal.to_array())
        .collect();
    let count = level.vertices.len();
    let target_indices = target.max(1) * 3;
    let attempt = |options: u32| {
        let mut out = vec![0u32; level.indices.len()];
        let n = mo::simplify_with_attributes(
            &mut out,
            &level.indices,
            level.indices.len(),
            &positions,
            count,
            12,
            &normals,
            12,
            &[NORMAL_WEIGHT; 3],
            3,
            None,
            target_indices,
            TARGET_ERROR,
            options,
            None,
        );
        out.truncate(n.unwrap_or(level.indices.len()));
        out
    };
    let mut indices = if lock_border {
        attempt(mo::SIMPLIFY_LOCK_BORDER)
    } else {
        level.indices.clone()
    };
    if !reached(&indices) {
        indices = attempt(0);
    }
    if !reached(&indices) {
        // The sloppy simplifier ignores topology, so it reaches nearly any target, still
        // using only existing vertices.
        let mut out = vec![0u32; level.indices.len()];
        let n = mo::simplify_sloppy(
            &mut out,
            &level.indices,
            level.indices.len(),
            &positions,
            count,
            12,
            None,
            target_indices,
            TARGET_ERROR,
            None,
        );
        if let Ok(n) = n
            && n < indices.len()
        {
            out.truncate(n);
            indices = out;
        }
    }
    compact(level, &indices)
}

/// The level of the vertices `indices` uses, in first-use order.
fn compact(level: &Level, indices: &[u32]) -> Level {
    let mut remap = vec![u32::MAX; level.vertices.len()];
    let mut out = Level::default();
    for &i in indices {
        let Some(slot) = remap.get_mut(i as usize) else {
            continue;
        };
        if *slot == u32::MAX {
            *slot = u32::try_from(out.vertices.len()).unwrap_or(u32::MAX);
            out.vertices.push(level.vertices[i as usize]);
        }
        out.indices.push(*slot);
    }
    out
}
