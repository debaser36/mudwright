// Cube map helpers that the sky cubemap and the reflection probes share (crate::sky::cube,
// crate::opaque::probe). The shader that includes this file defines cube_source(d): the
// radiance its cube is filled from in direction d.

// The direction through a point of a cube face, uv in [0, 1] from the face's top left, by the
// face order and orientation that texture_cube samples with.
fn cube_direction(face: u32, uv: vec2<f32>) -> vec3<f32> {
    let s = uv.x * 2.0 - 1.0;
    let t = uv.y * 2.0 - 1.0;
    switch face {
        case 0u: { return normalize(vec3<f32>(1.0, -t, -s)); }
        case 1u: { return normalize(vec3<f32>(-1.0, -t, s)); }
        case 2u: { return normalize(vec3<f32>(s, 1.0, t)); }
        case 3u: { return normalize(vec3<f32>(s, -1.0, -t)); }
        case 4u: { return normalize(vec3<f32>(s, -t, 1.0)); }
        default: { return normalize(vec3<f32>(-s, -t, -1.0)); }
    }
}

fn hammersley(i: u32, n: u32) -> vec2<f32> {
    return vec2<f32>(f32(i) / f32(n), f32(reverseBits(i)) * 2.3283064365386963e-10);
}

// The source's radiance around n prefiltered for `roughness` by GGX importance sampling with
// the view along the normal, as the split-sum approximation assumes; a single sample gives the
// source as it is.
fn prefiltered(n: vec3<f32>, roughness: f32, samples: u32) -> vec3<f32> {
    if samples <= 1u {
        return cube_source(n);
    }
    let alpha = roughness * roughness;
    let a2 = alpha * alpha;
    var up = vec3<f32>(0.0, 0.0, 1.0);
    if abs(n.z) > 0.999 {
        up = vec3<f32>(1.0, 0.0, 0.0);
    }
    let tx = normalize(cross(up, n));
    let ty = cross(n, tx);
    var color = vec3<f32>(0.0);
    var weight = 0.0;
    for (var i = 0u; i < samples; i++) {
        let xi = hammersley(i, samples);
        let phi = 6.28318531 * xi.x;
        let cos_t = sqrt((1.0 - xi.y) / (1.0 + (a2 - 1.0) * xi.y));
        let sin_t = sqrt(max(1.0 - cos_t * cos_t, 0.0));
        let h = (tx * cos(phi) + ty * sin(phi)) * sin_t + n * cos_t;
        let l = 2.0 * dot(n, h) * h - n;
        let n_l = dot(n, l);
        if n_l > 0.0 {
            color += cube_source(l) * n_l;
            weight += n_l;
        }
    }
    return color / max(weight, 1e-4);
}
