// Screen-space ambient occlusion (ENG-REN, Post-processing), from the prepass's depth and
// view-space normals: each pixel tests points in the hemisphere around its normal against the
// depth buffer, and a depth-aware blur then removes the per-pixel noise.

const SAMPLES: u32 = 16u;
const GOLDEN_ANGLE: f32 = 2.39996323;
const TAU: f32 = 6.28318531;
const BLUR_RADIUS: i32 = 2;

struct Params {
    // x: tan(fov / 2) * aspect, y: tan(fov / 2), z: near / (far - near), w: z * far.
    projection: vec4<f32>,
    // xy: the image size in pixels, z: the radius in meters, w: the depth bias in meters.
    size: vec4<f32>,
}

@group(0) @binding(0) var depth_map: texture_depth_2d;
// The prepass's normals for the occlusion, the raw occlusion for the blur.
@group(0) @binding(1) var input: texture_2d<f32>;
@group(0) @binding(2) var<uniform> params: Params;

// The view-space distance in front of the camera of reversed depth `d`.
fn view_distance(d: f32) -> f32 {
    return params.projection.w / (d + params.projection.z);
}

// The view-space position seen at framebuffer position `pixel` with depth `d`.
fn view_position(pixel: vec2<f32>, d: f32) -> vec3<f32> {
    let t = view_distance(d);
    let ndc = vec2<f32>(pixel.x / params.size.x * 2.0 - 1.0, 1.0 - pixel.y / params.size.y * 2.0);
    return vec3<f32>(ndc * params.projection.xy * t, -t);
}

// Jimenez's interleaved gradient noise, in [0, 1).
fn noise(pixel: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(pixel, vec2<f32>(0.06711056, 0.00583715))));
}

@fragment
fn occlusion(in: Fullscreen) -> @location(0) vec4<f32> {
    let texel = vec2<i32>(in.position.xy);
    let d = textureLoad(depth_map, texel, 0);
    if d <= 0.0 {
        return vec4<f32>(1.0);
    }
    let p = view_position(in.position.xy, d);
    let n = normalize(textureLoad(input, texel, 0).xyz);
    let radius = params.size.z;
    let helper = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(n.x) > 0.9);
    let t = normalize(cross(helper, n));
    let b = cross(n, t);
    let turn = noise(in.position.xy) * TAU;
    var occluded = 0.0;
    var tested = 0.0;
    for (var i = 0u; i < SAMPLES; i++) {
        // A cosine-weighted direction, its length growing toward the hemisphere's edge.
        let u = (f32(i) + 0.5) / f32(SAMPLES);
        let phi = f32(i) * GOLDEN_ANGLE + turn;
        let r = sqrt(u);
        let scale = mix(0.1, 1.0, u * u);
        let dir = t * (r * cos(phi)) + b * (r * sin(phi)) + n * sqrt(1.0 - u);
        let s = p + dir * (radius * scale);
        let ndc = s.xy / (-s.z * params.projection.xy);
        let at = vec2<f32>(ndc.x + 1.0, 1.0 - ndc.y) * 0.5 * params.size.xy;
        if any(at < vec2<f32>(0.0)) || any(at >= params.size.xy) || s.z >= 0.0 {
            continue;
        }
        tested += 1.0;
        let sd = textureLoad(depth_map, vec2<i32>(at), 0);
        if sd <= 0.0 {
            continue;
        }
        let surface = -view_distance(sd);
        // Occluders farther than the radius in depth don't count, so silhouettes don't darken
        // what lies far behind them.
        let near = smoothstep(0.0, 1.0, radius / max(abs(p.z - surface), 1e-4));
        occluded += select(0.0, near, surface >= s.z + params.size.w);
    }
    let ao = 1.0 - occluded / max(tested, 1.0);
    return vec4<f32>(ao, ao, ao, 1.0);
}

@fragment
fn blur(in: Fullscreen) -> @location(0) vec4<f32> {
    let texel = vec2<i32>(in.position.xy);
    let d = textureLoad(depth_map, texel, 0);
    if d <= 0.0 {
        return vec4<f32>(1.0);
    }
    let center = view_distance(d);
    let size = vec2<i32>(params.size.xy);
    var sum = 0.0;
    var weight = 0.0;
    for (var y = -BLUR_RADIUS; y <= BLUR_RADIUS; y++) {
        for (var x = -BLUR_RADIUS; x <= BLUR_RADIUS; x++) {
            let at = clamp(texel + vec2<i32>(x, y), vec2<i32>(0), size - 1);
            let sd = textureLoad(depth_map, at, 0);
            let distance = select(1e9, view_distance(sd), sd > 0.0);
            // Neighbors across a depth edge belong to another surface.
            let w = max(1.0 - abs(distance - center) / (0.05 * center), 0.0);
            sum += textureLoad(input, at, 0).r * w;
            weight += w;
        }
    }
    let ao = select(1.0, sum / weight, weight > 0.0);
    return vec4<f32>(ao, ao, ao, 1.0);
}
