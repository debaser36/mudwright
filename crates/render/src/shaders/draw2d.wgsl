// The 2D pass (ENG-REN, Frame and passes): draw lists over the output, at the output size.
// Colors are premultiplied and sRGB-encoded, and blend in that encoding.

struct Screen {
    // The output's size in pixels.
    size: vec2<f32>,
    pad: vec2<f32>,
}

@group(0) @binding(0) var<uniform> screen: Screen;
@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
}

@vertex
fn vertex(
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
) -> Varyings {
    var out: Varyings;
    let ndc = position / screen.size * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    out.position = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = uv;
    out.color = color;
    return out;
}

// A coverage image, such as a glyph atlas page: coverage scales the vertex color.
@fragment
fn coverage(in: Varyings) -> @location(0) vec4<f32> {
    return in.color * textureSample(image, image_sampler, in.uv).r;
}

// A premultiplied, sRGB-encoded image, or white for draws without a texture.
@fragment
fn rgba(in: Varyings) -> @location(0) vec4<f32> {
    return in.color * textureSample(image, image_sampler, in.uv);
}

fn encode_srgb(linear: vec3<f32>) -> vec3<f32> {
    let c = clamp(linear, vec3<f32>(0.0), vec3<f32>(1.0));
    let low = c * 12.92;
    let high = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, c <= vec3<f32>(0.0031308));
}

// A texture asset in an sRGB format with straight alpha, which sampling decodes to linear.
@fragment
fn color(in: Varyings) -> @location(0) vec4<f32> {
    let t = textureSample(image, image_sampler, in.uv);
    return in.color * vec4<f32>(encode_srgb(t.rgb) * t.a, t.a);
}
