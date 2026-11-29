// The main view's prepass and opaque shading (ENG-REN, Frame and passes, Materials, Lighting).
// Both passes share one vertex shader, whose position is invariant, so opaque shading finds
// exactly the depth the prepass wrote. The cluster constants match crate::cluster. sway.wgsl
// and tonemap.wgsl come before this file, and transparent.wgsl after it. A custom material's source and
// custom.wgsl follow; the interface they use is MaterialInput, StandardSurface,
// standard_surface, and light_surface (crate::custom).

const PI: f32 = 3.14159265;
const TILES_X: u32 = 16u;
const TILES_Y: u32 = 9u;
const SLICES: u32 = 24u;
const STRIDE: u32 = 84u;
// Where a cluster's volume indices start, and how many it holds at most.
const VOLUMES_AT: u32 = 80u;
const MAX_VOLUMES: u32 = 4u;
// The margin inside a volume's edge over which it fades, in meters (crate::interior).
const MARGIN: f32 = 1.0;
// Where a cluster's decal indices start among its index slots.
const DECALS_AT: u32 = 64u;
// How much wetness 1 darkens a dielectric's base color, and the roughness it lowers a surface
// to at most (ENG-REN, Sky and weather).
const WET_DARKENING: f32 = 0.4;
const WET_ROUGHNESS: f32 = 0.2;
// The sky cubemap's mip levels; level i is prefiltered for roughness i / (levels - 1)
// (crate::sky::cube).
const CUBE_LEVELS: f32 = 8.0;

struct Frame {
    view_proj: mat4x4<f32>,
    previous_view_proj: mat4x4<f32>,
    // World to view space.
    view: mat4x4<f32>,
    // xyz: the camera's position.
    camera: vec4<f32>,
    // xyz: the unit vector toward the directional light.
    sun_toward: vec4<f32>,
    // rgb: the directional light's illuminance in lux; zero without one.
    sun: vec4<f32>,
    // rgb: sky ambient's irradiance.
    ambient: vec4<f32>,
    // The near and far planes, and the 3D image's width and height in pixels.
    clusters: vec4<f32>,
    // The local lights in view.
    lights: u32,
    // 1 shades with every light in view instead of the cluster's (test hook of ENG-REN-002).
    all_lights: u32,
    // The weather's wetness, which interior volumes keep out.
    wetness: f32,
    _pad: u32,
    // The wind that vegetation sways in, as sway() takes it, this frame and the previous one.
    wind: vec4<f32>,
    previous_wind: vec4<f32>,
    // xy: TAA's sub-pixel jitter in normalized device coordinates, which view_proj includes
    // and motion vectors leave out.
    jitter: vec4<f32>,
    // x: the view distance in meters, 0 without one; y: the fog density per meter, as the fog
    // pass takes them (sky.wgsl), for the transparent pass, which fogs in its own shader.
    fog: vec4<f32>,
}

struct DrawData {
    model: mat4x4<f32>,
    // The model matrix of the previous frame, for motion vectors.
    previous: mat4x4<f32>,
    // The inverse transpose of the model matrix's 3x3 part, in the columns' xyz.
    normal: mat4x4<f32>,
    base_color: vec4<f32>,
    // rgb: emissive, w: metallic.
    emissive: vec4<f32>,
    // x: roughness, y: alpha cutoff (negative for opaque), z: the normal texture's scale,
    // w: 1 when it receives decals.
    params: vec4<f32>,
    // x: the occlusion texture's strength; y: 1 for a transparent draw, which SSAO's occlusion
    // of the opaque surface behind it doesn't darken; z and w, as bits: for a skinned draw
    // whose primitive the previous frame deformed too, one past its first vertex in
    // `previous_skinned`, and its first vertex in this frame's skinned vertices (0 and 0
    // otherwise).
    maps: vec4<f32>,
    // A custom material's parameters.
    custom: array<vec4<f32>, 4>,
}

struct Light {
    // xyz: position, w: range.
    position: vec4<f32>,
    // rgb: color times intensity in candela, w: 1 for a spot.
    color: vec4<f32>,
    // xyz: the spot's axis, along which light travels; w: the cone's angle scale.
    direction: vec4<f32>,
    // x: the cone's angle offset, y: its shadow slot, negative without shadows.
    cone: vec4<f32>,
}

