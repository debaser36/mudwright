// The terrain's entry points in the prepass and opaque shading (crate::terrain). opaque.wgsl
// and terrain.wgsl come before this file. Both passes share the vertex shader, whose position
// is invariant, so opaque shading finds exactly the depth the prepass wrote.

// Layer n's textures (ADR-0036), tiled by its tiling size. The module starts with the
// `wgpu_binding_array` directive they need (crate::terrain).
@group(1) @binding(0) var layer_base_colors: binding_array<texture_2d<f32>, 16>;
@group(1) @binding(1) var layer_normals: binding_array<texture_2d<f32>, 16>;
@group(1) @binding(2) var layer_orms: binding_array<texture_2d<f32>, 16>;
// rgb: the blended layers' base color; a: their roughness. It spans the grid's extent.
@group(1) @binding(3) var color_map: texture_2d<f32>;
@group(1) @binding(4) var layer_sampler: sampler;
@group(1) @binding(5) var color_map_sampler: sampler;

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

// How far a pixel `distance` meters from the camera has gone from layer shading to the color
// map's: 0 for layers alone, 1 for the color map alone.
fn far_share(distance: f32) -> f32 {
    let far = terrain.shading.x;
    let width = terrain.shading.y;
    return clamp((distance - (far - width)) / width, 0.0, 1.0);
}

// The surface the layers blended at grid position g give the pixel, whose region-space X and
// Z change by dx and dy to the next pixel along the screen's X and Y. Texture coordinates are
// the region-space X and Z over the layer's tiling size, so a layer's normal map tilts the
// normal in the frame the standard material uses for those coordinates.
fn layer_surface(m: MaterialInput, g: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> StandardSurface {
    let blend = layer_blend(g);
    var color = vec3<f32>(0.0);
    var orm = vec3<f32>(0.0);
    var tilted = vec3<f32>(0.0);
    for (var k = 0u; k < 4u; k++) {
        let w = blend.weights[k];
        if w <= 0.0 {
            continue;
        }
        let layer = blend.layers[k];
        let tiling = terrain.tiling[layer / 4u][layer % 4u];
        let uv = m.world.xz / tiling;
        let gx = dx / tiling;
        let gy = dy / tiling;
        color += w * textureSampleGrad(layer_base_colors[layer], layer_sampler, uv, gx, gy).rgb;
        orm += w * textureSampleGrad(layer_orms[layer], layer_sampler, uv, gx, gy).rgb;
        let stored = textureSampleGrad(layer_normals[layer], layer_sampler, uv, gx, gy).xy * 2.0 - 1.0;
        tilted += w * vec3<f32>(stored, sqrt(max(1.0 - dot(stored, stored), 0.0)));
    }
    let n = m.normal;
    let t = normalize(cross(n, vec3<f32>(0.0, 0.0, 1.0)));
    let b = cross(n, t);
    let local = normalize(tilted);
    var s: StandardSurface;
    s.base_color = vec4<f32>(color, 1.0);
    s.metallic = clamp(orm.b, 0.0, 1.0);
    s.roughness = orm.g;
    s.emissive = vec3<f32>(0.0);
    s.normal = normalize(t * local.x + b * local.y + n * local.z);
    s.receives_decals = true;
    s.occlusion = orm.r;
    return s;
}

// The surface the color map gives the pixel at grid position g: its color and roughness, with
// the ground's own normal.
fn color_map_surface(m: MaterialInput, g: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> StandardSurface {
    let extent = vec2<f32>(terrain.info.zw) * terrain.grid.z;
    let uv = g / vec2<f32>(terrain.info.zw);
    let texel = textureSampleGrad(color_map, color_map_sampler, uv, dx / extent, dy / extent);
    var s: StandardSurface;
    s.base_color = vec4<f32>(texel.rgb, 1.0);
    s.metallic = 0.0;
    s.roughness = texel.a;
    s.emissive = vec3<f32>(0.0);
    s.normal = m.normal;
    s.receives_decals = true;
    s.occlusion = 1.0;
    return s;
}

// The terrain's surface at a pixel: its layers within the far shading distance, the color map
// beyond it, blended over the distance before it (ENG-TER-013).
fn terrain_surface(m: MaterialInput, far: f32, dx: vec2<f32>, dy: vec2<f32>) -> StandardSurface {
    let g = (m.world.xz - terrain.grid.xy) / terrain.grid.z;
    if far <= 0.0 {
        return layer_surface(m, g, dx, dy);
    }
    let distant = color_map_surface(m, g, dx, dy);
    if far >= 1.0 {
        return distant;
    }
    var s = layer_surface(m, g, dx, dy);
    s.base_color = mix(s.base_color, distant.base_color, far);
    s.metallic = mix(s.metallic, distant.metallic, far);
    s.roughness = mix(s.roughness, distant.roughness, far);
    s.normal = normalize(mix(s.normal, distant.normal, far));
    s.occlusion = mix(s.occlusion, distant.occlusion, far);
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
    // The derivatives come first, while every pixel of the quad still runs.
    let dx = dpdx(in.world.xz);
    let dy = dpdy(in.world.xz);
    if !drawn_at(in.world.xz) {
        discard;
    }
    let m = material_input(in);
    let far = far_share(length(in.world - terrain.camera.xyz));
    if terrain.flags.y == 1u {
        return vec4<f32>(1.0 - far, 0.0, far, 1.0);
    }
    return vec4<f32>(light_surface(m, terrain_surface(m, far, dx, dy)), 1.0);
}
