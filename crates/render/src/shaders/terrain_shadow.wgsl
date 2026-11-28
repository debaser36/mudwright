// The terrain in the directional light's shadow cascades (crate::terrain): the block mesh
// placed as in the main view, at the cascades' levels, from the light's point of view.
// terrain.wgsl comes before this file.

// The cascades' view-projections: the first matrices of the shadow uniform
// (crate::shadow::pass).
@group(0) @binding(0) var<uniform> cascades: array<mat4x4<f32>, 4>;

struct ShadowVaryings {
    @builtin(position) clip: vec4<f32>,
    @location(0) xz: vec2<f32>,
}

@vertex
fn terrain_shadow_vertex(
    @builtin(vertex_index) index: u32,
    @builtin(instance_index) block: u32,
) -> ShadowVaryings {
    let b = blocks[block];
    let world = ground(block_point(b, index));
    var out: ShadowVaryings;
    out.clip = cascades[max(b.w, 1u) - 1u] * vec4<f32>(world, 1.0);
    out.xz = world.xz;
    return out;
}

@fragment
fn terrain_shadow(in: ShadowVaryings) {
    if !drawn_at(in.xz) {
        discard;
    }
}