struct Decal {
    // World space to the box's space, where the box is the unit cube around the origin.
    to_box: mat4x4<f32>,
    // The box's X axis in world space; w: the roughness.
    x: vec4<f32>,
    // The box's Y axis; w: the opacity, faded.
    y: vec4<f32>,
    // The box's Z axis, toward the surfaces it projects onto.
    z: vec4<f32>,
    base_color: vec4<f32>,
    // xyz: the tangent-space normal.
    normal: vec4<f32>,
}

// The shadow maps' views (crate::shadow::pass).
struct Shadows {
    // World to the cascades' maps, depth 0 at the light.
    cascades: array<mat4x4<f32>, 4>,
    // Per shadow slot, 6 matrices: a point light's cube faces +X, -X, +Y, -Y, +Z, -Z, or a
    // spot light's view in the first.
    local: array<mat4x4<f32>, 24>,
    // The view depth where each cascade ends.
    splits: vec4<f32>,
    // The world size of a texel of each cascade's map.
    texels: vec4<f32>,
    // Per shadow slot, the size of a texel at 1 m from the light.
    local_texels: vec4<f32>,
    // x: the cascades in use.
    info: vec4<f32>,
}

// An interior volume (crate::interior).
struct Volume {
    // The box's inverse rotation, as a quaternion.
    inverse_rotation: vec4<f32>,
    // xyz: the box's center; w: its rank, rising from the volume that loses every overlap.
    center: vec4<f32>,
    // xyz: half the box's size; w: the directional light's factor inside, 0 or 1.
    half: vec4<f32>,
    // rgb: the ambient irradiance; w: the layer of its complete reflection probe in the probe
    // array, negative without one.
    ambient: vec4<f32>,
}

struct Header {
    counts: vec4<u32>,
    overflow: vec4<u32>,
}

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<storage, read> draws: array<DrawData>;
@group(0) @binding(2) var<storage, read> lights: array<Light>;
@group(0) @binding(3) var<storage, read> headers: array<Header>;
@group(0) @binding(4) var<storage, read> indices: array<u32>;
@group(0) @binding(5) var<uniform> shadows: Shadows;
@group(0) @binding(6) var cascade_maps: texture_depth_2d_array;
@group(0) @binding(7) var point_maps: texture_depth_2d_array;
@group(0) @binding(8) var spot_maps: texture_depth_2d_array;
@group(0) @binding(9) var shadow_sampler: sampler_comparison;
@group(0) @binding(10) var<storage, read> volumes: array<Volume>;
@group(0) @binding(11) var<storage, read> decals: array<Decal>;
// SSAO's occlusion of ambient light, 1 where nothing occludes it.
@group(0) @binding(12) var ao_map: texture_2d<f32>;
// The sky cubemap of sky reflections, prefiltered for roughness by mip level.
@group(0) @binding(13) var sky_cube: texture_cube<f32>;
@group(0) @binding(14) var cube_sampler: sampler;
// The interior volumes' reflection probes, prefiltered like the sky cubemap (crate::opaque::probe).
@group(0) @binding(15) var probes: texture_cube_array<f32>;
// The previous frame's skinned vertices, 9 floats each, position first (ENG-REN, Frame and
// passes): where a skinned draw's vertices were, for its motion vectors.
@group(0) @binding(16) var<storage, read> previous_skinned: array<f32>;

// The material's textures (crate::maps): white, or a flat normal, where it has none.
@group(1) @binding(0) var base_color_map: texture_2d<f32>;
@group(1) @binding(1) var metallic_roughness_map: texture_2d<f32>;
@group(1) @binding(2) var normal_map: texture_2d<f32>;
@group(1) @binding(3) var occlusion_map: texture_2d<f32>;
@group(1) @binding(4) var emissive_map: texture_2d<f32>;
@group(1) @binding(5) var material_sampler: sampler;

struct Varyings {
    @invariant @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) current: vec4<f32>,
    @location(4) previous: vec4<f32>,
    @location(5) @interpolate(flat) draw: u32,
}

