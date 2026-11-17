// Assigns local lights, decals, and interior volumes to the clusters of the main view
// (ENG-REN, Lighting and Decals). One invocation per cluster. Everything is in view space,
// with the camera looking down -Z. The constants match crate::cluster.

const TILES_X: u32 = 16u;
const TILES_Y: u32 = 9u;
const SLICES: u32 = 24u;
const MAX_LIGHTS: u32 = 64u;
const MAX_DECALS: u32 = 16u;
const MAX_VOLUMES: u32 = 4u;
const DECALS_AT: u32 = 64u;
const VOLUMES_AT: u32 = 80u;
const STRIDE: u32 = 84u;

struct Params {
    tan_x: f32,
    tan_y: f32,
    near: f32,
    far: f32,
    lights: u32,
    decals: u32,
    volumes: u32,
    _pad: u32,
}

struct CullLight {
    // xyz: position, w: range.
    center_range: vec4<f32>,
    // x: intensity in candela.
    intensity: vec4<f32>,
}

struct CullBox {
    min: vec4<f32>,
    max: vec4<f32>,
    center: vec4<f32>,
}

struct Header {
    // Kept lights, decals, volumes.
    counts: vec4<u32>,
    // Left out beyond each cluster limit.
    overflow: vec4<u32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> lights: array<CullLight>;
@group(0) @binding(2) var<storage, read> decals: array<CullBox>;
@group(0) @binding(3) var<storage, read> volumes: array<CullBox>;
@group(0) @binding(4) var<storage, read_write> headers: array<Header>;
@group(0) @binding(5) var<storage, read_write> indices: array<u32>;

fn slice_depth(k: u32) -> f32 {
    return params.near * pow(params.far / params.near, f32(k) / f32(SLICES));
}

fn overlaps(b: CullBox, lo: vec3<f32>, hi: vec3<f32>) -> bool {
    return all(b.min.xyz <= hi) && all(lo <= b.max.xyz);
}

fn distance2(a: vec3<f32>, b: vec3<f32>) -> f32 {
    let d = a - b;
    return dot(d, d);
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let cluster = id.x;
    if cluster >= TILES_X * TILES_Y * SLICES {
        return;
    }
    let i = cluster % TILES_X;
    let j = (cluster / TILES_X) % TILES_Y;
    let k = cluster / (TILES_X * TILES_Y);

    // The tile's edges in normalized device coordinates; tile rows count from the top.
    let x0 = (-1.0 + 2.0 * f32(i) / f32(TILES_X)) * params.tan_x;
    let x1 = (-1.0 + 2.0 * f32(i + 1u) / f32(TILES_X)) * params.tan_x;
    let y1 = (1.0 - 2.0 * f32(j) / f32(TILES_Y)) * params.tan_y;
    let y0 = (1.0 - 2.0 * f32(j + 1u) / f32(TILES_Y)) * params.tan_y;
    let z0 = slice_depth(k);
    let z1 = slice_depth(k + 1u);
    let lo = vec3<f32>(min(min(x0 * z0, x0 * z1), min(x1 * z0, x1 * z1)),
                       min(min(y0 * z0, y0 * z1), min(y1 * z0, y1 * z1)), -z1);
    let hi = vec3<f32>(max(max(x0 * z0, x0 * z1), max(x1 * z0, x1 * z1)),
                       max(max(y0 * z0, y0 * z1), max(y1 * z0, y1 * z1)), -z0);
    let zm = 0.5 * (z0 + z1);
    let center = vec3<f32>(0.5 * (x0 + x1) * zm, 0.5 * (y0 + y1) * zm, -zm);
    let base = cluster * STRIDE;

    // Lights: keep the highest reach at the center; of equal reach, the lower index.
    var light_reach: array<f32, MAX_LIGHTS>;
    var light_index: array<u32, MAX_LIGHTS>;
    var lights_in = 0u;
    var lights_kept = 0u;
    var worst = 0u;
    for (var l = 0u; l < params.lights; l++) {
        let c = lights[l].center_range.xyz;
        let r = lights[l].center_range.w;
        let d = max(max(lo - c, c - hi), vec3<f32>(0.0));
        if dot(d, d) > r * r {
            continue;
        }
        let reach = lights[l].intensity.x / max(distance2(c, center), 0.25);
        lights_in += 1u;
        if lights_kept < MAX_LIGHTS {
            light_reach[lights_kept] = reach;
            light_index[lights_kept] = l;
            lights_kept += 1u;
            if lights_kept < MAX_LIGHTS {
                continue;
            }
        } else {
            if !(reach > light_reach[worst]) {
                continue;
            }
            light_reach[worst] = reach;
            light_index[worst] = l;
        }
        worst = 0u;
        for (var s = 1u; s < MAX_LIGHTS; s++) {
            let a = light_reach[s];
            let w = light_reach[worst];
            if a < w || (a == w && light_index[s] > light_index[worst]) {
                worst = s;
            }
        }
    }
    for (var s = 0u; s < lights_kept; s++) {
        indices[base + s] = light_index[s];
    }

    // Decals: keep the centers nearest the cluster's center; of equal distance, the lower index.
    var decal_dist: array<f32, MAX_DECALS>;
    var decal_index: array<u32, MAX_DECALS>;
    var decals_in = 0u;
    var decals_kept = 0u;
    worst = 0u;
    for (var n = 0u; n < params.decals; n++) {
        let b = decals[n];
        if !overlaps(b, lo, hi) {
            continue;
        }
        let dist = distance2(b.center.xyz, center);
        decals_in += 1u;
        if decals_kept < MAX_DECALS {
            decal_dist[decals_kept] = dist;
            decal_index[decals_kept] = n;
            decals_kept += 1u;
            if decals_kept < MAX_DECALS {
                continue;
            }
        } else {
            if !(dist < decal_dist[worst]) {
                continue;
            }
            decal_dist[worst] = dist;
            decal_index[worst] = n;
        }
        worst = 0u;
        for (var s = 1u; s < MAX_DECALS; s++) {
            let a = decal_dist[s];
            let w = decal_dist[worst];
            if a > w || (a == w && decal_index[s] > decal_index[worst]) {
                worst = s;
            }
        }
    }
    for (var s = 0u; s < decals_kept; s++) {
        indices[base + DECALS_AT + s] = decal_index[s];
    }

    // Interior volumes: as decals.
    var volume_dist: array<f32, MAX_VOLUMES>;
    var volume_index: array<u32, MAX_VOLUMES>;
    var volumes_in = 0u;
    var volumes_kept = 0u;
    worst = 0u;
    for (var n = 0u; n < params.volumes; n++) {
        let b = volumes[n];
        if !overlaps(b, lo, hi) {
            continue;
        }
        let dist = distance2(b.center.xyz, center);
        volumes_in += 1u;
        if volumes_kept < MAX_VOLUMES {
            volume_dist[volumes_kept] = dist;
            volume_index[volumes_kept] = n;
            volumes_kept += 1u;
            if volumes_kept < MAX_VOLUMES {
                continue;
            }
        } else {
            if !(dist < volume_dist[worst]) {
                continue;
            }
            volume_dist[worst] = dist;
            volume_index[worst] = n;
        }
        worst = 0u;
        for (var s = 1u; s < MAX_VOLUMES; s++) {
            let a = volume_dist[s];
            let w = volume_dist[worst];
            if a > w || (a == w && volume_index[s] > volume_index[worst]) {
                worst = s;
            }
        }
    }
    for (var s = 0u; s < volumes_kept; s++) {
        indices[base + VOLUMES_AT + s] = volume_index[s];
    }

    headers[cluster] = Header(
        vec4<u32>(lights_kept, decals_kept, volumes_kept, 0u),
        vec4<u32>(lights_in - lights_kept, decals_in - decals_kept, volumes_in - volumes_kept, 0u),
    );
}
