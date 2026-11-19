// The procedural sky (ENG-REN, Sky and weather): single scattering in an Earth-like atmosphere,
// after Hillaire 2020 without its multiple-scattering term. A transmittance table, computed when
// the haze changes, gives the light that reaches a point from the top of the atmosphere; a sky
// view table, computed each frame, holds the sky's radiance around the camera by azimuth and
// zenith angle; the sky pass draws it where the prepass left no geometry, with the sun's and the
// moon's discs. The fog pass then blends geometry toward the sky behind it by distance fog and
// the weather's fog density. Distances are in kilometers, radiance in cd/m², illuminance in lux,
// except the fog's distances, which are in meters.
// The constants match crate::sky::pass.

const PI: f32 = 3.14159265;
// The planet's and the atmosphere's top radius.
const GROUND: f32 = 6360.0;
const TOP: f32 = 6460.0;
const RAYLEIGH: vec3<f32> = vec3<f32>(5.802e-3, 13.558e-3, 33.1e-3);
const RAYLEIGH_HEIGHT: f32 = 8.0;
const MIE_SCATTERING: f32 = 3.996e-3;
const MIE_EXTINCTION: f32 = 4.40e-3;
const MIE_HEIGHT: f32 = 1.2;
const MIE_G: f32 = 0.8;
const OZONE: vec3<f32> = vec3<f32>(0.650e-3, 1.881e-3, 0.085e-3);
const GROUND_ALBEDO: f32 = 0.3;
// The night sky's own glow, so that a moonless night isn't black.
const AIRGLOW: vec3<f32> = vec3<f32>(0.0015, 0.0018, 0.0025);
const TRANSMITTANCE_STEPS: u32 = 40u;
const VIEW_STEPS: u32 = 32u;
// The discs' angular radii in radians and their luminance before transmittance.
const SUN_RADIUS: f32 = 0.004654;
const MOON_RADIUS: f32 = 0.004538;
const SUN_DISC: f32 = 40000.0;
const MOON_DISC: f32 = 4500.0;
// Below half float's largest value, so the 3D image never holds infinity.
const MAX_RADIANCE: f32 = 60000.0;
// The fraction of the view distance at which distance fog starts; it is full at the view
// distance.
const FOG_START: f32 = 0.6;

struct Sky {
    // xyz: toward the sun, w: its illuminance at the top of the atmosphere.
    sun: vec4<f32>,
    // xyz: toward the moon, w: its illuminance, scaled by its phase.
    moon: vec4<f32>,
    // x: the camera's altitude, y: the Mie density scale from the haze, z: the moon's age.
    observer: vec4<f32>,
    // The camera's forward axis, and its right and up axes scaled by the half field of view's
    // tangents.
    forward: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    // x: the view distance in meters, 0 without one; y: the fog density per meter; z and w: a
    // and a × far of the reversed depth a × far / t − a at view depth t.
    fog: vec4<f32>,
}

@group(0) @binding(0) var<uniform> sky: Sky;
@group(0) @binding(1) var transmittance_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(2) var transmittance: texture_2d<f32>;
@group(0) @binding(3) var clamped: sampler;
@group(0) @binding(4) var view_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(5) var sky_view: texture_2d<f32>;
@group(0) @binding(6) var around: sampler;
@group(0) @binding(7) var depth: texture_depth_2d;

// r² − R², kept precise near the surface, where both are large and close.
fn above(r: f32, radius: f32) -> f32 {
    return (r - radius) * (r + radius);
}

// The distance from radius r along a ray with cosine mu to the zenith to the atmosphere's top.
fn to_top(r: f32, mu: f32) -> f32 {
    return max(-r * mu + sqrt(max(r * r * mu * mu - above(r, TOP), 0.0)), 0.0);
}

// The distance to the ground along the ray, or a negative value if it misses.
fn to_ground(r: f32, mu: f32) -> f32 {
    let disc = r * r * mu * mu - above(r, GROUND);
    if mu >= 0.0 || disc < 0.0 {
        return -1.0;
    }
    return max(-r * mu - sqrt(disc), 0.0);
}

fn extinction(h: f32) -> vec3<f32> {
    let ozone = max(0.0, 1.0 - abs(h - 25.0) / 15.0);
    return RAYLEIGH * exp(-h / RAYLEIGH_HEIGHT)
        + vec3<f32>(MIE_EXTINCTION * sky.observer.y * exp(-h / MIE_HEIGHT))
        + OZONE * ozone;
}

