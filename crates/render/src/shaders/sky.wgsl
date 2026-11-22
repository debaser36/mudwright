// The procedural sky (ENG-REN, Sky and weather): single scattering in an Earth-like atmosphere,
// after Hillaire 2020 without its multiple-scattering term. A transmittance table, computed when
// the haze changes, gives the light that reaches a point from the top of the atmosphere; a sky
// view table, computed each frame, holds the sky's radiance around the camera by azimuth and
// zenith angle; the sky pass draws it where the prepass left no geometry, with the sun's and the
// moon's discs, the stars, and the cloud layer. The fog pass then blends geometry toward the sky
// behind it by distance fog and the weather's fog density. Distances are in kilometers, radiance
// in cd/m², illuminance in lux, except the fog's distances, which are in meters.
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
// The cloud layer: a shell around the planet at this altitude, on which the cloud texture
// repeats every CLOUD_TILE.
const CLOUD_HEIGHT: f32 = 1.5;
const CLOUD_TILE: f32 = 4.0;
// The range of texture values over which a cloud's edge goes from clear to opaque.
const CLOUD_SOFTNESS: f32 = 0.25;
// The distance over which a cloud's color fades toward the sky behind it by a factor of e.
const CLOUD_FADE: f32 = 40.0;
const CLOUD_ALBEDO: f32 = 0.8;
// The share of the light on a cloud's top that reaches its underside where it is opaque.
const CLOUD_THROUGH: f32 = 0.3;
// The luminance at the center of a star of value 1, and a star's radius in pixels.
const STAR_LUMINANCE: f32 = 1.0;
const STAR_PIXELS: f32 = 2.0;
// Sky ambient's samples: a grid of this side over the upper hemisphere.
const AMBIENT_SIDE: u32 = 16u;
const AMBIENT_THREADS: u32 = 64u;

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
    // xy: the cloud texture's coordinates under the camera, from its position and the wind's
    // scroll, z: the cloud cover, w: the angle a pixel of the image spans, in radians.
    clouds: vec4<f32>,
    // The rotation from the region's directions to the star texture's, by columns.
    star_x: vec4<f32>,
    star_y: vec4<f32>,
    star_z: vec4<f32>,
}

@group(0) @binding(0) var<uniform> sky: Sky;
@group(0) @binding(1) var transmittance_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(2) var transmittance: texture_2d<f32>;
@group(0) @binding(3) var clamped: sampler;
@group(0) @binding(4) var view_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(5) var sky_view: texture_2d<f32>;
@group(0) @binding(6) var around: sampler;
@group(0) @binding(7) var depth: texture_depth_2d;
// The cloud texture, whose red channel is the cloud density, and the star texture.
@group(0) @binding(10) var cloud_texture: texture_2d<f32>;
@group(0) @binding(11) var star_texture: texture_2d<f32>;
@group(0) @binding(12) var tiled: sampler;
@group(0) @binding(13) var<storage, read_write> ambient_out: vec4<f32>;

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

// The cloud layer in direction d: its radiance, and its opacity as alpha. `pixel` is the angle
// one texel of the target spans, which picks the cloud texture's level. The cover sets the
// density above which the layer is cloud: none at cover 0, all of it at 1. A cloud is lit on
// its top by the bodies through the atmosphere and by the sky's zenith, and passes less of that
// light to its underside the more opaque it is. With distance its color fades toward the sky
// behind it, as the air between scatters, so clouds blend into the sky toward the horizon.
fn clouds(d: vec3<f32>, pixel: f32) -> vec4<f32> {
    let cover = sky.clouds.z;
    let r0 = observer_radius();
    let shell = GROUND + CLOUD_HEIGHT;
    if cover <= 0.0 || r0 >= shell || to_ground(r0, d.y) >= 0.0 {
        return vec4<f32>(0.0);
    }
    let t = -r0 * d.y + sqrt(max(r0 * r0 * d.y * d.y - above(r0, shell), 0.0));
    let p = vec3<f32>(0.0, r0, 0.0) + d * t;
    let up = p / length(p);
    let size = vec2<f32>(textureDimensions(cloud_texture));
    // A pixel's footprint on the shell in texels, larger where the ray meets it at a slant.
    let footprint = t * pixel / max(dot(d, up), 0.05) / CLOUD_TILE * size.x;
    let level = log2(max(footprint, 1.0));
    let uv = p.xz / CLOUD_TILE + sky.clouds.xy;
    let density = textureSampleLevel(cloud_texture, tiled, uv, level).r;
    let alpha = clamp((density - 1.0 + cover * (1.0 + CLOUD_SOFTNESS)) / CLOUD_SOFTNESS, 0.0, 1.0);
    let mu_sun = dot(up, sky.sun.xyz);
    let mu_moon = dot(up, sky.moon.xyz);
    let lit = light_at(shell, mu_sun) * sky.sun.w * max(mu_sun, 0.0)
        + light_at(shell, mu_moon) * sky.moon.w * max(mu_moon, 0.0)
        + sky_color(vec3<f32>(0.0, 1.0, 0.0)) * PI;
    let color = lit * CLOUD_ALBEDO / PI * mix(1.0, CLOUD_THROUGH, alpha);
    return vec4<f32>(mix(sky_color(d), color, exp(-t / CLOUD_FADE)), alpha);
}

// The sky's radiance in direction d with the cloud layer, without the discs and the stars.
fn cloudy_sky(d: vec3<f32>, pixel: f32) -> vec3<f32> {
    let c = clouds(d, pixel);
    return mix(sky_color(d), c.rgb, c.a);
}