@vertex
fn vertex(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) weight: f32,
    @builtin(vertex_index) index: u32,
    @builtin(instance_index) draw: u32,
) -> Varyings {
    let d = draws[draw];
    let placed = (d.model * vec4<f32>(position, 1.0)).xyz;
    let world = vec4<f32>(sway(placed, d.model[3].xyz, weight, frame.wind), 1.0);
    var earlier = position;
    let skin = bitcast<vec2<u32>>(d.maps.zw);
    if skin.x > 0u {
        let i = (index - skin.y + skin.x - 1u) * 9u;
        earlier = vec3<f32>(previous_skinned[i], previous_skinned[i + 1u], previous_skinned[i + 2u]);
    }
    let before = (d.previous * vec4<f32>(earlier, 1.0)).xyz;
    let previous = sway(before, d.previous[3].xyz, weight, frame.previous_wind);
    var out: Varyings;
    out.clip = frame.view_proj * world;
    out.world = world.xyz;
    out.normal = (d.normal * vec4<f32>(normal, 0.0)).xyz;
    out.uv = uv;
    out.current = out.clip - vec4<f32>(frame.jitter.xy * out.clip.w, 0.0, 0.0);
    out.previous = frame.previous_view_proj * vec4<f32>(previous, 1.0);
    out.draw = draw;
    return out;
}

// One instance of the frame's ground cover scatter (crate::terrain's cover): xyz its
// region-space position, w its scale; then its kind, its cell along X and Z, and its rotation
// about +Y in radians, as float bits.
struct GroundCover {
    place: vec4<f32>,
    info: vec4<u32>,
}

// A ground cover draw: its draw data's index in `draws`, and its kind.
struct CoverDraw {
    draw: u32,
    kind: u32,
    _pad: vec2<u32>,
}

@group(2) @binding(0) var<storage, read> cover_instances: array<GroundCover>;
// Per kind k, its first instance at 4 + 3k (crate::terrain's cover).
@group(2) @binding(1) var<storage, read> cover_state: array<u32>;
@group(2) @binding(2) var<uniform> cover_draw: CoverDraw;

// Ground cover's vertex shader (ENG-TER, Ground cover): instance `instance` of the draw's kind,
// its primitive placed by its node transform, the draw's model matrix, then scaled, turned about
// +Y, and set on the ground where the scatter put it, swaying by its sway weights. Ground cover
// doesn't move, so only the wind's sway changes its previous position.
@vertex
fn cover_vertex(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) weight: f32,
    @builtin(instance_index) instance: u32,
) -> Varyings {
    let d = draws[cover_draw.draw];
    let c = cover_instances[cover_state[4u + 3u * cover_draw.kind] + instance];
    let yaw = bitcast<f32>(c.info.w);
    let turn = mat3x3<f32>(
        vec3<f32>(cos(yaw), 0.0, -sin(yaw)),
        vec3<f32>(0.0, 1.0, 0.0),
        vec3<f32>(sin(yaw), 0.0, cos(yaw)),
    );
    let local = (d.model * vec4<f32>(position, 1.0)).xyz;
    let placed = c.place.xyz + turn * (local * c.place.w);
    let world = vec4<f32>(sway(placed, c.place.xyz, weight, frame.wind), 1.0);
    let previous = sway(placed, c.place.xyz, weight, frame.previous_wind);
    var out: Varyings;
    out.clip = frame.view_proj * world;
    out.world = world.xyz;
    out.normal = turn * (d.normal * vec4<f32>(normal, 0.0)).xyz;
    out.uv = uv;
    out.current = out.clip - vec4<f32>(frame.jitter.xy * out.clip.w, 0.0, 0.0);
    out.previous = frame.previous_view_proj * vec4<f32>(previous, 1.0);
    out.draw = cover_draw.draw;
    return out;
}

// The base color: its factor times its texture.
fn base_color(d: DrawData, uv: vec2<f32>) -> vec4<f32> {
    return d.base_color * textureSample(base_color_map, material_sampler, uv);
}

// The normal tilted by the normal texture, whose X and Y are stored and whose Z is rebuilt,
// in the tangent frame of the screen-space derivatives of `world` and `uv` (the Khronos
// sample viewer's frame for a mesh without tangents). `n` is the normalized surface normal.
fn mapped_normal(n: vec3<f32>, world: vec3<f32>, uv: vec2<f32>, scale: f32) -> vec3<f32> {
    let stored = textureSample(normal_map, material_sampler, uv).xy * 2.0 - 1.0;
    let z = sqrt(max(1.0 - dot(stored, stored), 0.0));
    let local = normalize(vec3<f32>(stored * scale, z));
    let uv_dx = dpdx(uv);
    let uv_dy = dpdy(uv);
    let det = uv_dx.x * uv_dy.y - uv_dy.x * uv_dx.y;
    let t_raw = (uv_dy.y * dpdx(world) - uv_dx.y * dpdy(world)) / det;
    let t_flat = t_raw - n * dot(n, t_raw);
    if abs(det) < 1e-12 || dot(t_flat, t_flat) < 1e-12 {
        return n;
    }
    let t = normalize(t_flat);
    let b = cross(n, t);
    return normalize(t * local.x + b * local.y + n * local.z);
}

