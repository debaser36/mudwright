// Terrain (ENG-TER, Drawing and level of detail, Holes, Material layers): the cooked height
// grid and weight points as the GPU holds them, the position the vertex shader gives each
// vertex of the shared block mesh, step for step as mudwright_terrain::Lod::vertex computes it,
// and the layers blended at a point of the ground (crate::terrain).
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
    // x: 1 when the terrain has hole cells; y: the view opaque shading shows, 0 for the lit
    // surface and 1 for the shading path; z, w: the weight points along X and Z.
    flags: vec4<u32>,
    // The levels' ranges in meters, four per vector: the main view's in the first two, the
    // shadow cascades' in the last two.
    ranges: array<vec4<f32>, 4>,
    // x: the far shading distance in meters; y: the distance before it over which layer
    // shading blends into the color map's; z: the cells per weight point.
    shading: vec4<f32>,
    // Layer n's tiling size in meters, four layers per vector.
    tiling: array<vec4<f32>, 4>,
}

@group(2) @binding(0) var<uniform> terrain: TerrainGrid;
// One stored height per sample.
@group(2) @binding(1) var heights: texture_2d<u32>;
// One bit per cell, 32 cells along X per texel, the lowest bit first.
@group(2) @binding(2) var holes: texture_2d<u32>;
// The blocks drawn this frame: the level, the first cell along X and Z, and the view, 0 for
// the main view and 1 + n for shadow cascade n.
@group(2) @binding(3) var<storage, read> blocks: array<vec4<u32>>;
// Each weight point's four 4-bit layer indices, strongest first, in the low 16 bits, then its
// first and second 8-bit weights.
@group(2) @binding(4) var weights: texture_2d<u32>;
// Each weight point's third weight; the fourth is the rest to 255.
@group(2) @binding(5) var third_weights: texture_2d<u32>;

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

// Up to four layers and their weights, which sum to 1; a slot of weight 0 is unused.
struct LayerBlend {
    layers: vec4<u32>,
    weights: vec4<f32>,
}

// The four layers of weight point p and their weights.
fn weight_point(p: vec2<u32>) -> LayerBlend {
    let a = textureLoad(weights, p, 0).r;
    let w0 = (a >> 16u) & 255u;
    let w1 = a >> 24u;
    let w2 = textureLoad(third_weights, p, 0).r;
    let w3 = 255u - min(w0 + w1 + w2, 255u);
    var out: LayerBlend;
    out.layers = vec4<u32>(a & 15u, (a >> 4u) & 15u, (a >> 8u) & 15u, (a >> 12u) & 15u);
    out.weights = vec4<f32>(vec4<u32>(w0, w1, w2, w3)) / 255.0;
    return out;
}

// The layers blended at grid position g, in cells: the layers of the four weight points around
// it, each weighted by its point's bilinear share, the four strongest kept and renormalized.
// Between equal weights, the lower layer index wins.
fn layer_blend(g: vec2<f32>) -> LayerBlend {
    let last = terrain.flags.zw - 1u;
    let p = clamp(g / terrain.shading.z, vec2<f32>(0.0), vec2<f32>(last));
    let p0 = min(vec2<u32>(p), last);
    let p1 = min(p0 + 1u, last);
    let f = p - vec2<f32>(p0);
    var ids: array<u32, 16>;
    var sums: array<f32, 16>;
    var count = 0u;
    for (var corner = 0u; corner < 4u; corner++) {
        let dx = corner & 1u;
        let dz = corner >> 1u;
        let share = select(1.0 - f.x, f.x, dx == 1u) * select(1.0 - f.y, f.y, dz == 1u);
        if share <= 0.0 {
            continue;
        }
        let point = weight_point(vec2<u32>(select(p0.x, p1.x, dx == 1u), select(p0.y, p1.y, dz == 1u)));
        for (var k = 0u; k < 4u; k++) {
            let w = share * point.weights[k];
            if w <= 0.0 {
                continue;
            }
            let layer = point.layers[k];
            var found = false;
            for (var n = 0u; n < count; n++) {
                if ids[n] == layer {
                    sums[n] += w;
                    found = true;
                    break;
                }
            }
            if !found {
                ids[count] = layer;
                sums[count] = w;
                count++;
            }
        }
    }
    var out: LayerBlend;
    var total = 0.0;
    for (var slot = 0u; slot < 4u; slot++) {
        var best = 16u;
        for (var n = 0u; n < count; n++) {
            if sums[n] <= 0.0 {
                continue;
            }
            if best == 16u || sums[n] > sums[best] || (sums[n] == sums[best] && ids[n] < ids[best]) {
                best = n;
            }
        }
        if best == 16u {
            break;
        }
        out.layers[slot] = ids[best];
        out.weights[slot] = sums[best];
        total += sums[best];
        sums[best] = 0.0;
    }
    if total > 0.0 {
        out.weights /= total;
    } else {
        out.layers = vec4<u32>(0u);
        out.weights = vec4<f32>(1.0, 0.0, 0.0, 0.0);
    }
    return out;
}
