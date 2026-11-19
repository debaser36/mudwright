// TAA's resolve (ENG-REN, Anti-aliasing): blends the jittered 3D image with the history of
// earlier frames, reprojected by the motion vector of the nearest surface around the pixel, so
// background just uncovered by a moving surface finds its own history. The history is clipped to the colors
// around the pixel, rejected where its depth lies outside the depths around the pixel, so a
// surface that moved away leaves no trail, and weighed down by the reactive mask, this frame's
// and the history's.

// The current frame's weight where nothing lowers the history's.
const BLEND: f32 = 0.1;
// The share by which the history's depth may lie outside the neighborhood's depths.
const DEPTH_TOLERANCE: f32 = 0.1;

struct Params {
    // The exposure multiplier that post-processing applies, so colors are blended as shown.
    exposure: f32,
    // 1 discards the history: the frame starts fresh.
    reset: u32,
    // The camera's near and far planes.
    near: f32,
    far: f32,
}

@group(0) @binding(0) var current: texture_2d<f32>;
// rgb: the resolved HDR color; a: the nearest distance around the pixel from the camera, along
// its view axis.
@group(0) @binding(1) var history: texture_2d<f32>;
@group(0) @binding(2) var motion: texture_2d<f32>;
@group(0) @binding(3) var depth: texture_depth_2d;
@group(0) @binding(4) var reactive: texture_2d<f32>;
@group(0) @binding(5) var history_sampler: sampler;
@group(0) @binding(6) var<uniform> params: Params;
// The reactive mask of the frame the history comes from.
@group(0) @binding(7) var previous_reactive: texture_2d<f32>;

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// Compresses an exposed color into 0–1, so a few bright pixels don't dominate the blend.
fn compress(c: vec3<f32>) -> vec3<f32> {
    let e = max(c, vec3<f32>(0.0)) * params.exposure;
    return e / (1.0 + luma(e));
}

fn expand(c: vec3<f32>) -> vec3<f32> {
    return c / max(1.0 - luma(c), 1e-4) / max(params.exposure, 1e-20);
}

fn to_ycocg(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        dot(c, vec3<f32>(0.25, 0.5, 0.25)),
        dot(c, vec3<f32>(0.5, 0.0, -0.5)),
        dot(c, vec3<f32>(-0.25, 0.5, -0.25)),
    );
}

fn from_ycocg(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(c.x + c.y - c.z, c.x + c.z, c.x - c.y - c.z);
}

// Moves `color` toward the box's center until it lies inside the box.
fn clip_to_box(color: vec3<f32>, low: vec3<f32>, high: vec3<f32>) -> vec3<f32> {
    let center = 0.5 * (low + high);
    let extent = 0.5 * (high - low) + vec3<f32>(1e-5);
    let offset = color - center;
    let units = abs(offset / extent);
    let most = max(units.x, max(units.y, units.z));
    if most > 1.0 {
        return center + offset / most;
    }
    return color;
}

// The distance along the view axis of a reversed depth value.
fn distance_of(d: f32) -> f32 {
    let a = params.near / (params.far - params.near);
    return a * params.far / (d + a);
}

@fragment
fn resolve(in: Fullscreen) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(current));
    let p = vec2<i32>(in.position.xy);
    let here = compress(textureLoad(current, p, 0).rgb);
    let distance = distance_of(textureLoad(depth, p, 0));
    var low = to_ycocg(here);
    var high = low;
    var near = distance;
    var far = distance;
    // The nearest surface around the pixel, by reversed depth: the largest.
    var nearest = p;
    var nearest_depth = textureLoad(depth, p, 0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let q = clamp(p + vec2<i32>(x, y), vec2<i32>(0), size - 1);
            let c = to_ycocg(compress(textureLoad(current, q, 0).rgb));
            low = min(low, c);
            high = max(high, c);
            let raw = textureLoad(depth, q, 0);
            if raw > nearest_depth {
                nearest_depth = raw;
                nearest = q;
            }
            let d = distance_of(raw);
            near = min(near, d);
            far = max(far, d);
        }
    }

    if params.reset != 0u {
        return vec4<f32>(expand(here), near);
    }
    let uv = (vec2<f32>(p) + 0.5) / vec2<f32>(size);
    let previous = uv + textureLoad(motion, nearest, 0).xy;
    // Where a transparent surface or particle is, or was when the history was resolved, the
    // history holds less of what lies there now.
    let was = textureSampleLevel(previous_reactive, history_sampler, previous, 0.0).r;
    var weight = max(BLEND, max(textureLoad(reactive, p, 0).r, was));
    let old = textureSampleLevel(history, history_sampler, previous, 0.0);
    let outside = any(previous < vec2<f32>(0.0)) || any(previous > vec2<f32>(1.0));
    let moved = old.a < near * (1.0 - DEPTH_TOLERANCE) || old.a > far * (1.0 + DEPTH_TOLERANCE);
    if outside || moved {
        weight = 1.0;
    }
    let clipped = from_ycocg(clip_to_box(to_ycocg(compress(old.rgb)), low, high));
    // The nearest distance around the pixel, so an edge's pixels, which hold some of the
    // nearer surface, are rejected once it has moved away.
    return vec4<f32>(expand(mix(clipped, here, weight)), near);
}
