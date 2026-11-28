// Ground cover's scatter (ENG-TER, Ground cover), step for step as mudwright_terrain::cover
// scatters on the CPU: each kind's candidate in each cell of its grid around the camera, kept
// where it grows and within the frame's cover distance, binned by its key; then the cap's
// effective distance from the bins; then the instances below it, kind by kind
// (crate::terrain::cover). terrain.wgsl comes before this file, and the constants COVER_BINS
// and THIN_FRACTION before both.

struct CoverParams {
    // x: the frame's cover distance in meters; y: bins per meter of key; z: one over the grid's
    // spacing.
    frame: vec4<f32>,
    // x: the kinds; y: the most instances.
    info: vec4<u32>,
    // Kind k's candidate cell side in meters, smallest and largest scale, and minimum weight.
    kinds: array<vec4<f32>, 64>,
    // Kind k's layer, four kinds per vector.
    layers: array<vec4<u32>, 16>,
}

// One instance: xyz its region-space position, w its scale; then its kind, its cell along X
// and Z, and its rotation about +Y in radians, as float bits.
struct CoverInstance {
    place: vec4<f32>,
    info: vec4<u32>,
}

@group(3) @binding(0) var<uniform> cover: CoverParams;
// Each kind's candidates by bin of key, COVER_BINS per kind.
@group(3) @binding(1) var<storage, read_write> histogram: array<atomic<u32>>;
// The bins kept, the instances, and the effective cover distance as float bits; then per kind
// its first instance, its instances, and the instances written so far.
@group(3) @binding(2) var<storage, read_write> state: array<atomic<u32>>;
@group(3) @binding(3) var<storage, read_write> instances: array<CoverInstance>;

const TAU: f32 = 6.2831853;

fn pcg(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let word = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (word >> 22u) ^ word;
}

fn unit(h: u32) -> f32 {
    return f32(h >> 8u) * (1.0 / 16777216.0);
}

// The first cell and the cells of a kind of cell side `cell` that can lie within `distance` of
// the camera at grid-local `camera`, along an axis of `extent` meters.
fn cell_window(camera: f32, distance: f32, cell: f32, extent: f32) -> vec2<u32> {
    let first = max(floor((camera - distance) / cell) - 1.0, 0.0);
    let last = min(floor((camera + distance) / cell) + 1.0, floor(extent / cell));
    if last < first {
        return vec2<u32>(0u);
    }
    return vec2<u32>(u32(first), u32(last) - u32(first) + 1u);
}

// Layer `layer`'s weight at grid position g, as shading blends the layers.
fn cover_weight(g: vec2<f32>, layer: u32) -> f32 {
    let b = layer_blend(g);
    for (var slot = 0u; slot < 4u; slot++) {
        if b.layers[slot] == layer && b.weights[slot] > 0.0 {
            return b.weights[slot];
        }
    }
    return 0.0;
}

struct Grown {
    bin: u32,
    instance: CoverInstance,
}

