
// The entry points of a custom material's pipelines (crate::custom). opaque.wgsl and the
// material's source, with its material_normal and material_color, come before this file.

@fragment
fn custom_prepass(in: Varyings) -> Prepass {
    return prepass_output(in, material_normal(material_input(in)));
}

@fragment
fn custom_shade(in: Varyings) -> @location(0) vec4<f32> {
    return vec4<f32>(material_color(material_input(in)), 1.0);
}