// What a material's shader gets for a pixel.
struct MaterialInput {
    // The pixel's framebuffer position, as @builtin(position) gives it.
    pixel: vec4<f32>,
    world: vec3<f32>,
    // The interpolated world-space normal, normalized.
    normal: vec3<f32>,
    uv: vec2<f32>,
    // A custom material's parameters.
    params: array<vec4<f32>, 4>,
    // The draw's index in the draw buffer.
    draw: u32,
}

// A surface as the lighting function takes it.
struct StandardSurface {
    // rgb: the linear base color; a: its alpha, which lighting ignores.
    base_color: vec4<f32>,
    metallic: f32,
    roughness: f32,
    emissive: vec3<f32>,
    // The world-space normal.
    normal: vec3<f32>,
    // Whether decals change it.
    receives_decals: bool,
    // How much of the ambient light reaches it, from the occlusion texture: 1 for all.
    occlusion: f32,
}

fn material_input(in: Varyings) -> MaterialInput {
    var m: MaterialInput;
    m.pixel = in.clip;
    m.world = in.world;
    m.normal = normalize(in.normal);
    m.uv = in.uv;
    m.params = draws[in.draw].custom;
    m.draw = in.draw;
    return m;
}

// The surface the material's standard factors describe at this pixel.
fn standard_surface(m: MaterialInput) -> StandardSurface {
    let d = draws[m.draw];
    let mr = textureSample(metallic_roughness_map, material_sampler, m.uv);
    let ao = textureSample(occlusion_map, material_sampler, m.uv).r;
    let emitted = textureSample(emissive_map, material_sampler, m.uv).rgb;
    var s: StandardSurface;
    s.base_color = base_color(d, m.uv);
    s.metallic = clamp(d.emissive.w * mr.b, 0.0, 1.0);
    s.roughness = d.params.x * mr.g;
    s.emissive = d.emissive.rgb * emitted;
    s.normal = mapped_normal(m.normal, m.world, m.uv, d.params.z);
    s.receives_decals = d.params.w > 0.5;
    s.occlusion = 1.0 + d.maps.x * (ao - 1.0);
    return s;
}

struct Prepass {
    // xyz: the view-space normal.
    @location(0) normal: vec4<f32>,
    // From this pixel to where its surface was in the previous frame, in UV units.
    @location(1) motion: vec2<f32>,
}

// The prepass's output for a pixel with world-space normal `n`.
fn prepass_output(in: Varyings, n: vec3<f32>) -> Prepass {
    var out: Prepass;
    out.normal = vec4<f32>(normalize((frame.view * vec4<f32>(n, 0.0)).xyz), 0.0);
    let current = in.current.xy / in.current.w;
    let previous = in.previous.xy / in.previous.w;
    out.motion = (previous - current) * vec2<f32>(0.5, -0.5);
    return out;
}

@fragment
fn prepass(in: Varyings) -> Prepass {
    let d = draws[in.draw];
    let alpha = base_color(d, in.uv).a;
    let n = mapped_normal(normalize(in.normal), in.world, in.uv, d.params.z);
    if alpha < d.params.y {
        discard;
    }
    return prepass_output(in, n);
}

// Marks where a teleported instance was or is in the reactive mask, so TAA's resolve uses no
// history there (ENG-REN-054).
@fragment
fn reset() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0);
}

// glTF 2.0's metallic-roughness BRDF (its specification's Appendix B) times n·l: Lambert
// diffuse, GGX distribution, height-correlated Smith visibility, Schlick Fresnel.
fn brdf(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, base: vec3<f32>, metallic: f32,
        roughness: f32) -> vec3<f32> {
    let n_l = dot(n, l);
    if n_l <= 0.0 {
        return vec3<f32>(0.0);
    }
    let h = normalize(l + v);
    let n_v = max(dot(n, v), 1e-4);
    let n_h = max(dot(n, h), 0.0);
    let v_h = max(dot(v, h), 0.0);
    let alpha = roughness * roughness;
    let a2 = alpha * alpha;
    let f0 = mix(vec3<f32>(0.04), base, metallic);
    let fresnel = f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - v_h, 5.0);
    let c_diff = mix(base, vec3<f32>(0.0), metallic);
    let diffuse = (vec3<f32>(1.0) - fresnel) * c_diff / PI;
    let k = n_h * n_h * (a2 - 1.0) + 1.0;
    let distribution = a2 / (PI * k * k);
    let visibility = 0.5 / (n_l * sqrt(n_v * n_v * (1.0 - a2) + a2)
        + n_v * sqrt(n_l * n_l * (1.0 - a2) + a2));
    return (diffuse + fresnel * distribution * visibility) * n_l;
}