// The candidate of thread `id` (cell offsets along X and Z, kind) and its bin, or COVER_BINS
// for one that doesn't grow this frame.
fn grow(id: vec3<u32>) -> Grown {
    var out: Grown;
    out.bin = COVER_BINS;
    let k = id.z;
    if k >= cover.info.x {
        return out;
    }
    let kind = cover.kinds[k];
    let cell = kind.x;
    let distance = cover.frame.x;
    let camera = terrain.camera.xyz;
    let local_camera = camera.xz - terrain.grid.xy;
    let cells = terrain.info.zw;
    let extent = vec2<f32>(cells) * terrain.grid.z;
    let wx = cell_window(local_camera.x, distance, cell, extent.x);
    let wz = cell_window(local_camera.y, distance, cell, extent.y);
    if id.x >= wx.y || id.y >= wz.y {
        return out;
    }
    let i = wx.x + id.x;
    let j = wz.x + id.y;
    let h0 = pcg(k ^ pcg(i ^ pcg(j)));
    let h1 = pcg(h0);
    let h2 = pcg(h1);
    let h3 = pcg(h2);
    let h4 = pcg(h3);
    let local = vec2<f32>((f32(i) + unit(h0)) * cell, (f32(j) + unit(h1)) * cell);
    let g = local * cover.frame.z;
    if g.x >= f32(cells.x) || g.y >= f32(cells.y) {
        return out;
    }
    if terrain.flags.x != 0u {
        let c = vec2<u32>(g);
        let bits = textureLoad(holes, vec2<u32>(c.x / 32u, c.y), 0).r;
        if ((bits >> (c.x % 32u)) & 1u) != 0u {
            return out;
        }
    }
    // Beyond the distance along the ground, the key is too.
    if length(local - local_camera) >= distance {
        return out;
    }
    let weight = cover_weight(g, cover.layers[k / 4u][k % 4u]);
    if weight <= 0.0 || weight < kind.w {
        return out;
    }
    let p = vec3<f32>(terrain.grid.x + local.x, ground_height(g), terrain.grid.y + local.y);
    let key = length(p - camera) / (1.0 - THIN_FRACTION * unit(h2));
    if key >= distance {
        return out;
    }
    out.bin = min(u32(key * cover.frame.y), COVER_BINS);
    out.instance.place = vec4<f32>(p, kind.y + (kind.z - kind.y) * unit(h3));
    out.instance.info = vec4<u32>(k, i, j, bitcast<u32>(TAU * unit(h4)));
    return out;
}

@compute @workgroup_size(8, 8, 1)
fn cover_count(@builtin(global_invocation_id) id: vec3<u32>) {
    let c = grow(id);
    if c.bin < COVER_BINS {
        atomicAdd(&histogram[id.z * COVER_BINS + c.bin], 1u);
    }
}

var<workgroup> totals: array<u32, COVER_BINS>;
var<workgroup> counts: array<u32, 64>;
var<workgroup> kept: u32;

// One workgroup of COVER_BINS threads: the bins that keep the count within the cap, and each
// kind's instances and first instance.
@compute @workgroup_size(COVER_BINS, 1, 1)
fn cover_resolve(@builtin(local_invocation_index) t: u32) {
    let kinds = cover.info.x;
    var sum = 0u;
    for (var k = 0u; k < kinds; k++) {
        sum += atomicLoad(&histogram[k * COVER_BINS + t]);
    }
    totals[t] = sum;
    workgroupBarrier();
    if t == 0u {
        var running = 0u;
        var bins = COVER_BINS;
        for (var b = 0u; b < COVER_BINS; b++) {
            if running + totals[b] > cover.info.y {
                bins = b;
                break;
            }
            running += totals[b];
        }
        kept = bins;
        atomicStore(&state[0], bins);
        atomicStore(&state[1], running);
        let distance = cover.frame.x * f32(bins) / f32(COVER_BINS);
        atomicStore(&state[2], bitcast<u32>(distance));
    }
    workgroupBarrier();
    let bins = workgroupUniformLoad(&kept);
    if t < kinds {
        var count = 0u;
        for (var b = 0u; b < bins; b++) {
            count += atomicLoad(&histogram[t * COVER_BINS + b]);
        }
        counts[t] = count;
        atomicStore(&state[5u + 3u * t], count);
        atomicStore(&state[6u + 3u * t], 0u);
    }
    workgroupBarrier();
    if t == 0u {
        var first = 0u;
        for (var k = 0u; k < kinds; k++) {
            atomicStore(&state[4u + 3u * k], first);
            first += counts[k];
        }
    }
}

@compute @workgroup_size(8, 8, 1)
fn cover_emit(@builtin(global_invocation_id) id: vec3<u32>) {
    let c = grow(id);
    if c.bin >= atomicLoad(&state[0]) {
        return;
    }
    let k = id.z;
    let slot = atomicAdd(&state[6u + 3u * k], 1u);
    if slot >= atomicLoad(&state[5u + 3u * k]) {
        return;
    }
    instances[atomicLoad(&state[4u + 3u * k]) + slot] = c.instance;
}
