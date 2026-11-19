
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

// A blended material's surface: the shader's color at its standard base color's alpha.
@fragment
fn custom_transparent(in: Varyings) -> Transparent {
    let m = material_input(in);
    return transparent_output(m.world, material_color(m), standard_surface(m).base_color.a);
}