// The lit fraction of a shadow map's 3x3 texel neighborhood at `uv`, each tap filtered
// bilinearly, for a receiver at map depth `depth`.
fn filtered(map: texture_depth_2d_array, layer: i32, uv: vec2<f32>, depth: f32) -> f32 {
    let texel = 1.0 / vec2<f32>(textureDimensions(map));
    var lit = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let at = uv + vec2<f32>(f32(x), f32(y)) * texel;
            lit += textureSampleCompareLevel(map, shadow_sampler, at, layer, depth);
        }
    }
    return lit / 9.0;
}

// The point a receiver at `p` looks its shadow up at, for a map texel of world size `texel`
// there: half a texel along the normal, and toward the light by a texel plus the depth the
// 3x3 filter spans on a surface at this angle to the light.
fn receiver(p: vec3<f32>, n: vec3<f32>, l: vec3<f32>, texel: f32) -> vec3<f32> {
    let c = max(dot(n, l), 1e-3);
    let slope = min(sqrt(max(1.0 - c * c, 0.0)) / c, 8.0);
    return p + n * 0.5 * texel + l * texel * (1.0 + 2.0 * slope);
}

// Where a world position falls in a shadow map: texture coordinates and depth.
fn project(m: mat4x4<f32>, p: vec3<f32>) -> vec3<f32> {
    let clip = m * vec4<f32>(p, 1.0);
    let ndc = clip.xyz / clip.w;
    return vec3<f32>(ndc.xy * vec2<f32>(0.5, -0.5) + 0.5, ndc.z);
}

// The directional light's lit fraction at `p`, from the cascade that holds view depth `depth`.
fn sun_visibility(p: vec3<f32>, n: vec3<f32>, depth: f32) -> f32 {
    let count = u32(shadows.info.x);
    var c = 0u;
    loop {
        if c >= count {
            return 1.0;
        }
        if depth <= shadows.splits[c] {
            break;
        }
        c++;
    }
    let texel = shadows.texels[c];
    let at = project(shadows.cascades[c], receiver(p, n, frame.sun_toward.xyz, texel));
    if any(at.xy < vec2<f32>(0.0)) || any(at.xy > vec2<f32>(1.0)) {
        return 1.0;
    }
    return filtered(cascade_maps, i32(c), at.xy, at.z);
}

// A local light's lit fraction at `p`, which `l` points from toward the light.
fn local_visibility(light: Light, p: vec3<f32>, n: vec3<f32>, l: vec3<f32>) -> f32 {
    let slot = i32(light.cone.y);
    if slot < 0 {
        return 1.0;
    }
    let v = p - light.position.xyz;
    let q = receiver(p, n, l, length(v) * shadows.local_texels[slot]);
    if light.color.w > 0.5 {
        let at = project(shadows.local[slot * 6], q);
        return filtered(spot_maps, slot, at.xy, at.z);
    }
    let a = abs(v);
    var face = 0;
    if a.x >= a.y && a.x >= a.z {
        face = select(1, 0, v.x > 0.0);
    } else if a.y >= a.z {
        face = select(3, 2, v.y > 0.0);
    } else {
        face = select(5, 4, v.z > 0.0);
    }
    let at = project(shadows.local[slot * 6 + face], q);
    return filtered(point_maps, slot * 6 + face, at.xy, at.z);
}

