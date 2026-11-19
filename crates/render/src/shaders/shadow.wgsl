// The shadow maps' depth (ENG-REN, Shadows): each caster drawn from a light's point of view.
// sway.wgsl comes before this file.

struct ShadowDraw {
    model: mat4x4<f32>,
    // The shadow view's view-projection.
    view_proj: mat4x4<f32>,
    // x: the material's base color alpha, y: its alpha cutoff (negative for opaque).
    params: vec4<f32>,
    // The wind that vegetation sways in, as sway() takes it.
    wind: vec4<f32>,
}

@group(0) @binding(0) var<storage, read> draws: array<ShadowDraw>;

struct Varyings {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat) draw: u32,
}

@vertex
fn vertex(
    @location(0) position: vec3<f32>,
    @location(1) weight: f32,
    @builtin(instance_index) draw: u32,
) -> Varyings {
    let d = draws[draw];
    let placed = (d.model * vec4<f32>(position, 1.0)).xyz;
    var out: Varyings;
    out.clip = d.view_proj * vec4<f32>(sway(placed, d.model[3].xyz, weight, d.wind), 1.0);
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
