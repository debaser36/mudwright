// AMD FidelityFX Super Resolution 1 (FSR 1) in WGSL (ENG-REN, Presentation): EASU upscales
// the post-processed image to the output size, and RCAS sharpens the upscaled image. The port
// keeps FSR 1's 32-bit math. Its approximate reciprocals and square roots become exact ones,
// its gathers become loads that clamp at the image's edges, as its clamping sampler does, and
// the divisions that FSR 1 lets reach infinity are selected around.
//
// Ported from ffx_fsr1.h, which carries this notice:
//
// Copyright (c) 2021 Advanced Micro Devices, Inc. All rights reserved.
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.

// EASU's source, or RCAS's: an image that holds sRGB-encoded values.
@group(0) @binding(0) var source: texture_2d<f32>;

// RCAS's sharpness: 2 to the power of minus 0.2 stops, FSR 1's usual setting.
const SHARPNESS: f32 = 0.87055056;
// The limit of RCAS's negative lobe, 1/4 - 1/16.
const RCAS_LIMIT: f32 = 0.1875;

// The texel at `p`, clamped into the image.
fn load(p: vec2<i32>) -> vec3<f32> {
    let last = vec2<i32>(textureDimensions(source)) - 1;
    return textureLoad(source, clamp(p, vec2<i32>(0), last), 0).rgb;
}

// FSR 1's approximate luma, times 2.
fn luma(c: vec3<f32>) -> f32 {
    return c.b * 0.5 + (c.r * 0.5 + c.g);
}

// The edge length along one axis: the gradient across `c` against the larger one-sided
// difference, which turns a gradient reversal into 0.
fn edge_length(across: f32, one_side: f32) -> f32 {
    if one_side <= 0.0 {
        return 0.0;
    }
    let l = saturate(abs(across) / one_side);
    return l * l;
}

// One bilinear corner's share, by weight `w`, of the edge direction (xy) and length (z), from
// the luma of the cross around it:
//    a
//  b c d
//    e
fn easu_set(w: f32, a: f32, b: f32, c: f32, d: f32, e: f32) -> vec3<f32> {
    let len_x = edge_length(d - b, max(abs(d - c), abs(c - b)));
    let len_y = edge_length(e - a, max(abs(e - c), abs(c - a)));
    return vec3<f32>(d - b, e - a, len_x + len_y) * w;
}

// One tap of EASU's kernel at offset `off` from the output pixel, in texels: an approximate
// Lanczos 2, rotated along the edge and stretched by `len`, weighting color `c` (rgb) and the
// weight (a).
fn easu_tap(
    off: vec2<f32>,
    dir: vec2<f32>,
    len: vec2<f32>,
    lob: f32,
    clp: f32,
    c: vec3<f32>,
) -> vec4<f32> {
    let v = vec2<f32>(off.x * dir.x + off.y * dir.y, off.x * -dir.y + off.y * dir.x) * len;
    let d2 = min(dot(v, v), clp);
    var wb = 2.0 / 5.0 * d2 - 1.0;
    var wa = lob * d2 - 1.0;
    wb *= wb;
    wa *= wa;
    wb = 25.0 / 16.0 * wb - (25.0 / 16.0 - 1.0);
    let w = wb * wa;
    return vec4<f32>(c * w, w);
}

