//! Block compression encoders for the texture cooker: BC7 (mode 6), BC5, and BC4
//! (ENG-REN, Asset kinds). Each encodes a level of RGBA8 texels in 4×4 blocks, row by row;
//! a block reaching past the level's edge repeats the edge texels.

/// BC7's 4-bit interpolation weights, out of 64.
pub(crate) const BC7_WEIGHTS: [u32; 16] =
    [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];

/// The 16 texels of the block at block column `bx`, row `by`.
fn block(texels: &[[u8; 4]], width: u32, height: u32, bx: u32, by: u32) -> [[u8; 4]; 16] {
    let mut out = [[0; 4]; 16];
    for (i, t) in out.iter_mut().enumerate() {
        let x = (bx * 4 + i as u32 % 4).min(width - 1);
        let y = (by * 4 + i as u32 / 4).min(height - 1);
        *t = texels[(y * width + x) as usize];
    }
    out
}

/// Encodes a level block by block with `encode`, which writes one block's bytes.
fn encode_level(
    texels: &[[u8; 4]],
    width: u32,
    height: u32,
    block_bytes: usize,
    encode: impl Fn(&[[u8; 4]; 16], &mut Vec<u8>),
) -> Vec<u8> {
    let (bw, bh) = (width.div_ceil(4), height.div_ceil(4));
    let mut out = Vec::with_capacity(bw as usize * bh as usize * block_bytes);
    for by in 0..bh {
        for bx in 0..bw {
            encode(&block(texels, width, height, bx, by), &mut out);
        }
    }
    out
}

/// BC7 in mode 6 for every block: one RGBA line with 16 steps.
pub(crate) fn bc7(texels: &[[u8; 4]], width: u32, height: u32) -> Vec<u8> {
    encode_level(texels, width, height, 16, |b, out| {
        out.extend_from_slice(&bc7_block(b));
    })
}

/// BC4 of the red channel.
pub(crate) fn bc4(texels: &[[u8; 4]], width: u32, height: u32) -> Vec<u8> {
    encode_level(texels, width, height, 8, |b, out| {
        out.extend_from_slice(&bc4_block(&b.map(|t| t[0])));
    })
}

/// BC5: BC4 of the red channel, then of the green channel.
pub(crate) fn bc5(texels: &[[u8; 4]], width: u32, height: u32) -> Vec<u8> {
    encode_level(texels, width, height, 16, |b, out| {
        out.extend_from_slice(&bc4_block(&b.map(|t| t[0])));
        out.extend_from_slice(&bc4_block(&b.map(|t| t[1])));
    })
}

/// One BC4 block: the extremes as endpoints with 8 steps between them, each value at its
/// nearest step.
fn bc4_block(v: &[u8; 16]) -> [u8; 8] {
    let (lo, hi) = (
        v.iter().copied().min().unwrap_or(0),
        v.iter().copied().max().unwrap_or(0),
    );
    let mut out = [0; 8];
    out[0] = hi;
    out[1] = lo;
    if hi == lo {
        return out;
    }
    let palette = bc4_palette(hi, lo);
    let mut bits = 0u64;
    for (i, &x) in v.iter().enumerate() {
        let index = (0..8)
            .min_by_key(|&k| (i32::from(palette[k]) - i32::from(x)).abs())
            .unwrap_or(0);
        bits |= (index as u64) << (3 * i);
    }
    out[2..].copy_from_slice(&bits.to_le_bytes()[..6]);
    out
}

/// BC4's eight values for endpoints `r0 > r1`.
pub(crate) fn bc4_palette(r0: u8, r1: u8) -> [u8; 8] {
    let (a, b) = (u32::from(r0), u32::from(r1));
    let mut p = [r0, r1, 0, 0, 0, 0, 0, 0];
    for (k, v) in p.iter_mut().enumerate().skip(2) {
        let k = k as u32;
        *v = (((8 - k) * a + (k - 1) * b + 3) / 7) as u8;
    }
    p
}