// The radiance a local light adds: KHR_lights_punctual's inverse square falloff, windowed to
// zero at the light's range, and a spot's smooth cone.
fn local_light(i: u32, p: vec3<f32>, n: vec3<f32>, v: vec3<f32>, base: vec3<f32>,
               metallic: f32, roughness: f32) -> vec3<f32> {
    let light = lights[i];
    let to_light = light.position.xyz - p;
    let d2 = max(dot(to_light, to_light), 1e-8);
    let ratio = d2 / (light.position.w * light.position.w);
    let window = clamp(1.0 - ratio * ratio, 0.0, 1.0);
    var falloff = window * window / d2;
    let l = to_light * inverseSqrt(d2);
    if light.color.w > 0.5 {
        let cone = clamp(dot(light.direction.xyz, -l) * light.direction.w + light.cone.x, 0.0, 1.0);
        falloff *= cone * cone;
    }
    if falloff <= 0.0 || dot(n, l) <= 0.0 {
        return vec3<f32>(0.0);
    }
    falloff *= local_visibility(light, p, n, l);
    return brdf(n, v, l, base, metallic, roughness) * light.color.rgb * falloff;
}

// The linear index of the cluster that holds a pixel at this view depth.
fn cluster_at(pixel: vec2<f32>, depth: f32) -> u32 {
    let near = frame.clusters.x;
    let far = frame.clusters.y;
    let i = min(u32(max(pixel.x / frame.clusters.z * f32(TILES_X), 0.0)), TILES_X - 1u);
    let j = min(u32(max(pixel.y / frame.clusters.w * f32(TILES_Y), 0.0)), TILES_Y - 1u);
    let slice = log(max(depth, near) / near) / log(far / near) * f32(SLICES);
    let k = min(u32(max(slice, 0.0)), SLICES - 1u);
    return i + TILES_X * (j + TILES_Y * k);
}

// A volume's weight at a point: 0 outside, rising linearly over the margin inside its edge.
fn volume_weight(v: Volume, p: vec3<f32>) -> f32 {
    let q = v.inverse_rotation;
    let d = p - v.center.xyz;
    let local = d + 2.0 * cross(q.xyz, cross(q.xyz, d) + q.w * d);
    let inside = v.half.xyz - abs(local);
    return clamp(min(inside.x, min(inside.y, inside.z)) / MARGIN, 0.0, 1.0);
}

// What the interior volumes make of the light at a point.
struct Interior {
    // The weight of sky ambient.
    sky: f32,
    // The volumes containing the point, by rising rank, and their weights there.
    found: u32,
    index: array<u32, MAX_VOLUMES>,
    weight: array<f32, MAX_VOLUMES>,
    // The volumes' ambient irradiance.
    ambient: vec3<f32>,
    // The factor on the directional light.
    directional: f32,
    // How dry surfaces stay: 1 inside a volume.
    dryness: f32,
}

// How much a volume without a complete reflection probe dims sky reflections, per channel:
// its ambient as a share of sky ambient's, at most 1, and 0 where sky ambient is 0
// (ENG-REN, Lighting).
fn dimming(ambient: vec3<f32>) -> vec3<f32> {
    let sky = frame.ambient.rgb;
    return select(vec3<f32>(0.0), clamp(ambient / max(sky, vec3<f32>(1e-30)), vec3<f32>(0.0),
        vec3<f32>(1.0)), sky > vec3<f32>(0.0));
}

// The specular indirect light along r, at the mip level for the surface's roughness: the sky
// cubemap's, which each volume containing the point fades by its weight, in rank order, toward
// its reflection probe, or, until that probe is complete, toward the sky's reflections dimmed
// by its ambient.
fn reflections(inside: Interior, r: vec3<f32>, level: f32) -> vec3<f32> {
    let sky = textureSampleLevel(sky_cube, cube_sampler, r, level).rgb;
    var out = sky;
    for (var i = 0u; i < inside.found; i++) {
        let v = volumes[inside.index[i]];
        let w = inside.weight[i];
        var own = sky * dimming(v.ambient.rgb);
        let layer = i32(v.ambient.w);
        if layer >= 0 {
            own = textureSampleLevel(probes, cube_sampler, r, layer, level).rgb;
        }
        out = out * (1.0 - w) + own * w;
    }
    return out;
}

// The share of reflected light that the split-sum approximation's BRDF integral gives, for a
// surface of reflectance f0 at normal incidence: Karis's analytic fit ("Physically Based
// Shading on Mobile", 2014).
fn environment_brdf(f0: vec3<f32>, roughness: f32, n_v: f32) -> vec3<f32> {
    let c0 = vec4<f32>(-1.0, -0.0275, -0.572, 0.022);
    let c1 = vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let r = roughness * c0 + c1;
    let a004 = min(r.x * r.x, exp2(-9.28 * n_v)) * r.x + r.y;
    let ab = vec2<f32>(-1.04, 1.04) * a004 + r.zw;
    // Surfaces that reflect almost nothing at normal incidence get no bias term, which the fit
    // would make slightly negative there.
    return f0 * ab.x + ab.y * clamp(50.0 * f0.g, 0.0, 1.0);
}