// Bruneton's mapping of a radius and a zenith cosine to the transmittance table.
fn transmittance_uv(r: f32, mu: f32) -> vec2<f32> {
    let h = sqrt(above(TOP, GROUND));
    let rho = sqrt(max(above(r, GROUND), 0.0));
    let d = to_top(r, mu);
    let d_min = TOP - r;
    let d_max = rho + h;
    let x = vec2<f32>((d - d_min) / max(d_max - d_min, 1e-6), rho / h);
    let size = vec2<f32>(textureDimensions(transmittance));
    return (x * (size - 1.0) + 0.5) / size;
}

// The light that reaches radius r from a body at zenith cosine mu, zero in the planet's
// shadow, which a body's disc enters gradually.
fn light_at(r: f32, mu: f32) -> vec3<f32> {
    let horizon = -sqrt(max(above(r, GROUND), 0.0)) / r;
    let shadow = smoothstep(-SUN_RADIUS, SUN_RADIUS, mu - horizon);
    if shadow <= 0.0 {
        return vec3<f32>(0.0);
    }
    let t = textureSampleLevel(transmittance, clamped, transmittance_uv(r, max(mu, horizon)), 0.0);
    return t.rgb * shadow;
}

@compute @workgroup_size(8, 8)
fn transmittance_table(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(transmittance_out);
    if id.x >= size.x || id.y >= size.y {
        return;
    }
    let x = vec2<f32>(id.xy) / vec2<f32>(size - 1u);
    let h = sqrt(above(TOP, GROUND));
    let rho = h * x.y;
    let r = sqrt(rho * rho + GROUND * GROUND);
    let d_min = TOP - r;
    let d_max = rho + h;
    let d = d_min + x.x * (d_max - d_min);
    var mu = 1.0;
    if d > 0.0 {
        mu = clamp((h * h - rho * rho - d * d) / (2.0 * r * d), -1.0, 1.0);
    }
    let dt = d / f32(TRANSMITTANCE_STEPS);
    var depth = vec3<f32>(0.0);
    for (var i = 0u; i < TRANSMITTANCE_STEPS; i++) {
        let t = (f32(i) + 0.5) * dt;
        let ri = sqrt(r * r + t * t + 2.0 * r * mu * t);
        depth += extinction(ri - GROUND) * dt;
    }
    textureStore(transmittance_out, id.xy, vec4<f32>(exp(-depth), 1.0));
}

fn rayleigh_phase(c: f32) -> f32 {
    return 3.0 / (16.0 * PI) * (1.0 + c * c);
}

// Cornette-Shanks.
fn mie_phase(c: f32) -> f32 {
    let g2 = MIE_G * MIE_G;
    let k = 3.0 / (8.0 * PI) * (1.0 - g2) / (2.0 + g2);
    return k * (1.0 + c * c) / pow(1.0 + g2 - 2.0 * MIE_G * c, 1.5);
}

// The camera's distance from the planet's center.
fn observer_radius() -> f32 {
    return GROUND + sky.observer.x;
}

// The zenith angle of the horizon seen from radius r.
fn horizon_zenith(r: f32) -> f32 {
    return PI - acos(clamp(sqrt(max(above(r, GROUND), 0.0)) / r, 0.0, 1.0));
}

// The direction of an azimuth (clockwise from north, which is −Z) and a zenith angle.
fn direction(azimuth: f32, zenith: f32) -> vec3<f32> {
    let s = sin(zenith);
    return vec3<f32>(s * sin(azimuth), cos(zenith), -s * cos(azimuth));
}

// The radiance arriving at the camera along a direction: scattered sunlight and moonlight,
// and the lit ground where the ray meets it.
fn radiance(d: vec3<f32>) -> vec3<f32> {
    let r0 = observer_radius();
    let mu = d.y;
    let ground = to_ground(r0, mu);
    var t_max = to_top(r0, mu);
    if ground >= 0.0 {
        t_max = ground;
    }
    let p0 = vec3<f32>(0.0, r0, 0.0);
    let cos_sun = dot(d, sky.sun.xyz);
    let cos_moon = dot(d, sky.moon.xyz);
    let phase_sun = vec2<f32>(rayleigh_phase(cos_sun), mie_phase(cos_sun));
    let phase_moon = vec2<f32>(rayleigh_phase(cos_moon), mie_phase(cos_moon));
    var seen = vec3<f32>(1.0);
    var color = vec3<f32>(0.0);
    for (var i = 0u; i < VIEW_STEPS; i++) {
        // Quadratic spacing: dense near the camera, where the air is.
        let s = (f32(i) + 0.5) / f32(VIEW_STEPS);
        let t = t_max * s * s;
        let dt = t_max * 2.0 * s / f32(VIEW_STEPS);
        let p = p0 + d * t;
        let r = length(p);
        let up = p / r;
        let h = r - GROUND;
        let rayleigh = RAYLEIGH * exp(-h / RAYLEIGH_HEIGHT);
        let mie = MIE_SCATTERING * sky.observer.y * exp(-h / MIE_HEIGHT);
        let sun = light_at(r, dot(up, sky.sun.xyz)) * sky.sun.w;
        let moon = light_at(r, dot(up, sky.moon.xyz)) * sky.moon.w;
        let scattered = sun * (rayleigh * phase_sun.x + mie * phase_sun.y)
            + moon * (rayleigh * phase_moon.x + mie * phase_moon.y);
        let ext = extinction(h);
        let step = exp(-ext * dt);
        let through = select((vec3<f32>(1.0) - step) / ext, vec3<f32>(dt), ext * dt < vec3<f32>(1e-4));
        color += seen * scattered * through;
        seen *= step;
    }
    if ground >= 0.0 {
        let n = normalize(p0 + d * ground);
        let mu_sun = dot(n, sky.sun.xyz);
        let mu_moon = dot(n, sky.moon.xyz);
        let lit = light_at(GROUND, mu_sun) * sky.sun.w * max(mu_sun, 0.0)
            + light_at(GROUND, mu_moon) * sky.moon.w * max(mu_moon, 0.0);
        color += seen * lit * GROUND_ALBEDO / PI;
    }
    return color + AIRGLOW;
}

