// Debug captures of the terrain's draw, for tests (crate::terrain::capture). terrain.wgsl comes
// before this file. Both captures place each vertex with the functions the draw places it with,
// on the frame's terrain uniform and block buffer.

// The captured vertices' region-space positions, block after block, each block's row by row.
@group(2) @binding(4) var<storage, read_write> captured: array<vec4<f32>>;
// The top-down capture's projection: region-space X and Z onto the image.
@group(2) @binding(5) var<uniform> top_down: mat4x4<f32>;

// Vertex id.x of the block buffer's block id.y.
@compute @workgroup_size(64)
fn capture_vertices(@builtin(global_invocation_id) id: vec3<u32>) {
    let vertices = (TERRAIN_QUADS + 1u) * (TERRAIN_QUADS + 1u);
    if id.x >= vertices {
        return;
    }
    let world = ground(block_point(blocks[id.y], id.x));
    captured[id.y * vertices + id.x] = vec4<f32>(world, 1.0);
}

struct TopDownVaryings {
    @builtin(position) clip: vec4<f32>,
    @location(0) xz: vec2<f32>,
    @location(1) @interpolate(flat) block: vec3<u32>,
}

@vertex
fn capture_top_down_vertex(
    @builtin(vertex_index) index: u32,
    @builtin(instance_index) block: u32,
) -> TopDownVaryings {
    let b = blocks[block];
    let world = ground(block_point(b, index));
    var out: TopDownVaryings;
    out.clip = top_down * vec4<f32>(world, 1.0);
    out.xz = world.xz;
    out.block = b.xyz;
    return out;
}

// The block that draws the pixel's ground: its level, first cell along X and Z, and 1.
@fragment
fn capture_top_down(in: TopDownVaryings) -> @location(0) vec4<u32> {
    if !drawn_at(in.xz) {
        discard;
    }
    return vec4<u32>(in.block, 1u);
}
