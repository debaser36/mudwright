// Copies a finished output texture into a surface image of the same size (ENG-REN,
// Presentation). The output texture holds sRGB-encoded values: `copy` writes them as they are,
// for a surface format without sRGB encoding, and `copy_decode` decodes them first, for an sRGB
// surface format, which encodes them again on write.

@group(0) @binding(0) var source: texture_2d<f32>;

@fragment
fn copy(in: Fullscreen) -> @location(0) vec4<f32> {
    let c = textureLoad(source, vec2<i32>(in.position.xy), 0);
    return vec4<f32>(c.rgb, 1.0);
}

fn decode_srgb(c: vec3<f32>) -> vec3<f32> {
    let low = c / 12.92;
    let high = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, c <= vec3<f32>(0.04045));
}

@fragment
fn copy_decode(in: Fullscreen) -> @location(0) vec4<f32> {
    let c = textureLoad(source, vec2<i32>(in.position.xy), 0);
    return vec4<f32>(decode_srgb(c.rgb), 1.0);
}
