// The skinning pass (ENG-REN, Frame and passes, step 2). `pose` blends each skeleton's tick
// poses and builds its bones' transforms in mesh space; `deform` skins the vertices of the
// meshes those skeletons move, reading each mesh's own vertex buffer and writing vertices of
// the same layout into the frame's skinned vertex buffer, which the passes draw. src/skin.rs
// computes the same on the CPU.

struct Bone {
    parent: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
    previous_translation: vec4f,
    previous_rotation: vec4f,
    previous_scale: vec4f,
    current_translation: vec4f,
    current_rotation: vec4f,
    current_scale: vec4f,
}

struct PoseJob {
    first: u32,
    count: u32,
    fraction: f32,
    _pad: u32,
}

struct Counts {
    skeletons: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

// One level of one primitive of a skinned instance.
struct DeformJob {
    // Its first vertex in its mesh's vertex buffer, and its vertex count.
    first_vertex: u32,
    count: u32,
    // Its mesh's first bone in `refs`.
    first_ref: u32,
    // Its first vertex in the skinned vertex buffer.
    first_out: u32,
    // Its mesh's bone count, the inverse bind matrices before the influences in `skin`.
    bones: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

// The deform jobs of one dispatch, all of one mesh.
struct Dispatch {
    first_job: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

const NO_BONE: u32 = 0xffffffffu;
// The floats of a vertex: position, normal, texture coordinates, sway weight.
const VERTEX_FLOATS: u32 = 9u;

// `pose`'s bindings.
@group(0) @binding(0) var<storage, read> bones: array<Bone>;
@group(0) @binding(1) var<storage, read> pose_jobs: array<PoseJob>;
@group(0) @binding(2) var<storage, read_write> globals: array<mat4x4f>;
@group(0) @binding(3) var<uniform> counts: Counts;

// `deform`'s bindings: the frame's, then its mesh's.
@group(0) @binding(4) var<storage, read> bone_globals: array<mat4x4f>;
// Each mesh bone's index in `bone_globals`, NO_BONE for none.
@group(0) @binding(5) var<storage, read> refs: array<u32>;
@group(0) @binding(6) var<storage, read> deform_jobs: array<DeformJob>;
@group(0) @binding(7) var<storage, read_write> skinned: array<f32>;
@group(0) @binding(8) var<uniform> dispatch: Dispatch;
@group(1) @binding(0) var<storage, read> mesh_vertices: array<f32>;
// The inverse bind matrices, 4 columns each, then per vertex its joints and its weights'
// bits.
@group(1) @binding(1) var<storage, read> skin: array<vec4u>;

// Spherical interpolation along the shortest arc; quaternions as (x, y, z, w).
fn slerp_shortest(a: vec4f, b_in: vec4f, t: f32) -> vec4f {
    var b = b_in;
    var d = dot(a, b);
    if d < 0.0 {
        b = -b;
        d = -d;
    }
    if d > 0.9995 {
        return normalize(mix(a, b, t));
    }
    let theta = acos(d);
    let s = sin(theta);
    return a * (sin((1.0 - t) * theta) / s) + b * (sin(t * theta) / s);
}

// Scale, then rotation, then translation, as glam's Mat4::from_scale_rotation_translation.
fn compose(t: vec3f, q: vec4f, s: vec3f) -> mat4x4f {
    let x2 = q.x + q.x;
    let y2 = q.y + q.y;
    let z2 = q.z + q.z;
    let xx = q.x * x2;
    let xy = q.x * y2;
    let xz = q.x * z2;
    let yy = q.y * y2;
    let yz = q.y * z2;
    let zz = q.z * z2;
    let wx = q.w * x2;
    let wy = q.w * y2;
    let wz = q.w * z2;
    return mat4x4f(
        vec4f(1.0 - (yy + zz), xy + wz, xz - wy, 0.0) * s.x,
        vec4f(xy - wz, 1.0 - (xx + zz), yz + wx, 0.0) * s.y,
        vec4f(xz + wy, yz - wx, 1.0 - (xx + yy), 0.0) * s.z,
        vec4f(t, 1.0),
    );
}

// One invocation per skeleton: its bones in order, parents first.
@compute @workgroup_size(64)
fn pose(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= counts.skeletons {
        return;
    }
    let job = pose_jobs[id.x];
    let f = job.fraction;
    for (var i = 0u; i < job.count; i++) {
        let b = bones[job.first + i];
        let local = compose(
            mix(b.previous_translation.xyz, b.current_translation.xyz, f),
            slerp_shortest(b.previous_rotation, b.current_rotation, f),
            mix(b.previous_scale.xyz, b.current_scale.xyz, f),
        );
        if b.parent == NO_BONE {
            globals[job.first + i] = local;
        } else {
            globals[job.first + i] = globals[b.parent] * local;
        }
    }
}

// One invocation per vertex (x) of one deform job of the dispatch (y).
@compute @workgroup_size(64)
fn deform(@builtin(global_invocation_id) id: vec3u) {
    let job = deform_jobs[dispatch.first_job + id.y];
    if id.x >= job.count {
        return;
    }
    let v = job.first_vertex + id.x;
    let src = v * VERTEX_FLOATS;
    let position = vec3f(mesh_vertices[src], mesh_vertices[src + 1u], mesh_vertices[src + 2u]);
    let normal = vec3f(mesh_vertices[src + 3u], mesh_vertices[src + 4u], mesh_vertices[src + 5u]);
    let influence = 4u * job.bones + 2u * v;
    let joints = skin[influence];
    let weights = bitcast<vec4f>(skin[influence + 1u]);
    var m = mat4x4f(vec4f(0.0), vec4f(0.0), vec4f(0.0), vec4f(0.0));
    for (var k = 0u; k < 4u; k++) {
        let w = weights[k];
        let j = joints[k];
        if w > 0.0 && j < job.bones {
            var g = mat4x4f(
                vec4f(1.0, 0.0, 0.0, 0.0),
                vec4f(0.0, 1.0, 0.0, 0.0),
                vec4f(0.0, 0.0, 1.0, 0.0),
                vec4f(0.0, 0.0, 0.0, 1.0),
            );
            let bone = refs[job.first_ref + j];
            if bone != NO_BONE {
                g = bone_globals[bone];
            }
            let inverse_bind = mat4x4f(
                bitcast<vec4f>(skin[4u * j]),
                bitcast<vec4f>(skin[4u * j + 1u]),
                bitcast<vec4f>(skin[4u * j + 2u]),
                bitcast<vec4f>(skin[4u * j + 3u]),
            );
            m += (g * inverse_bind) * w;
        }
    }
    let p = (m * vec4f(position, 1.0)).xyz;
    var n = (m * vec4f(normal, 0.0)).xyz;
    if dot(n, n) > 0.0 {
        n = normalize(n);
    }
    let dst = (job.first_out + id.x) * VERTEX_FLOATS;
    skinned[dst] = p.x;
    skinned[dst + 1u] = p.y;
    skinned[dst + 2u] = p.z;
    skinned[dst + 3u] = n.x;
    skinned[dst + 4u] = n.y;
    skinned[dst + 5u] = n.z;
    // Texture coordinates and sway weight as the mesh has them.
    skinned[dst + 6u] = mesh_vertices[src + 6u];
    skinned[dst + 7u] = mesh_vertices[src + 7u];
    skinned[dst + 8u] = mesh_vertices[src + 8u];
}
