// The terrain's entry points in the prepass and opaque shading (crate::terrain). opaque.wgsl
// and terrain.wgsl come before this file. Both passes share the vertex shader, whose position
// is invariant, so opaque shading finds exactly the depth the prepass wrote.

@vertex
fn terrain_vertex(
    @builtin(vertex_index) index: u32,
    @builtin(instance_index) block: u32,
) -> Varyings {
    let b = blocks[block];
    let g = block_point(b, index);
    let world = ground(g);
    var out: Varyings;
    out.clip = frame.view_proj * vec4<f32>(world, 1.0);
    out.world = world;
    out.normal = ground_normal(g);
    out.uv = world.xz;
    out.current = out.clip - vec4<f32>(frame.jitter.xy * out.clip.w, 0.0, 0.0);
    out.previous = frame.previous_view_proj * vec4<f32>(world, 1.0);
    out.draw = terrain.info.y;
    return out;
}

// The terrain's surface until its material layers are drawn: a neutral, rough dielectric.
fn terrain_surface(m: MaterialInput) -> StandardSurface {
    var s: StandardSurface;
    s.base_color = vec4<f32>(0.5, 0.5, 0.5, 1.0);
    s.metallic = 0.0;
    s.roughness = 0.9;
    s.emissive = vec3<f32>(0.0);
    s.normal = m.normal;
    s.receives_decals = true;
    s.occlusion = 1.0;
    return s;
}

@fragment
fn terrain_prepass(in: Varyings) -> Prepass {
    if !drawn_at(in.world.xz) {
        discard;
    }
    return prepass_output(in, normalize(in.normal));
}

@fragment
fn terrain_shade(in: Varyings) -> @location(0) vec4<f32> {
    if !drawn_at(in.world.xz) {
        discard;
    }
    let m = material_input(in);
    return vec4<f32>(light_surface(m, terrain_surface(m)), 1.0);
}