// The blend of the cluster's volumes at a point: the volumes containing it apply by rising
// rank, each fading what came before toward its own values by its weight.
fn interior(cluster: u32, p: vec3<f32>) -> Interior {
    var index: array<u32, MAX_VOLUMES>;
    var weight: array<f32, MAX_VOLUMES>;
    var found = 0u;
    let count = min(headers[cluster].counts.z, MAX_VOLUMES);
    for (var i = 0u; i < count; i++) {
        let n = indices[cluster * STRIDE + VOLUMES_AT + i];
        let w = volume_weight(volumes[n], p);
        if w <= 0.0 {
            continue;
        }
        // Insert by rank.
        var at = found;
        while at > 0u && volumes[index[at - 1u]].center.w > volumes[n].center.w {
            index[at] = index[at - 1u];
            weight[at] = weight[at - 1u];
            at -= 1u;
        }
        index[at] = n;
        weight[at] = w;
        found += 1u;
    }
    var out = Interior(1.0, found, index, weight, vec3<f32>(0.0), 1.0, 0.0);
    for (var i = 0u; i < found; i++) {
        let v = volumes[index[i]];
        let w = weight[i];
        let keep = 1.0 - w;
        out.sky *= keep;
        out.ambient = out.ambient * keep + v.ambient.rgb * w;
        out.directional = out.directional * keep + v.half.w * w;
        out.dryness = out.dryness * keep + w;
    }
    return out;
}

// The surface properties that decals change.
struct Surface {
    base: vec3<f32>,
    roughness: f32,
    n: vec3<f32>,
}

// Blends decal `i` over the surface at `p`, if `p` lies in its box: by its opacity, fully on
// surfaces that face its Z axis within 60 degrees and fading to nothing at 90 degrees, so it
// doesn't smear along surfaces parallel to its projection.
fn apply_decal(i: u32, p: vec3<f32>, s: Surface) -> Surface {
    let decal = decals[i];
    let local = (decal.to_box * vec4<f32>(p, 1.0)).xyz;
    if any(abs(local) > vec3<f32>(0.5)) {
        return s;
    }
    let w = decal.y.w * smoothstep(0.0, 0.5, dot(s.n, decal.z.xyz));
    if w <= 0.0 {
        return s;
    }
    let t = normalize(decal.x.xyz - s.n * dot(s.n, decal.x.xyz));
    let b = cross(s.n, t);
    let m = decal.normal.xyz;
    let bent = normalize(t * m.x + b * m.y + s.n * m.z);
    var out: Surface;
    out.base = mix(s.base, decal.base_color.rgb, w);
    out.roughness = mix(s.roughness, decal.x.w, w);
    out.n = normalize(mix(s.n, bent, w));
    return out;
}

