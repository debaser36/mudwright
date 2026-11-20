
// The transparent pass (ENG-REN, Frame and passes, pass 11; crate::opaque::transparent):
// blended surfaces, particles, and ribbons over the shaded and fogged 3D image. Each is fogged here as
// the fog pass fogs opaque geometry (sky.wgsl), toward the sky cubemap's unfiltered level,
// which holds the sky without its discs, and writes its alpha to the reactive mask. opaque.wgsl
// comes before this file; a custom material's source and custom.wgsl come after it.

// The share of the view distance at which distance fog starts, as in sky.wgsl.
const FOG_START: f32 = 0.6;

// A particle: xyz its center and w its side in meters, its color, and in draw.x its batch's
// entry in the draw buffer.
struct Particle {
    position: vec4<f32>,
    color: vec4<f32>,
    draw: vec4<u32>,
}

@group(2) @binding(0) var<storage, read> particles: array<Particle>;

// Where a ribbon strip crosses one of its points: xyz the point and w the share of the strip's
// length before it, xyz of `side` from the point to one side of the strip, and its color.
struct RibbonEdge {
    position: vec4<f32>,
    side: vec4<f32>,
    color: vec4<f32>,
}

// A ribbon segment: its two edges, and in draw.x its batch's entry in the draw buffer.
struct Segment {
    edges: array<RibbonEdge, 2>,
    draw: vec4<u32>,
}

@group(2) @binding(1) var<storage, read> segments: array<Segment>;

struct Transparent {
    // The fogged color times alpha, and alpha, which the pipeline blends over the image.
    @location(0) color: vec4<f32>,
    // The reactive mask, which keeps the greatest value written.
    @location(1) reactive: vec4<f32>,
}

// The light of radiance `color` from `world` that reaches the camera through distance fog and
// the weather's fog, with the sky's light that the fog adds.
fn fogged(world: vec3<f32>, color: vec3<f32>) -> vec3<f32> {
    let ray = world - frame.camera.xyz;
    let distance = length(ray);
    var clear = exp(-max(frame.fog.y, 0.0) * distance);
    let edge = frame.fog.x;
    if edge > 0.0 {
        clear *= 1.0 - smoothstep(FOG_START * edge, edge, distance);
    }
    if clear >= 1.0 {
        return color;
    }
    let sky = textureSampleLevel(sky_cube, cube_sampler, ray / distance, 0.0).rgb;
    return mix(sky, color, clear);
}

// The pass's output for a point at `world` of radiance `color` and opacity `alpha`.
fn transparent_output(world: vec3<f32>, color: vec3<f32>, alpha: f32) -> Transparent {
    let a = clamp(alpha, 0.0, 1.0);
    var out: Transparent;
    out.color = vec4<f32>(fogged(world, color) * a, a);
    out.reactive = vec4<f32>(a);
    return out;
}

// A blended surface of the standard material.
@fragment
fn transparent(in: Varyings) -> Transparent {
    let m = material_input(in);
    let s = standard_surface(m);
    return transparent_output(m.world, light_surface(m, s), s.base_color.a);
}

struct ParticleVaryings {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) @interpolate(flat) draw: u32,
}

// A corner of particle `index`'s square, which faces the camera: two triangles of three
// corners each.
@vertex
fn particle_vertex(
    @builtin(vertex_index) corner: u32,
    @builtin(instance_index) index: u32,
) -> ParticleVaryings {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-0.5, -0.5),
        vec2<f32>(0.5, -0.5),
        vec2<f32>(0.5, 0.5),
        vec2<f32>(-0.5, -0.5),
        vec2<f32>(0.5, 0.5),
        vec2<f32>(-0.5, 0.5),
    );
    let p = particles[index];
    let c = corners[corner];
    // The camera's right and up axes: the view matrix's first two rows.
    let right = vec3<f32>(frame.view[0].x, frame.view[1].x, frame.view[2].x);
    let up = vec3<f32>(frame.view[0].y, frame.view[1].y, frame.view[2].y);
    let world = p.position.xyz + (right * c.x + up * c.y) * p.position.w;
    var out: ParticleVaryings;
    out.clip = frame.view_proj * vec4<f32>(world, 1.0);
    out.world = world;
    out.uv = vec2<f32>(c.x + 0.5, 0.5 - c.y);
    out.color = p.color;
    out.draw = p.draw.x;
    return out;
}

// A corner of ribbon segment `index`'s quad: two triangles of three corners each, each corner
// at one of the segment's edges and on one side of the strip.
@vertex
fn ribbon_vertex(
    @builtin(vertex_index) corner: u32,
    @builtin(instance_index) index: u32,
) -> ParticleVaryings {
    var ends = array<u32, 6>(0u, 0u, 1u, 0u, 1u, 1u);
    var sides = array<f32, 6>(-1.0, 1.0, 1.0, -1.0, 1.0, -1.0);
    let e = segments[index].edges[ends[corner]];
    let side = sides[corner];
    let world = e.position.xyz + e.side.xyz * side;
    var out: ParticleVaryings;
    out.clip = frame.view_proj * vec4<f32>(world, 1.0);
    out.world = world;
    out.uv = vec2<f32>(e.position.w, 0.5 - 0.5 * side);
    out.color = e.color;
    out.draw = segments[index].draw.x;
    return out;
}

// A particle or a ribbon: its batch's material times its color, lit facing the camera, without
// decals.
@fragment
fn particle(in: ParticleVaryings) -> Transparent {
    var m: MaterialInput;
    m.pixel = in.clip;
    m.world = in.world;
    m.normal = normalize(frame.camera.xyz - in.world);
    m.uv = in.uv;
    m.params = draws[in.draw].custom;
    m.draw = in.draw;
    var s = standard_surface(m);
    s.base_color *= in.color;
    s.emissive *= in.color.rgb;
    s.receives_decals = false;
    return transparent_output(m.world, light_surface(m, s), s.base_color.a);
}
