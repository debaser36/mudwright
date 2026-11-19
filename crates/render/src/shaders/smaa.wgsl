// SMAA (ENG-REN, Anti-aliasing) on the post-processed image, in three passes:
//
// 1. `smaa_edges` finds edges where the luma of a pixel and its left or top neighbor differ by
//    more than a threshold, and by at least half the largest difference around it.
// 2. `smaa_weights` follows each edge to its two ends, reconstructs the silhouette the stairs
//    stand for from the crossing edges there, and stores how much of each pixel beside the edge
//    lies on the other side of it.
// 3. `smaa_blend` mixes each pixel with its neighbors by those shares, in linear color.
//
// Edges texture: r = an edge on the pixel's left side, g = on its top side.
// Weights texture: r = the share the pixel takes from its top neighbor, g = the share its top
// neighbor takes from it; b and a likewise with its left neighbor.

@group(0) @binding(0) var first: texture_2d<f32>;
@group(0) @binding(1) var second: texture_2d<f32>;

// The smallest luma difference that makes an edge.
const THRESHOLD: f32 = 0.1;
// An edge's difference times this must reach the largest difference around it.
const ADAPTATION: f32 = 2.0;
// Pixels followed along an edge in each direction at most.
const MAX_SEARCH: i32 = 32;
// Selects the left edge or the top edge in the edges texture.
const LEFT: vec2<f32> = vec2<f32>(1.0, 0.0);
const TOP: vec2<f32> = vec2<f32>(0.0, 1.0);

fn size() -> vec2<i32> {
    return vec2<i32>(textureDimensions(first));
}

fn color_at(p: vec2<i32>) -> vec3<f32> {
    return textureLoad(first, clamp(p, vec2<i32>(0), size() - 1), 0).rgb;
}

// Luma of the sRGB-encoded values, which follow perceived contrast.
fn luma_at(p: vec2<i32>) -> f32 {
    return dot(color_at(p), vec3<f32>(0.2126, 0.7152, 0.0722));
}

@fragment
fn smaa_edges(in: Fullscreen) -> @location(0) vec4<f32> {
    let p = vec2<i32>(in.position.xy);
    let l = luma_at(p);
    let l_left = luma_at(p + vec2<i32>(-1, 0));
    let l_top = luma_at(p + vec2<i32>(0, -1));
    let delta = vec2<f32>(abs(l - l_left), abs(l - l_top));
    var edges = step(vec2<f32>(THRESHOLD), delta);
    if edges.x + edges.y == 0.0 {
        return vec4<f32>(0.0);
    }
    let right = abs(l - luma_at(p + vec2<i32>(1, 0)));
    let bottom = abs(l - luma_at(p + vec2<i32>(0, 1)));
    let left2 = abs(l_left - luma_at(p + vec2<i32>(-2, 0)));
    let top2 = abs(l_top - luma_at(p + vec2<i32>(0, -2)));
    let largest = max(max(max(delta.x, delta.y), max(right, bottom)), max(left2, top2));
    edges *= step(vec2<f32>(largest), ADAPTATION * delta);
    return vec4<f32>(edges, 0.0, 0.0);
}

// Whether pixel `p` of the edges texture has the edge `mask` selects; none outside the image.
fn has_edge(p: vec2<i32>, mask: vec2<f32>) -> bool {
    if any(p < vec2<i32>(0)) || any(p >= size()) {
        return false;
    }
    return dot(textureLoad(first, p, 0).rg, mask) > 0.5;
}

// The silhouette's offset from the edge at an end boundary whose leading pixel is `q`: half a
// pixel into the edge's own side for a crossing edge there, half a pixel into the other side
// for one beyond, and none for both or neither.
fn end_offset(q: vec2<i32>, across: vec2<i32>, cross: vec2<f32>) -> f32 {
    let own = has_edge(q, cross);
    let other = has_edge(q + across, cross);
    if own == other {
        return 0.0;
    }
    return select(-0.5, 0.5, own);
}

// The silhouette's offset at `x` along an edge of length `d` with end offsets `a` and `b`:
// a straight line for a Z shape, else lines from each end with a crossing to the middle.
fn silhouette(x: f32, d: f32, a: f32, b: f32) -> f32 {
    if a * b < 0.0 {
        return mix(a, b, x / d);
    }
    if x <= d * 0.5 {
        return a * (1.0 - 2.0 * x / d);
    }
    return b * (2.0 * x / d - 1.0);
}