/// One BC7 mode 6 block. The endpoints start at the extremes along the block's principal
/// axis and are refitted twice by least squares to the chosen steps.
fn bc7_block(texels: &[[u8; 4]; 16]) -> [u8; 16] {
    // The inner loops are written out: cooks also run in development builds, which optimize
    // closures and iterators little.
    let px: [[f32; 4]; 16] = texels.map(|t| t.map(f32::from));
    let mean = px.iter().fold([0.0f32; 4], |mut m, p| {
        for c in 0..4 {
            m[c] += p[c] / 16.0;
        }
        m
    });
    let axis = principal_axis(&px, mean);
    let project = |p: &[f32; 4]| (0..4).map(|c| (p[c] - mean[c]) * axis[c]).sum::<f32>();
    let (mut tmin, mut tmax) = (f32::MAX, f32::MIN);
    for p in &px {
        let t = project(p);
        tmin = tmin.min(t);
        tmax = tmax.max(t);
    }
    let mut e0: [f32; 4] = std::array::from_fn(|c| mean[c] + axis[c] * tmin);
    let mut e1: [f32; 4] = std::array::from_fn(|c| mean[c] + axis[c] * tmax);
    let mut best = quantize(e0, e1, texels);
    for _ in 0..2 {
        if best.error == 0 {
            break;
        }
        let Some((r0, r1)) = refit(&px, &best.indices) else {
            break;
        };
        (e0, e1) = (r0, r1);
        let next = quantize(e0, e1, texels);
        if next.error < best.error {
            best = next;
        } else {
            break;
        }
    }
    pack_mode6(best)
}

/// The direction of most variance of the block's texels around `mean`, by power iteration;
/// the diagonal for a block of one color.
fn principal_axis(px: &[[f32; 4]], mean: [f32; 4]) -> [f32; 4] {
    let mut cov = [[0.0f32; 4]; 4];
    for p in px {
        let d: [f32; 4] = [
            p[0] - mean[0],
            p[1] - mean[1],
            p[2] - mean[2],
            p[3] - mean[3],
        ];
        for (row, di) in cov.iter_mut().zip(d) {
            for (v, dj) in row.iter_mut().zip(d) {
                *v += di * dj;
            }
        }
    }
    let mut v = [1.0f32, 1.0, 1.0, 1.0];
    for _ in 0..8 {
        let dot = |r: &[f32; 4]| r[0] * v[0] + r[1] * v[1] + r[2] * v[2] + r[3] * v[3];
        let n = [dot(&cov[0]), dot(&cov[1]), dot(&cov[2]), dot(&cov[3])];
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2] + n[3] * n[3]).sqrt();
        if len < 1e-6 {
            return [0.5; 4];
        }
        v = [n[0] / len, n[1] / len, n[2] / len, n[3] / len];
    }
    v
}

/// Mode 6 endpoints and indices with their squared error.
struct Mode6 {
    /// The 7-bit endpoints RGBA.
    q: [[u8; 4]; 2],
    /// The p-bit of each endpoint.
    p: [u8; 2],
    indices: [u8; 16],
    error: u32,
}

/// Quantizes the endpoints with each endpoint's better p-bit, and picks each texel's step.
fn quantize(e0: [f32; 4], e1: [f32; 4], texels: &[[u8; 4]; 16]) -> Mode6 {
    let endpoint = |e: [f32; 4]| {
        let options = [0u8, 1].map(|p| {
            let q = e.map(|v| ((v - f32::from(p)) / 2.0).round().clamp(0.0, 127.0) as u8);
            let err: f32 = (0..4)
                .map(|c| (f32::from(q[c] * 2 + p) - e[c]).powi(2))
                .sum();
            (q, p, err)
        });
        if options[1].2 < options[0].2 {
            (options[1].0, options[1].1)
        } else {
            (options[0].0, options[0].1)
        }
    };
    let (q0, p0) = endpoint(e0);
    let (q1, p1) = endpoint(e1);
    let a = q0.map(|q| u32::from(q * 2 + p0));
    let b = q1.map(|q| u32::from(q * 2 + p1));
    let mut palette = [[0u32; 4]; 16];
    for (step, &w) in palette.iter_mut().zip(&BC7_WEIGHTS) {
        for c in 0..4 {
            step[c] = bc7_lerp(a[c], b[c], w);
        }
    }
    let mut indices = [0u8; 16];
    let mut error = 0;
    for (i, t) in texels.iter().enumerate() {
        let t = [
            i32::from(t[0]),
            i32::from(t[1]),
            i32::from(t[2]),
            i32::from(t[3]),
        ];
        let (mut best, mut least) = (0, u32::MAX);
        for (k, step) in palette.iter().enumerate() {
            let d = [
                step[0] as i32 - t[0],
                step[1] as i32 - t[1],
                step[2] as i32 - t[2],
                step[3] as i32 - t[3],
            ];
            let e = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2] + d[3] * d[3]) as u32;
            if e < least {
                (best, least) = (k, e);
            }
        }
        indices[i] = best as u8;
        error += least;
    }
    Mode6 {
        q: [q0, q1],
        p: [p0, p1],
        indices,
        error,
    }
}