// Hillaire's sky view mapping: azimuth across, zenith angle down, with texels gathered at the
// horizon, where the sky changes fastest.
fn view_zenith(v: f32) -> f32 {
    let zh = horizon_zenith(observer_radius());
    if v < 0.5 {
        let c = 1.0 - 2.0 * v;
        return zh * (1.0 - c * c);
    }
    let c = 2.0 * v - 1.0;
    return zh + (PI - zh) * c * c;
}

fn view_v(zenith: f32) -> f32 {
    let zh = horizon_zenith(observer_radius());
    if zenith < zh {
        return 0.5 * (1.0 - sqrt(max(1.0 - zenith / zh, 0.0)));
    }
    return 0.5 + 0.5 * sqrt(clamp((zenith - zh) / (PI - zh), 0.0, 1.0));
}

@compute @workgroup_size(8, 8)
fn sky_view_table(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(view_out);
    if id.x >= size.x || id.y >= size.y {
        return;
    }
    let azimuth = (f32(id.x) + 0.5) / f32(size.x) * 2.0 * PI;
    let zenith = view_zenith(f32(id.y) / f32(size.y - 1u));
    let color = min(radiance(direction(azimuth, zenith)), vec3<f32>(MAX_RADIANCE));
    textureStore(view_out, id.xy, vec4<f32>(color, 1.0));
}

// A disc's offset from its center, in units of its radius, on axes perpendicular to it.
fn disc_offset(d: vec3<f32>, center: vec3<f32>, radius: f32) -> vec2<f32> {
    var side = cross(center, vec3<f32>(0.0, 1.0, 0.0));
    if dot(side, side) < 1e-8 {
        side = vec3<f32>(1.0, 0.0, 0.0);
    }
    let right = normalize(side);
    let up = cross(right, center);
    return vec2<f32>(dot(d, right), dot(d, up)) / sin(radius);
}

// The camera's ray through a point of the image, not normalized: its length is the distance
// along it per meter of view depth.
fn view_ray(uv: vec2<f32>) -> vec3<f32> {
    let ndc = uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    return sky.forward.xyz + sky.right.xyz * ndc.x + sky.up.xyz * ndc.y;
}

// The sky's radiance in direction d, without the discs.
fn sky_color(d: vec3<f32>) -> vec3<f32> {
    let azimuth = atan2(d.x, -d.z) / (2.0 * PI);
    let zenith = acos(clamp(d.y, -1.0, 1.0));
    return textureSampleLevel(sky_view, around, vec2<f32>(azimuth, view_v(zenith)), 0.0).rgb;
}

@fragment
fn sky_pass(in: Fullscreen) -> @location(0) vec4<f32> {
    let d = normalize(view_ray(in.uv));
    var color = sky_color(d);

    let r0 = observer_radius();
    if to_ground(r0, d.y) < 0.0 {
        let seen = light_at(r0, d.y);
        if dot(d, sky.sun.xyz) > cos(SUN_RADIUS) {
            color += seen * SUN_DISC;
        }
        if dot(d, sky.moon.xyz) > cos(MOON_RADIUS) {
            // The lit part of a sphere whose light turns from behind the viewer (full) to
            // behind the moon (new) over the moon's cycle.
            let o = disc_offset(d, sky.moon.xyz, MOON_RADIUS);
            let z = sqrt(max(1.0 - dot(o, o), 0.0));
            let phase = 2.0 * PI * sky.observer.z;
            if o.x * sin(phase) + z * cos(phase) > 0.0 {
                color += seen * MOON_DISC;
            }
        }
    }
    return vec4<f32>(min(color, vec3<f32>(MAX_RADIANCE)), 1.0);
}

