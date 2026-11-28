// Terrain (ENG-TER, Drawing and level of detail, Holes): the cooked height grid as the GPU
// holds it, and the position the vertex shader gives each vertex of the shared block mesh,
// step for step as mudwright_terrain::Lod::vertex computes it (crate::terrain).
// terrain_draw.wgsl or terrain_shadow.wgsl follows this file.

struct TerrainGrid {
    // xy: the region-space X and Z of sample (0, 0); z: the spacing in meters; w: the height
    // of stored value 0.
    grid: vec4<f32>,
    // xyz: the camera's position, by whose distance vertices blend; w: meters per stored unit.
    camera: vec4<f32>,
    // x: the root level; y: the terrain's draw in the opaque draw buffer; z, w: the cells
    // along X and Z.
    info: vec4<u32>,
    // x: 1 when the terrain has hole cells.
    flags: vec4<u32>,
    // The levels' ranges in meters, four per vector: the main view's in the first two, the
    // shadow cascades' in the last two.
    ranges: array<vec4<f32>, 4>,
}

@group(2) @binding(0) var<uniform> terrain: TerrainGrid;
// One stored height per sample.
@group(2) @binding(1) var heights: texture_2d<u32>;
// One bit per cell, 32 cells along X per texel, the lowest bit first.
@group(2) @binding(2) var holes: texture_2d<u32>;
// The blocks drawn this frame: the level, the first cell along X and Z, and the view, 0 for
// the main view and 1 + n for shadow cascade n.
@group(2) @binding(3) var<storage, read> blocks: array<vec4<u32>>;

const TERRAIN_QUADS: u32 = 32u;
const BLEND_FRACTION: f32 = 0.3;

fn sample_height(sx: u32, sz: u32) -> f32 {
    let raw = textureLoad(heights, vec2<u32>(sx, sz), 0).r;
    return terrain.grid.w + f32(raw) * terrain.camera.w;
}

// The ground's height at grid position g, in cells: on the cell's two triangles, split along
// the diagonal from its corner at the highest X and lowest Z to its corner at the lowest X and
// highest Z, as physics splits it; beyond the grid, the height at its nearest edge.
fn ground_height(g: vec2<f32>) -> f32 {
    let cells = terrain.info.zw;
    let p = clamp(g, vec2<f32>(0.0), vec2<f32>(cells));
    let s = min(vec2<u32>(p), cells - 1u);
    let f = p - vec2<f32>(s);
    if f.x + f.y <= 1.0 {
        let h = sample_height(s.x, s.y);
        return h + f.x * (sample_height(s.x + 1u, s.y) - h) + f.y * (sample_height(s.x, s.y + 1u) - h);
    }
    let h = sample_height(s.x + 1u, s.y + 1u);
    return h + (1.0 - f.x) * (sample_height(s.x, s.y + 1u) - h)
        + (1.0 - f.y) * (sample_height(s.x + 1u, s.y) - h);
}

// The region-space point on the ground at grid position g.
fn ground(g: vec2<f32>) -> vec3<f32> {
    let xz = terrain.grid.xy + g * terrain.grid.z;
    return vec3<f32>(xz.x, ground_height(g), xz.y);
}

// The ground's normal at grid position g, from the heights a cell to each side.
fn ground_normal(g: vec2<f32>) -> vec3<f32> {
    let dx = ground_height(g + vec2<f32>(1.0, 0.0)) - ground_height(g - vec2<f32>(1.0, 0.0));
    let dz = ground_height(g + vec2<f32>(0.0, 1.0)) - ground_height(g - vec2<f32>(0.0, 1.0));
    return normalize(vec3<f32>(-dx, 2.0 * terrain.grid.z, -dz));
}

// How far a vertex `distance` meters from the camera has blended from a level of range
// `range` toward the next coarser level's grid (Lod::blend).
fn blend(range: f32, distance: f32) -> f32 {
    if range <= 0.0 {
        return 1.0;
    }
    return clamp((distance - (1.0 - BLEND_FRACTION) * range) / (BLEND_FRACTION * range), 0.0, 1.0);
}

// The grid position of vertex `index` of block `b`'s mesh, blended level by level toward each
// coarser level's grid by its distance from the camera (Lod::vertex).
fn block_point(b: vec4<u32>, index: u32) -> vec2<f32> {
    let i = index % (TERRAIN_QUADS + 1u);
    let j = index / (TERRAIN_QUADS + 1u);
    let step = 1u << b.x;
    var p = vec2<f32>(f32(b.y + i * step), f32(b.z + j * step));
    let views = select(0u, 2u, b.w > 0u);
    for (var level = b.x; level < terrain.info.x; level++) {
        let range = terrain.ranges[views + level / 4u][level % 4u];
        let k = blend(range, length(ground(p) - terrain.camera.xyz));
        if k == 0.0 {
            break;
        }
        // Odd vertices of the level's grid slide toward their even neighbor below them, which
        // is a vertex of the next level's grid; even ones stay.
        let two = f32(2u << level);
        p = p - fract(p / two) * two * k;
    }
    return p;
}

// Whether the ground at region-space (x, z) is drawn: inside the grid and not in a hole cell.
fn drawn_at(xz: vec2<f32>) -> bool {
    let g = (xz - terrain.grid.xy) / terrain.grid.z;
    if any(g < vec2<f32>(0.0)) || any(g >= vec2<f32>(terrain.info.zw)) {
        return false;
    }
    if terrain.flags.x == 0u {
        return true;
    }
    let c = vec2<u32>(g);
    let bits = textureLoad(holes, vec2<u32>(c.x / 32u, c.y), 0).r;
    return ((bits >> (c.x % 32u)) & 1u) == 0u;
}
