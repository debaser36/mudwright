// Vegetation's sway in the wind (ENG-REN, Materials), shared by the main view's passes and
// the shadow maps, so shadows sway with the leaves. Its oscillations complete whole cycles in
// crate::WIND_PERIOD, where the sway clock wraps.

const TAU: f32 = 6.2831853;
// How far a vertex of sway weight 1 bends at most, in meters per meter per second of wind.
const SWAY_PER_WIND: f32 = 0.02;

// Where a vertex at world position `p` with sway weight `weight` is under `wind`: xy the
// wind's horizontal direction as world x and z, z its strength in meters per second, w the
// sway clock in seconds. `origin` is the instance's origin, which sets the phase, so that
// neighboring plants don't sway in step. A weight of 0 stays at `p`.
fn sway(p: vec3<f32>, origin: vec3<f32>, weight: f32, wind: vec4<f32>) -> vec3<f32> {
    if weight <= 0.0 || wind.z <= 0.0 {
        return p;
    }
    let phase = dot(origin.xz, vec2<f32>(0.37, 0.23));
    let local = p - origin;
    // The whole plant bends with the wind's gusts; leaves flutter faster on top of that.
    let bend = 0.75 + 0.25 * sin(TAU * 0.5 * wind.w + phase);
    let flutter = 0.1 * weight
        * sin(TAU * 1.25 * wind.w + 1.7 * phase + 2.0 * (local.x + local.y + local.z));
    let amount = SWAY_PER_WIND * wind.z * weight * weight * (bend + flutter);
    return p + vec3<f32>(wind.x, 0.0, wind.y) * amount;
}
