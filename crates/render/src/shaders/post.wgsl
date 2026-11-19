// Post-processing at render scale (ENG-REN, Post-processing): bloom's blend, tone mapping,
// then color grading, into an 8-bit image that holds sRGB-encoded values.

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

// Khronos PBR Neutral: keeps base colors as authored up to 0.76 and compresses highlights
// toward white without reaching it.
fn tone_map(input: vec3<f32>) -> vec3<f32> {
    let start = 0.8 - 0.04;
    let desaturation = 0.15;
    var color = input;
    let x = min(color.r, min(color.g, color.b));
    var offset = 0.04;
    if x < 0.08 {
        offset = x - 6.25 * x * x;
    }
    color -= offset;
    let peak = max(color.r, max(color.g, color.b));
    if peak < start {
        return color;
    }
    let d = 1.0 - start;
    let new_peak = 1.0 - d * d / (peak + d - start);
    color *= new_peak / peak;
    let g = 1.0 - 1.0 / (desaturation * (peak - new_peak) + 1.0);
    return mix(color, vec3<f32>(new_peak), g);
}

fn encode_srgb(linear: vec3<f32>) -> vec3<f32> {
    let c = clamp(linear, vec3<f32>(0.0), vec3<f32>(1.0));
    let low = c * 12.92;
    let high = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, c <= vec3<f32>(0.0031308));
}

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
