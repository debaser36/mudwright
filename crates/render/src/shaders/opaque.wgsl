// The main view's prepass and opaque shading (ENG-REN, Frame and passes, Materials, Lighting).
// Both passes share one vertex shader, whose position is invariant, so opaque shading finds
// exactly the depth the prepass wrote. The cluster constants match crate::cluster.

const PI: f32 = 3.14159265;
const TILES_X: u32 = 16u;
const TILES_Y: u32 = 9u;
const SLICES: u32 = 24u;
const STRIDE: u32 = 84u;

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
    // rgb: the ambient irradiance.
    ambient: vec4<f32>,
    // The near and far planes, and the 3D image's width and height in pixels.
    clusters: vec4<f32>,
    // The local lights in view.
    lights: u32,
    // 1 shades with every light in view instead of the cluster's (test hook of ENG-REN-002).
    all_lights: u32,
    _pad0: u32,
    _pad1: u32,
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
    // x: roughness, y: alpha cutoff (negative for opaque), z: 1 for the placeholder material.
    params: vec4<f32>,
}

struct Light {
    // xyz: position, w: range.
    position: vec4<f32>,
    // rgb: color times intensity in candela, w: 1 for a spot.
    color: vec4<f32>,
    // xyz: the spot's axis, along which light travels; w: the cone's angle scale.
    direction: vec4<f32>,
    // x: the cone's angle offset.
    cone: vec4<f32>,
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
    @builtin(instance_index) draw: u32,
) -> Varyings {
    let d = draws[draw];
    let world = d.model * vec4<f32>(position, 1.0);
    var out: Varyings;
    out.clip = frame.view_proj * world;
    out.world = world.xyz;
    out.normal = (d.normal * vec4<f32>(normal, 0.0)).xyz;
    out.uv = uv;
    out.current = out.clip;
    out.previous = frame.previous_view_proj * (d.previous * vec4<f32>(position, 1.0));
    out.draw = draw;
    return out;
}

// The base color, with the placeholder material's magenta and black checkerboard.
fn base_color(d: DrawData, uv: vec2<f32>) -> vec4<f32> {
    if d.params.z > 0.5 {
        let cell = vec2<i32>(floor(uv * 8.0));
        if ((cell.x + cell.y) & 1) == 0 {
            return vec4<f32>(1.0, 0.0, 1.0, 1.0);
        }
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    return d.base_color;
}

struct Prepass {
    // xyz: the view-space normal.
    @location(0) normal: vec4<f32>,
    // From this pixel to where its surface was in the previous frame, in UV units.
    @location(1) motion: vec2<f32>,
}

@fragment
fn prepass(in: Varyings) -> Prepass {
    let d = draws[in.draw];
    if base_color(d, in.uv).a < d.params.y {
        discard;
    }
    var out: Prepass;
    out.normal = vec4<f32>(normalize((frame.view * vec4<f32>(normalize(in.normal), 0.0)).xyz), 0.0);
    let current = in.current.xy / in.current.w;
    let previous = in.previous.xy / in.previous.w;
    out.motion = (previous - current) * vec2<f32>(0.5, -0.5);
    return out;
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
    if falloff <= 0.0 {
        return vec3<f32>(0.0);
    }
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

@fragment
fn shade(in: Varyings) -> @location(0) vec4<f32> {
    let d = draws[in.draw];
    let base = base_color(d, in.uv).rgb;
    let metallic = clamp(d.emissive.w, 0.0, 1.0);
    let roughness = clamp(d.params.x, 0.03, 1.0);
    let n = normalize(in.normal);
    let v = normalize(frame.camera.xyz - in.world);

    var color = d.emissive.rgb;
    color += mix(base, vec3<f32>(0.0), metallic) * frame.ambient.rgb / PI;
    color += brdf(n, v, frame.sun_toward.xyz, base, metallic, roughness) * frame.sun.rgb;
    if frame.all_lights != 0u {
        for (var i = 0u; i < frame.lights; i++) {
            color += local_light(i, in.world, n, v, base, metallic, roughness);
        }
    } else {
        let depth = -(frame.view * vec4<f32>(in.world, 1.0)).z;
        let cluster = cluster_at(in.clip.xy, depth);
        let count = headers[cluster].counts.x;
        for (var i = 0u; i < count; i++) {
            let light = indices[cluster * STRIDE + i];
            color += local_light(light, in.world, n, v, base, metallic, roughness);
        }
    }
    return vec4<f32>(color, 1.0);
}