// Distance fog and the weather's fog over the geometry: the sky behind a pixel, with the fog's
// opacity as alpha, which the pipeline blends over the shaded image. Distance fog rises from
// FOG_START of the view distance to full at it, so geometry there is the sky's own color and
// the loaded set's edge never shows (ENG-REN-070).
@fragment
fn fog_pass(in: Fullscreen) -> @location(0) vec4<f32> {
    let z = textureLoad(depth, vec2<i32>(in.position.xy), 0);
    if z <= 0.0 {
        discard;
    }
    let ray = view_ray(in.uv);
    let distance = sky.fog.w / (z + sky.fog.z) * length(ray);
    var clear = exp(-max(sky.fog.y, 0.0) * distance);
    let edge = sky.fog.x;
    if edge > 0.0 {
        clear *= 1.0 - smoothstep(FOG_START * edge, edge, distance);
    }
    if clear >= 1.0 {
        discard;
    }
    let color = min(sky_color(normalize(ray)), vec3<f32>(MAX_RADIANCE));
    return vec4<f32>(color, 1.0 - clear);
}

// The sky cubemap of sky reflections (ENG-REN, Lighting): each dispatch fills one mip level of
// some faces with the sky's radiance, without the discs, whose light the directional light's
// BRDF already gives. Level 0 holds the sky as it is; each further level is prefiltered for
// the roughness cube_level.y by GGX importance sampling with the view along the normal, as the
// split-sum approximation assumes.
@group(0) @binding(8) var cube_out: texture_storage_2d_array<rgba16float, write>;
// x: the first face the dispatch fills, y: the level's roughness, z: the samples per texel.
@group(0) @binding(9) var<uniform> cube_level: vec4<f32>;

// The direction through a point of a cube face, uv in [0, 1] from the face's top left, by the
// face order and orientation that texture_cube samples with.
fn cube_direction(face: u32, uv: vec2<f32>) -> vec3<f32> {
    let s = uv.x * 2.0 - 1.0;
    let t = uv.y * 2.0 - 1.0;
    switch face {
        case 0u: { return normalize(vec3<f32>(1.0, -t, -s)); }
        case 1u: { return normalize(vec3<f32>(-1.0, -t, s)); }
        case 2u: { return normalize(vec3<f32>(s, 1.0, t)); }
        case 3u: { return normalize(vec3<f32>(s, -1.0, -t)); }
        case 4u: { return normalize(vec3<f32>(s, -t, 1.0)); }
        default: { return normalize(vec3<f32>(-s, -t, -1.0)); }
    }
}

fn hammersley(i: u32, n: u32) -> vec2<f32> {
    return vec2<f32>(f32(i) / f32(n), f32(reverseBits(i)) * 2.3283064365386963e-10);
}

@compute @workgroup_size(8, 8)
fn sky_cube(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(cube_out);
    if id.x >= size.x || id.y >= size.y {
        return;
    }
    let face = u32(cube_level.x) + id.z;
    let n = cube_direction(face, (vec2<f32>(id.xy) + 0.5) / vec2<f32>(size));
    let samples = u32(cube_level.z);
    var color = vec3<f32>(0.0);
    if samples <= 1u {
        color = sky_color(n);
    } else {
        let alpha = cube_level.y * cube_level.y;
        let a2 = alpha * alpha;
        var up = vec3<f32>(0.0, 0.0, 1.0);
        if abs(n.z) > 0.999 {
            up = vec3<f32>(1.0, 0.0, 0.0);
        }
        let tx = normalize(cross(up, n));
        let ty = cross(n, tx);
        var weight = 0.0;
        for (var i = 0u; i < samples; i++) {
            let xi = hammersley(i, samples);
            let phi = 2.0 * PI * xi.x;
            let cos_t = sqrt((1.0 - xi.y) / (1.0 + (a2 - 1.0) * xi.y));
            let sin_t = sqrt(max(1.0 - cos_t * cos_t, 0.0));
            let h = (tx * cos(phi) + ty * sin(phi)) * sin_t + n * cos_t;
            let l = 2.0 * dot(n, h) * h - n;
            let n_l = dot(n, l);
            if n_l > 0.0 {
                color += sky_color(l) * n_l;
                weight += n_l;
            }
        }
        color /= max(weight, 1e-4);
    }
    textureStore(cube_out, vec2<i32>(id.xy), i32(face), vec4<f32>(min(color, vec3<f32>(MAX_RADIANCE)), 1.0));
}
