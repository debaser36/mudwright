// Bloom (ENG-REN, Post-processing): the HDR image is filtered down a chain of half-size
// levels, then back up, each level adding its upsampled coarser neighbor, so bright sources
// spread a wide, soft glow. The filters follow Jimenez's "Next Generation Post Processing in
// Call of Duty: Advanced Warfare" (2014): 13 taps down, a 3×3 tent up.

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var bloom_sampler: sampler;

fn tap(uv: vec2<f32>, offset: vec2<f32>) -> vec3<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(source));
    // Negative or non-finite input would spread over the whole chain.
    let c = textureSampleLevel(source, bloom_sampler, uv + offset * texel, 0.0).rgb;
    return clamp(c, vec3<f32>(0.0), vec3<f32>(65000.0));
}

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// Karis's weight, which keeps a single very bright pixel from flickering as a large blob.
fn karis(c: vec3<f32>) -> f32 {
    return 1.0 / (1.0 + luminance(c));
}

struct Taps {
    a: vec3<f32>, b: vec3<f32>, c: vec3<f32>,
    d: vec3<f32>, e: vec3<f32>, f: vec3<f32>,
    g: vec3<f32>, h: vec3<f32>, i: vec3<f32>,
    j: vec3<f32>, k: vec3<f32>, l: vec3<f32>, m: vec3<f32>,
}

fn taps(uv: vec2<f32>) -> Taps {
    var t: Taps;
    t.a = tap(uv, vec2<f32>(-2.0, -2.0));
    t.b = tap(uv, vec2<f32>(0.0, -2.0));
    t.c = tap(uv, vec2<f32>(2.0, -2.0));
    t.d = tap(uv, vec2<f32>(-2.0, 0.0));
    t.e = tap(uv, vec2<f32>(0.0, 0.0));
    t.f = tap(uv, vec2<f32>(2.0, 0.0));
    t.g = tap(uv, vec2<f32>(-2.0, 2.0));
    t.h = tap(uv, vec2<f32>(0.0, 2.0));
    t.i = tap(uv, vec2<f32>(2.0, 2.0));
    t.j = tap(uv, vec2<f32>(-1.0, -1.0));
    t.k = tap(uv, vec2<f32>(1.0, -1.0));
    t.l = tap(uv, vec2<f32>(-1.0, 1.0));
    t.m = tap(uv, vec2<f32>(1.0, 1.0));
    return t;
}

// The first level, from the 3D image: the 13 taps' five boxes, each weighted by Karis's weight.
@fragment
fn downsample_first(in: Fullscreen) -> @location(0) vec4<f32> {
    let t = taps(in.uv);
    var boxes = array<vec3<f32>, 5>(
        (t.j + t.k + t.l + t.m) * 0.25,
        (t.a + t.b + t.d + t.e) * 0.25,
        (t.b + t.c + t.e + t.f) * 0.25,
        (t.d + t.e + t.g + t.h) * 0.25,
        (t.e + t.f + t.h + t.i) * 0.25,
    );
    var shares = array<f32, 5>(0.5, 0.125, 0.125, 0.125, 0.125);
    var sum = vec3<f32>(0.0);
    var weight = 0.0;
    for (var n = 0; n < 5; n++) {
        let w = shares[n] * karis(boxes[n]);
        sum += boxes[n] * w;
        weight += w;
    }
    return vec4<f32>(sum / weight, 1.0);
}

@fragment
fn downsample(in: Fullscreen) -> @location(0) vec4<f32> {
    let t = taps(in.uv);
    var c = t.e * 0.125;
    c += (t.a + t.c + t.g + t.i) * 0.03125;
    c += (t.b + t.d + t.f + t.h) * 0.0625;
    c += (t.j + t.k + t.l + t.m) * 0.125;
    return vec4<f32>(c, 1.0);
}

// Added to the finer level by the pipeline's blending.
@fragment
fn upsample(in: Fullscreen) -> @location(0) vec4<f32> {
    let uv = in.uv;
    var c = tap(uv, vec2<f32>(0.0, 0.0)) * 4.0;
    c += (tap(uv, vec2<f32>(0.0, -1.0)) + tap(uv, vec2<f32>(-1.0, 0.0))
        + tap(uv, vec2<f32>(1.0, 0.0)) + tap(uv, vec2<f32>(0.0, 1.0))) * 2.0;
    c += tap(uv, vec2<f32>(-1.0, -1.0)) + tap(uv, vec2<f32>(1.0, -1.0))
        + tap(uv, vec2<f32>(-1.0, 1.0)) + tap(uv, vec2<f32>(1.0, 1.0));
    return vec4<f32>(c / 16.0, 1.0);
}
