// Post-processing at render scale (ENG-REN, Post-processing): bloom's blend, tone mapping,
// then color grading, into an 8-bit image that holds sRGB-encoded values. tonemap.wgsl comes
// before this file.

// The side of a color grading table, in texels.
const LUT_SIZE: f32 = 32.0;

struct Params {
    // Multiplies the HDR image before tone mapping.
    exposure: f32,
    // From the first grading table (0) to the second (1).
    blend: f32,
    // 0 skips grading (test hook of ENG-REN-040).
    grade: u32,
    // The share of the image that bloom's blur replaces; 0 with bloom off.
    bloom: f32,
}

@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var lut_from: texture_3d<f32>;
@group(0) @binding(2) var lut_to: texture_3d<f32>;
@group(0) @binding(3) var lut_sampler: sampler;
@group(0) @binding(4) var<uniform> params: Params;
// Bloom's blur at half the render size.
@group(0) @binding(5) var bloom: texture_2d<f32>;

// Looks a color up in both tables, sampling texel centers, and blends the results.
fn grade(color: vec3<f32>) -> vec3<f32> {
    let coord = color * ((LUT_SIZE - 1.0) / LUT_SIZE) + 0.5 / LUT_SIZE;
    let first = textureSampleLevel(lut_from, lut_sampler, coord, 0.0).rgb;
    let second = textureSampleLevel(lut_to, lut_sampler, coord, 0.0).rgb;
    return mix(first, second, params.blend);
}

@fragment
fn tone_map_and_grade(in: Fullscreen) -> @location(0) vec4<f32> {
    var hdr = textureLoad(image, vec2<i32>(in.position.xy), 0).rgb;
    if params.bloom > 0.0 {
        let glow = textureSampleLevel(bloom, lut_sampler, in.uv, 0.0).rgb;
        hdr = mix(hdr, glow, params.bloom);
    }
    var color = encode_srgb(tone_map(max(hdr * params.exposure, vec3<f32>(0.0))));
    if params.grade != 0u {
        color = grade(color);
    }
    return vec4<f32>(color, 1.0);
}
