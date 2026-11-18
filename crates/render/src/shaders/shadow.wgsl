// The shadow maps' depth (ENG-REN, Shadows): each caster drawn from a light's point of view.

struct ShadowDraw {
    model: mat4x4<f32>,
    // The shadow view's view-projection.
    view_proj: mat4x4<f32>,
    // x: the material's base color alpha, y: its alpha cutoff (negative for opaque).
    params: vec4<f32>,
}

@group(0) @binding(0) var<storage, read> draws: array<ShadowDraw>;

struct Varyings {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat) draw: u32,
}

@vertex
fn vertex(
    @location(0) position: vec3<f32>,
    @builtin(instance_index) draw: u32,
) -> Varyings {
    let d = draws[draw];
    var out: Varyings;
    out.clip = d.view_proj * (d.model * vec4<f32>(position, 1.0));
    out.draw = draw;
    return out;
}

@fragment
fn masked(in: Varyings) {
    let d = draws[in.draw];
    if d.params.y >= 0.0 && d.params.x < d.params.y {
        discard;
    }
}