// The engine's lighting function: the HDR color of surface `s` at the pixel `m` describes,
// after decals, interior volumes, and wetness, under the directional light with its shadows,
// ambient light, and the local lights. Every material's shading calls it.
fn light_surface(m: MaterialInput, s: StandardSurface) -> vec3<f32> {
    let metallic = clamp(s.metallic, 0.0, 1.0);
    let world = m.world;
    let v = normalize(frame.camera.xyz - world);
    let depth = -(frame.view * vec4<f32>(world, 1.0)).z;
    let cluster = cluster_at(m.pixel.xy, depth);

    var surface: Surface;
    surface.base = s.base_color.rgb;
    surface.roughness = s.roughness;
    surface.n = s.normal;
    if s.receives_decals {
        let count = headers[cluster].counts.y;
        for (var i = 0u; i < count; i++) {
            surface = apply_decal(indices[cluster * STRIDE + DECALS_AT + i], world, surface);
        }
    }
    let inside = interior(cluster, world);
    let wet = clamp(frame.wetness, 0.0, 1.0) * (1.0 - inside.dryness);
    let base = surface.base * (1.0 - WET_DARKENING * wet * (1.0 - metallic));
    let glossy = mix(surface.roughness, min(surface.roughness, WET_ROUGHNESS), wet);
    let roughness = clamp(glossy, 0.03, 1.0);
    let n = surface.n;

    var occlusion = 1.0;
    if draws[m.draw].maps.y < 0.5 {
        occlusion = textureLoad(ao_map, vec2<i32>(m.pixel.xy), 0).r;
    }
    let ambient = (frame.ambient.rgb * inside.sky + inside.ambient) * occlusion * s.occlusion;

    var color = s.emissive;
    color += mix(base, vec3<f32>(0.0), metallic) * ambient / PI;
    // Sky reflections and the volumes' probes, occluded like ambient light.
    let n_v = max(dot(n, v), 1e-4);
    let reflected = reflections(inside, reflect(-v, n), roughness * (CUBE_LEVELS - 1.0));
    let f0 = mix(vec3<f32>(0.04), base, metallic);
    color += reflected * environment_brdf(f0, roughness, n_v) * occlusion * s.occlusion;
    let sun = frame.sun.rgb * inside.directional;
    if dot(n, frame.sun_toward.xyz) > 0.0 && any(sun > vec3<f32>(0.0)) {
        let lit = sun_visibility(world, n, depth);
        color += brdf(n, v, frame.sun_toward.xyz, base, metallic, roughness) * sun * lit;
    }
    if frame.all_lights != 0u {
        for (var i = 0u; i < frame.lights; i++) {
            color += local_light(i, world, n, v, base, metallic, roughness);
        }
    } else {
        let count = headers[cluster].counts.x;
        for (var i = 0u; i < count; i++) {
            let light = indices[cluster * STRIDE + i];
            color += local_light(light, world, n, v, base, metallic, roughness);
        }
    }
    return color;
}

// A face of a reflection probe's capture (crate::opaque::probe): the surface under the
// volume's ambient, which frame.ambient holds there, and the local lights in the probe's list,
// without shadows, decals, reflections, or the directional light.
@fragment
fn probe_shade(in: Varyings) -> @location(0) vec4<f32> {
    let m = material_input(in);
    let s = standard_surface(m);
    if s.base_color.a < draws[m.draw].params.y {
        discard;
    }
    let metallic = clamp(s.metallic, 0.0, 1.0);
    let roughness = clamp(s.roughness, 0.03, 1.0);
    let base = s.base_color.rgb;
    let v = normalize(frame.camera.xyz - m.world);
    var color = s.emissive + mix(base, vec3<f32>(0.0), metallic) * frame.ambient.rgb * s.occlusion / PI;
    for (var i = 0u; i < frame.lights; i++) {
        color += local_light(i, m.world, s.normal, v, base, metallic, roughness);
    }
    return vec4<f32>(color, 1.0);
}

// A preview view (crate::opaque::preview): the surface under the preview's own light setup,
// the directional light and ambient that frame.sun and frame.ambient hold, with the ambient
// reflected as a uniform environment; without shadows, decals, the sky, or local lights.
// Tone-mapped at exposure 1 and sRGB-encoded, with premultiplied alpha, which a blended
// material takes from its base color.
@fragment
fn preview_shade(in: Varyings) -> @location(0) vec4<f32> {
    let m = material_input(in);
    let s = standard_surface(m);
    let d = draws[m.draw];
    if s.base_color.a < d.params.y {
        discard;
    }
    let metallic = clamp(s.metallic, 0.0, 1.0);
    let roughness = clamp(s.roughness, 0.03, 1.0);
    let base = s.base_color.rgb;
    let n = s.normal;
    let v = normalize(frame.camera.xyz - m.world);
    let ambient = frame.ambient.rgb * s.occlusion;
    var color = s.emissive + mix(base, vec3<f32>(0.0), metallic) * ambient / PI;
    let f0 = mix(vec3<f32>(0.04), base, metallic);
    color += ambient / PI * environment_brdf(f0, roughness, max(dot(n, v), 1e-4));
    if dot(n, frame.sun_toward.xyz) > 0.0 {
        color += brdf(n, v, frame.sun_toward.xyz, base, metallic, roughness) * frame.sun.rgb;
    }
    let alpha = select(1.0, clamp(s.base_color.a, 0.0, 1.0), d.maps.y > 0.5);
    return vec4<f32>(encode_srgb(tone_map(max(color, vec3<f32>(0.0)))) * alpha, alpha);
}

@fragment
fn shade(in: Varyings) -> @location(0) vec4<f32> {
    let m = material_input(in);
    return vec4<f32>(light_surface(m, standard_surface(m)), 1.0);
}
