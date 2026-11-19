// Prefilters a captured reflection probe into its six layers of the probe array, level by level,
// as the sky cubemap is prefiltered (crate::opaque::probe). cube.wgsl follows this file.

// Below half float's largest value, as in sky.wgsl.
const PROBE_MAX: f32 = 60000.0;

// The capture's six faces, level 0 only.
@group(0) @binding(0) var capture: texture_cube<f32>;
@group(0) @binding(1) var capture_sampler: sampler;
// One level of the probe array, every layer.
@group(0) @binding(2) var probe_out: texture_storage_2d_array<rgba16float, write>;
// x: the probe's first layer in the array, y: the level's roughness, z: the samples per texel.
@group(0) @binding(3) var<uniform> probe_level: vec4<f32>;

// The radiance the probe is filled with in direction d (cube.wgsl).
fn cube_source(d: vec3<f32>) -> vec3<f32> {
    return textureSampleLevel(capture, capture_sampler, d, 0.0).rgb;
}

@compute @workgroup_size(8, 8)
fn probe_filter(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(probe_out);
    if id.x >= size.x || id.y >= size.y {
        return;
    }
    let n = cube_direction(id.z, (vec2<f32>(id.xy) + 0.5) / vec2<f32>(size));
    let color = prefiltered(n, probe_level.y, u32(probe_level.z));
    let layer = i32(probe_level.x) + i32(id.z);
    textureStore(probe_out, vec2<i32>(id.xy), layer, vec4<f32>(min(color, vec3<f32>(PROBE_MAX)), 1.0));
}