// The stars in direction d. The star texture maps the star sphere by azimuth across and zenith
// angle down, its pole on the axis the stars turn about. Each texel is a star at its center, a
// disc of STAR_PIXELS pixels' radius whatever the texture's resolution, so stars stay points. Where
// a level's texels are less than a star's diameter high, a coarser level is read, whose texel
// stands for the stars of the finer texels it covers, with their summed value, so that the stars'
// light holds steady as they turn at any image size.
fn stars(d: vec3<f32>) -> vec3<f32> {
    let s = normalize(mat3x3<f32>(sky.star_x.xyz, sky.star_y.xyz, sky.star_z.xyz) * d);
    let radius = STAR_PIXELS * sky.clouds.w;
    let rows = f32(textureDimensions(star_texture).y);
    let coarser = ceil(log2(max(2.0 * radius * rows / PI, 1.0)));
    let level = u32(min(coarser, f32(textureNumLevels(star_texture) - 1u)));
    let size = vec2<f32>(textureDimensions(star_texture, level));
    let uv = vec2<f32>(fract(atan2(s.x, -s.z) / (2.0 * PI)), acos(clamp(s.y, -1.0, 1.0)) / PI);
    let texel = min(floor(uv * size), size - 1.0);
    let center = (texel + 0.5) / size;
    let away = length(s - direction(center.x * 2.0 * PI, center.y * PI)) / radius;
    let weight = max(1.0 - away * away, 0.0);
    let value = textureLoad(star_texture, vec2<i32>(texel), i32(level)).rgb * exp2(2.0 * f32(level));
    return value * STAR_LUMINANCE * weight * weight;
}

@fragment
fn sky_pass(in: Fullscreen) -> @location(0) vec4<f32> {
    let d = normalize(view_ray(in.uv));
    var color = sky_color(d);

    let r0 = observer_radius();
    if to_ground(r0, d.y) < 0.0 {
        let seen = light_at(r0, d.y);
        color += seen * stars(d);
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
    // The clouds cover the stars and the discs.
    let c = clouds(d, sky.clouds.w);
    color = mix(color, c.rgb, c.a);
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
    let color = min(cloudy_sky(normalize(ray), sky.clouds.w), vec3<f32>(MAX_RADIANCE));
    return vec4<f32>(color, 1.0 - clear);
}

// The sky cubemap of sky reflections (ENG-REN, Lighting): each dispatch fills one mip level of
// some faces with the sky's radiance and the cloud layer, without the stars and the discs, whose
// light the directional light's BRDF already gives. Level 0 holds the sky as it is; each further level is prefiltered for
// the roughness cube_level.y by GGX importance sampling with the view along the normal, as the
// split-sum approximation assumes.
@group(0) @binding(8) var cube_out: texture_storage_2d_array<rgba16float, write>;
// x: the first face the dispatch fills, y: the level's roughness, z: the samples per texel,
// w: the angle a texel of the level spans.
@group(0) @binding(9) var<uniform> cube_level: vec4<f32>;

// The radiance the sky cubemap is filled with in direction d (cube.wgsl).
fn cube_source(d: vec3<f32>) -> vec3<f32> {
    return cloudy_sky(d, cube_level.w);
}

@compute @workgroup_size(8, 8)
fn sky_cube(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(cube_out);
    if id.x >= size.x || id.y >= size.y {
        return;
    }
    let face = u32(cube_level.x) + id.z;
    let n = cube_direction(face, (vec2<f32>(id.xy) + 0.5) / vec2<f32>(size));
    let color = prefiltered(n, cube_level.y, u32(cube_level.z));
    textureStore(cube_out, vec2<i32>(id.xy), i32(face), vec4<f32>(min(color, vec3<f32>(MAX_RADIANCE)), 1.0));
}

// Sky ambient (ENG-REN, Lighting): the irradiance of the sky, clouds included, on a horizontal
// surface. The samples are cosine-weighted over the upper hemisphere, so the irradiance is π
// times their mean radiance. One workgroup sums them.
var<workgroup> partial: array<vec3<f32>, AMBIENT_THREADS>;

@compute @workgroup_size(AMBIENT_THREADS)
fn sky_ambient(@builtin(local_invocation_index) i: u32) {
    let count = AMBIENT_SIDE * AMBIENT_SIDE;
    // The angle each sample stands for, which picks a blurred level of the cloud texture.
    let spread = sqrt(2.0 * PI / f32(count));
    var sum = vec3<f32>(0.0);
    for (var k = i; k < count; k += AMBIENT_THREADS) {
        let u = (vec2<f32>(f32(k % AMBIENT_SIDE), f32(k / AMBIENT_SIDE)) + 0.5) / f32(AMBIENT_SIDE);
        let r = sqrt(u.x);
        let phi = 2.0 * PI * u.y;
        let d = vec3<f32>(r * cos(phi), sqrt(1.0 - u.x), r * sin(phi));
        sum += min(cloudy_sky(d, spread), vec3<f32>(MAX_RADIANCE));
    }
    partial[i] = sum;
    workgroupBarrier();
    for (var stride = AMBIENT_THREADS / 2u; stride > 0u; stride /= 2u) {
        if i < stride {
            partial[i] += partial[i + stride];
        }
        workgroupBarrier();
    }
    if i == 0u {
        ambient_out = vec4<f32>(partial[0] * PI / f32(count), 0.0);
    }
}
