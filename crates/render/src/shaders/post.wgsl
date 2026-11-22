// Post-processing at render scale (ENG-REN, Post-processing): bloom's blend, tone mapping,
// then color grading, into an 8-bit image that holds sRGB-encoded values. tonemap.wgsl comes
// before this file.

// The slices of a color grading table, side by side; each is as many texels square at the
// table's finest level.
const SLICES: f32 = 32.0;

struct Params {
    // Multiplies the HDR image before tone mapping.
    exposure: f32,
    // From the first grading table (0) to the second (1).
    blend: f32,
    // 0 skips grading (test hook of ENG-REN-040).
    grade: u32,
    // The share of the image that bloom's blur replaces; 0 with bloom off.
    bloom: f32,
    // Each table's slice side, in texels, at the level sampled.
    sides: vec2<f32>,
    // 1 for a table whose sRGB-encoded texels are decoded when sampled: a game's table.
    decoded: vec2<u32>,
}

@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var lut_from: texture_2d<f32>;
@group(0) @binding(2) var lut_to: texture_2d<f32>;
@group(0) @binding(3) var lut_sampler: sampler;
@group(0) @binding(4) var<uniform> params: Params;
// Bloom's blur at half the render size.
@group(0) @binding(5) var bloom: texture_2d<f32>;

// Looks a color up in a table of slices `side` texels square, sampling texel centers within
// the two slices around its blue and blending them, so no lookup reaches a third slice.
fn look_up(table: texture_2d<f32>, side: f32, decoded: u32, color: vec3<f32>) -> vec3<f32> {
    let blue = color.b * (SLICES - 1.0);
    let slice = min(floor(blue), SLICES - 2.0);
    let across = (color.rg * (side - 1.0) + 0.5) / side;
    let first = vec2<f32>((slice + across.x) / SLICES, across.y);
    let second = first + vec2<f32>(1.0 / SLICES, 0.0);
    let graded = mix(
        textureSampleLevel(table, lut_sampler, first, 0.0).rgb,
        textureSampleLevel(table, lut_sampler, second, 0.0).rgb,
        blue - slice,
    );
    if decoded != 0u {
        return encode_srgb(graded);
    }
    return graded;
}

// Looks a color up in both tables and blends the results.
fn grade(color: vec3<f32>) -> vec3<f32> {
    let c = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
    let first = look_up(lut_from, params.sides.x, params.decoded.x, c);
    let second = look_up(lut_to, params.sides.y, params.decoded.y, c);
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
