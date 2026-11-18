// The skinning pass (ENG-REN, Frame and passes, step 2). `pose` blends each skeleton's tick
// poses and builds its bones' transforms in mesh space; `deform` skins the vertices of the
// meshes those skeletons move. src/skin.rs computes the same on the CPU.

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

struct BoneRef {
    inverse_bind: mat4x4f,
    bone: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

struct DeformJob {
    first_vertex: u32,
    count: u32,
    first_ref: u32,
    first_skinned: u32,
}

struct Vertex {
    position: vec4f,
    normal: vec4f,
    joints: vec4u,
    weights: vec4f,
}

struct Skinned {
    position: vec4f,
    normal: vec4f,
}

struct Counts {
    skeletons: u32,
    meshes: u32,
    _pad0: u32,
    _pad1: u32,
}

const NO_BONE: u32 = 0xffffffffu;

@group(0) @binding(0) var<storage, read> bones: array<Bone>;
@group(0) @binding(1) var<storage, read> pose_jobs: array<PoseJob>;
@group(0) @binding(2) var<storage, read_write> globals: array<mat4x4f>;
@group(0) @binding(3) var<storage, read> refs: array<BoneRef>;
@group(0) @binding(4) var<storage, read> deform_jobs: array<DeformJob>;
@group(0) @binding(5) var<storage, read> vertices: array<Vertex>;
@group(0) @binding(6) var<storage, read_write> skinned: array<Skinned>;
@group(0) @binding(7) var<uniform> counts: Counts;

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

// One invocation per vertex (x) of one mesh (y).
@compute @workgroup_size(64)
fn deform(@builtin(global_invocation_id) id: vec3u) {
    if id.y >= counts.meshes {
        return;
    }
    let job = deform_jobs[id.y];
    if id.x >= job.count {
        return;
    }
    let v = vertices[job.first_vertex + id.x];
    var m = mat4x4f(vec4f(0.0), vec4f(0.0), vec4f(0.0), vec4f(0.0));
    for (var k = 0u; k < 4u; k++) {
        let w = v.weights[k];
        if w > 0.0 {
            let r = refs[job.first_ref + v.joints[k]];
            var g = mat4x4f(
                vec4f(1.0, 0.0, 0.0, 0.0),
                vec4f(0.0, 1.0, 0.0, 0.0),
                vec4f(0.0, 0.0, 1.0, 0.0),
                vec4f(0.0, 0.0, 0.0, 1.0),
            );
            if r.bone != NO_BONE {
                g = globals[r.bone];
            }
            m += (g * r.inverse_bind) * w;
        }
    }
    let p = m * vec4f(v.position.xyz, 1.0);
    var n = (m * vec4f(v.normal.xyz, 0.0)).xyz;
    if dot(n, n) > 0.0 {
        n = normalize(n);
    }
    skinned[job.first_skinned + id.x] = Skinned(vec4f(p.xyz, 1.0), vec4f(n, 0.0));
}