// The areas above and below zero of a line from `a` to `b` over width `w`.
fn split(a: f32, b: f32, w: f32) -> vec2<f32> {
    if a >= 0.0 && b >= 0.0 {
        return vec2<f32>(w * (a + b) * 0.5, 0.0);
    }
    if a <= 0.0 && b <= 0.0 {
        return vec2<f32>(0.0, -w * (a + b) * 0.5);
    }
    let t = a / (a - b);
    let first_part = w * t * a * 0.5;
    let second_part = w * (1.0 - t) * b * 0.5;
    if a > 0.0 {
        return vec2<f32>(first_part, -second_part);
    }
    return vec2<f32>(second_part, -first_part);
}

// The shares across the edge on pixel `p`'s side `across` (toward the neighbor beyond it),
// which runs along `along`; `run` selects that edge in the edges texture and `cross` the
// edges that cross it. Returns (share `p` takes from the neighbor, share the neighbor takes).
fn edge_shares(p: vec2<i32>, along: vec2<i32>, across: vec2<i32>, run: vec2<f32>, cross: vec2<f32>) -> vec2<f32> {
    // Back to the edge's start: stop at a crossing edge or where the edge ends.
    var start = p;
    var back = 0;
    loop {
        if back == MAX_SEARCH || has_edge(start, cross) || has_edge(start + across, cross)
            || !has_edge(start - along, run) {
            break;
        }
        start -= along;
        back += 1;
    }
    var end = p;
    var forward = 0;
    loop {
        let next = end + along;
        if forward == MAX_SEARCH || has_edge(next, cross) || has_edge(next + across, cross)
            || !has_edge(next, run) {
            break;
        }
        end = next;
        forward += 1;
    }
    let a = select(end_offset(start, across, cross), 0.0, back == MAX_SEARCH);
    let b = select(end_offset(end + along, across, cross), 0.0, forward == MAX_SEARCH);
    let d = f32(back + forward + 1);
    let x0 = f32(back);
    let x1 = x0 + 1.0;
    let mid = d * 0.5;
    let h0 = silhouette(x0, d, a, b);
    let h1 = silhouette(x1, d, a, b);
    // The silhouette bends at the middle unless it is a Z shape.
    if mid > x0 && mid < x1 {
        let at_mid = silhouette(mid, d, a, b);
        return split(h0, at_mid, mid - x0) + split(at_mid, h1, x1 - mid);
    }
    return split(h0, h1, 1.0);
}

@fragment
fn smaa_weights(in: Fullscreen) -> @location(0) vec4<f32> {
    let p = vec2<i32>(in.position.xy);
    let edges = textureLoad(first, p, 0).rg;
    var weights = vec4<f32>(0.0);
    if edges.g > 0.5 {
        weights = vec4<f32>(edge_shares(p, vec2<i32>(1, 0), vec2<i32>(0, -1), TOP, LEFT), 0.0, 0.0);
    }
    if edges.r > 0.5 {
        weights = vec4<f32>(weights.rg, edge_shares(p, vec2<i32>(0, 1), vec2<i32>(-1, 0), LEFT, TOP));
    }
    return weights;
}

fn decode_srgb(c: vec3<f32>) -> vec3<f32> {
    let low = c / 12.92;
    let high = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, c <= vec3<f32>(0.04045));
}

fn encode_srgb(linear: vec3<f32>) -> vec3<f32> {
    let c = clamp(linear, vec3<f32>(0.0), vec3<f32>(1.0));
    let low = c * 12.92;
    let high = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, c <= vec3<f32>(0.0031308));
}

fn weights_at(p: vec2<i32>) -> vec4<f32> {
    if any(p >= size()) {
        return vec4<f32>(0.0);
    }
    return textureLoad(second, p, 0);
}

@fragment
fn smaa_blend(in: Fullscreen) -> @location(0) vec4<f32> {
    let p = vec2<i32>(in.position.xy);
    let own = weights_at(p);
    // From the top, the bottom, the left, and the right neighbor.
    let shares = vec4<f32>(
        own.r,
        weights_at(p + vec2<i32>(0, 1)).g,
        own.b,
        weights_at(p + vec2<i32>(1, 0)).a,
    );
    let total = shares.x + shares.y + shares.z + shares.w;
    let center = decode_srgb(color_at(p));
    if total == 0.0 {
        return vec4<f32>(color_at(p), 1.0);
    }
    let scale = select(1.0, 1.0 / total, total > 1.0);
    var color = center * (1.0 - total * scale);
    color += scale * shares.x * decode_srgb(color_at(p + vec2<i32>(0, -1)));
    color += scale * shares.y * decode_srgb(color_at(p + vec2<i32>(0, 1)));
    color += scale * shares.z * decode_srgb(color_at(p + vec2<i32>(-1, 0)));
    color += scale * shares.w * decode_srgb(color_at(p + vec2<i32>(1, 0)));
    return vec4<f32>(encode_srgb(color), 1.0);
}