/// BC7's interpolation between 8-bit endpoints.
pub(crate) fn bc7_lerp(a: u32, b: u32, w: u32) -> u32 {
    ((64 - w) * a + w * b + 32) >> 6
}

/// The least-squares endpoints for fixed steps, or `None` when every texel has one step.
fn refit(px: &[[f32; 4]], indices: &[u8; 16]) -> Option<([f32; 4], [f32; 4])> {
    let (mut aa, mut ab, mut bb) = (0.0f32, 0.0f32, 0.0f32);
    let mut ax = [0.0f32; 4];
    let mut bx = [0.0f32; 4];
    for (p, &k) in px.iter().zip(indices) {
        let t = BC7_WEIGHTS[usize::from(k)] as f32 / 64.0;
        let (a, b) = (1.0 - t, t);
        aa += a * a;
        ab += a * b;
        bb += b * b;
        for c in 0..4 {
            ax[c] += a * p[c];
            bx[c] += b * p[c];
        }
    }
    let det = aa * bb - ab * ab;
    if det.abs() < 1e-6 {
        return None;
    }
    let e0 = std::array::from_fn(|c| ((bb * ax[c] - ab * bx[c]) / det).clamp(0.0, 255.0));
    let e1 = std::array::from_fn(|c| ((aa * bx[c] - ab * ax[c]) / det).clamp(0.0, 255.0));
    Some((e0, e1))
}

/// Writes a mode 6 block, swapping the endpoints first if texel 0's index has its high bit,
/// which the format leaves implicit.
fn pack_mode6(mut m: Mode6) -> [u8; 16] {
    if m.indices[0] >= 8 {
        m.q.swap(0, 1);
        m.p.swap(0, 1);
        m.indices = m.indices.map(|i| 15 - i);
    }
    let mut bits = 0u128;
    let mut at = 0;
    let mut put = |value: u128, n: u32| {
        bits |= value << at;
        at += n;
    };
    put(1 << 6, 7);
    for c in 0..4 {
        put(u128::from(m.q[0][c]), 7);
        put(u128::from(m.q[1][c]), 7);
    }
    put(u128::from(m.p[0]), 1);
    put(u128::from(m.p[1]), 1);
    for (i, &k) in m.indices.iter().enumerate() {
        put(u128::from(k), if i == 0 { 3 } else { 4 });
    }
    bits.to_le_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each texel gets the nearest of the 16 steps, the first of equally near ones, for
    /// endpoints far apart, close together, and equal.
    #[test]
    fn each_texel_gets_the_nearest_of_the_16_steps() {
        let mut seed = 0x9e37_79b9u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for round in 0..6_000 {
            let texels: [[u8; 4]; 16] = std::array::from_fn(|_| next().to_le_bytes());
            let e0: [f32; 4] = std::array::from_fn(|_| (next() % 256) as f32);
            let spread = [256, 128, 64, 40, 8, 1][round % 6];
            let e1: [f32; 4] = e0.map(|v| (v + (next() % spread) as f32).min(255.0));
            let m = quantize(e0, e1, &texels);
            let a = m.q[0].map(|q| u32::from(q * 2 + m.p[0]));
            let b = m.q[1].map(|q| u32::from(q * 2 + m.p[1]));
            let error = |t: &[u8; 4], k: usize| -> u32 {
                (0..4)
                    .map(|c| {
                        bc7_lerp(a[c], b[c], BC7_WEIGHTS[k])
                            .abs_diff(u32::from(t[c]))
                            .pow(2)
                    })
                    .sum()
            };
            let mut total = 0;
            for (t, &k) in texels.iter().zip(&m.indices) {
                let least = (0..16).min_by_key(|&k| error(t, k)).unwrap();
                assert_eq!(usize::from(k), least, "round {round}");
                let least = error(t, least);
                total += least;
            }
            assert_eq!(m.error, total);
        }
    }
}