// Edge-adaptive spatial upsampling: draws the output size, reading the render size.
@fragment
fn easu(in: Fullscreen) -> @location(0) vec4<f32> {
    // The output pixel's center in the source, in texels from the first texel's center.
    let position = in.uv * vec2<f32>(textureDimensions(source)) - 0.5;
    let fp = floor(position);
    let pp = position - fp;
    let at = vec2<i32>(fp);
    // The 12 taps around the position, which lies between f, g, j, and k:
    //    b c
    //  e f g h
    //  i j k l
    //    n o
    let b = load(at + vec2<i32>(0, -1));
    let c = load(at + vec2<i32>(1, -1));
    let e = load(at + vec2<i32>(-1, 0));
    let f = load(at);
    let g = load(at + vec2<i32>(1, 0));
    let h = load(at + vec2<i32>(2, 0));
    let i = load(at + vec2<i32>(-1, 1));
    let j = load(at + vec2<i32>(0, 1));
    let k = load(at + vec2<i32>(1, 1));
    let l = load(at + vec2<i32>(2, 1));
    let n = load(at + vec2<i32>(0, 2));
    let o = load(at + vec2<i32>(1, 2));
    let bl = luma(b);
    let cl = luma(c);
    let el = luma(e);
    let fl = luma(f);
    let gl = luma(g);
    let hl = luma(h);
    let il = luma(i);
    let jl = luma(j);
    let kl = luma(k);
    let ll = luma(l);
    let nl = luma(n);
    let ol = luma(o);

    // The edge's direction and length, bilinearly from the crosses around f, g, j, and k.
    var sum = easu_set((1.0 - pp.x) * (1.0 - pp.y), bl, el, fl, gl, jl);
    sum += easu_set(pp.x * (1.0 - pp.y), cl, fl, gl, hl, kl);
    sum += easu_set((1.0 - pp.x) * pp.y, fl, il, jl, kl, nl);
    sum += easu_set(pp.x * pp.y, gl, jl, kl, ll, ol);
    let dir2 = dot(sum.xy, sum.xy);
    let no_edge = dir2 < 1.0 / 32768.0;
    let dir = select(sum.xy * inverseSqrt(dir2), vec2<f32>(1.0, sum.y), no_edge);
    // From {0 to 2} to {0 to 1}, shaped with a square.
    var len = sum.z * 0.5;
    len *= len;
    // Stretches the kernel from 1 along an axis to sqrt(2) on a diagonal.
    let stretch = dot(dir, dir) / max(abs(dir.x), abs(dir.y));
    // The kernel's lengths after rotation: x from 1 to the stretch, y from 1 to 0.5 on edges.
    let len2 = vec2<f32>(1.0 + (stretch - 1.0) * len, 1.0 - 0.5 * len);
    // The window: from +/- sqrt(2) to slightly beyond 2 on edges.
    let lob = 0.5 + ((1.0 / 4.0 - 0.04) - 0.5) * len;
    let clp = 1.0 / lob;

    var acc = easu_tap(vec2<f32>(0.0, -1.0) - pp, dir, len2, lob, clp, b);
    acc += easu_tap(vec2<f32>(1.0, -1.0) - pp, dir, len2, lob, clp, c);
    acc += easu_tap(vec2<f32>(-1.0, 1.0) - pp, dir, len2, lob, clp, i);
    acc += easu_tap(vec2<f32>(0.0, 1.0) - pp, dir, len2, lob, clp, j);
    acc += easu_tap(vec2<f32>(0.0, 0.0) - pp, dir, len2, lob, clp, f);
    acc += easu_tap(vec2<f32>(-1.0, 0.0) - pp, dir, len2, lob, clp, e);
    acc += easu_tap(vec2<f32>(1.0, 1.0) - pp, dir, len2, lob, clp, k);
    acc += easu_tap(vec2<f32>(2.0, 1.0) - pp, dir, len2, lob, clp, l);
    acc += easu_tap(vec2<f32>(2.0, 0.0) - pp, dir, len2, lob, clp, h);
    acc += easu_tap(vec2<f32>(1.0, 0.0) - pp, dir, len2, lob, clp, g);
    acc += easu_tap(vec2<f32>(1.0, 2.0) - pp, dir, len2, lob, clp, o);
    acc += easu_tap(vec2<f32>(0.0, 2.0) - pp, dir, len2, lob, clp, n);
    // Normalizes, and keeps the result within the four nearest texels, so it doesn't ring.
    let lo = min(min(f, g), min(j, k));
    let hi = max(max(f, g), max(j, k));
    return vec4<f32>(min(hi, max(lo, acc.rgb / acc.a)), 1.0);
}

// Robust contrast-adaptive sharpening: draws the output size, reading EASU's image.
@fragment
fn rcas(in: Fullscreen) -> @location(0) vec4<f32> {
    let at = vec2<i32>(in.position.xy);
    //    b
    //  d e f
    //    h
    let b = load(at + vec2<i32>(0, -1));
    let d = load(at + vec2<i32>(-1, 0));
    let e = load(at);
    let f = load(at + vec2<i32>(1, 0));
    let h = load(at + vec2<i32>(0, 1));
    let lo = min(min(b, d), min(f, h));
    let hi = max(max(b, d), max(f, h));
    // The lobe each channel takes before the result clips below 0 or above 1. A channel at 0
    // all around has no limit below, and one at 1 all around none above, as FSR 1's
    // divisions by zero give there.
    let hit_min = min(lo, e) / (4.0 * hi);
    let hit_max = (1.0 - max(hi, e)) / (4.0 * lo - 4.0);
    var lobes = max(-hit_min, hit_max);
    lobes = select(lobes, hit_max, hi <= vec3<f32>(0.0));
    lobes = select(lobes, -hit_min, lo >= vec3<f32>(1.0));
    let peak = max(lobes.r, max(lobes.g, lobes.b));
    let lobe = max(-RCAS_LIMIT, min(peak, 0.0)) * SHARPNESS;
    return vec4<f32>((lobe * (b + d + f + h) + e) / (4.0 * lobe + 1.0), 1.0);
}
