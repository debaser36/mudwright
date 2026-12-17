//! glTF 2.0 reading, shared by the asset kinds that cook from glTF and GLB files: render's
//! mesh (ENG-REN, Asset kinds) and physics' collision (ENG-PHYS, Collision shapes). It reads
//! the container, the buffers, accessors, and the node hierarchy; each importer decides what
//! to make of them.

#![forbid(clippy::unwrap_used, clippy::expect_used)]

use std::cell::Cell;
use std::path::{Path, PathBuf};

use mudwright_core::math::{Mat4, Quat, Vec3};
pub use serde_json::Value;

// What one file may hold (ENG-REN, Asset kinds), so that its cook ends within the cook budget
// whatever a mod's file declares (ENG-MOD-034). Nodes may share meshes and channels accessors,
// so what counts is what the nodes place and the accessors give, not what the file stores.

/// The most bytes of JSON.
pub const MAX_JSON: usize = 64 << 20;
/// The most bytes the file and its buffers hold together.
pub const MAX_BYTES: usize = 256 << 20;
/// The most nodes.
pub const MAX_NODES: usize = 16_384;
/// The most primitives its nodes place.
pub const MAX_PRIMITIVES: usize = 16_384;
/// The most triangles its nodes place, and the most vertices, levels of detail and collision
/// meshes included.
pub const MAX_TRIANGLES: usize = 1 << 20;
/// The most numbers one importer reads from its accessors.
pub const MAX_VALUES: usize = 1 << 27;

/// A glTF document with its buffers loaded.
#[derive(Debug)]
pub struct Gltf<'a> {
    /// The JSON document.
    pub doc: &'a Value,
    /// The buffers' bytes, by index.
    pub buffers: Vec<Vec<u8>>,
    /// The numbers read from accessors so far.
    values: Cell<usize>,
}

/// The JSON document of a glTF or GLB file and the GLB binary chunk, if any. Fails on a
/// document over a limit above.
pub fn parse(bytes: &[u8]) -> Result<(Value, Option<&[u8]>), String> {
    let (json, bin) = if bytes.starts_with(b"glTF") {
        split_glb(bytes)?
    } else {
        (bytes, None)
    };
    if json.len() > MAX_JSON {
        return Err(format!(
            "its JSON holds {} bytes, over the limit of {MAX_JSON}; a GLB file keeps its buffers apart",
            json.len()
        ));
    }
    let doc = serde_json::from_slice(json).map_err(|e| format!("invalid glTF JSON: {e}"))?;
    check_size(&doc)?;
    Ok((doc, bin))
}

/// Checks the nodes and what they place against the limits, from the declared counts alone.
fn check_size(doc: &Value) -> Result<(), String> {
    let nodes = array(doc, "nodes");
    if nodes.len() > MAX_NODES {
        return Err(format!(
            "it has {} nodes, over the limit of {MAX_NODES}",
            nodes.len()
        ));
    }
    let accessors = array(doc, "accessors");
    let count = |i: Option<usize>| {
        i.and_then(|i| index(accessors.get(i)?, "count"))
            .unwrap_or(0)
    };
    let (mut primitives, mut vertices, mut triangles) = (0, 0usize, 0usize);
    for mesh in nodes.iter().filter_map(|n| index(n, "mesh")) {
        let Some(mesh) = array(doc, "meshes").get(mesh) else {
            continue;
        };
        for p in array(mesh, "primitives") {
            let positions = count(p.get("attributes").and_then(|a| index(a, "POSITION")));
            primitives += 1;
            vertices = vertices.saturating_add(positions);
            triangles = triangles.saturating_add(match index(p, "indices") {
                Some(i) => count(Some(i)) / 3,
                None => positions / 3,
            });
            for (n, limit, what) in [
                (primitives, MAX_PRIMITIVES, "primitives"),
                (vertices, MAX_TRIANGLES, "vertices"),
                (triangles, MAX_TRIANGLES, "triangles"),
            ] {
                if n > limit {
                    return Err(format!("its nodes place more than {limit} {what}"));
                }
            }
        }
    }
    Ok(())
}

/// Reads a document's buffers: the GLB chunk, data URIs, and external files. `file` is the
/// glTF file's path relative to the content root, and `read` reads other files by such a
/// path. Returns the buffers and the external files read. Fails once the buffers hold more
/// than [`MAX_BYTES`].
pub fn load_buffers(
    doc: &Value,
    bin: Option<&[u8]>,
    file: &Path,
    read: &dyn Fn(&Path) -> Option<Vec<u8>>,
) -> Result<(Vec<Vec<u8>>, Vec<PathBuf>), String> {
    let mut buffers = Vec::new();
    let mut other_files = Vec::new();
    let mut total = 0usize;
    for (i, buffer) in array(doc, "buffers").iter().enumerate() {
        let data = match buffer.get("uri").and_then(Value::as_str) {
            None if i == 0 => bin.map(<[u8]>::to_vec).ok_or("buffer 0 has no data")?,
            None => return Err(format!("buffer {i} has no uri")),
            Some(uri) if uri.starts_with("data:") => {
                let (_, data) = uri.split_once(',').ok_or("a data uri has no data")?;
                base64(data).ok_or_else(|| format!("buffer {i}'s data uri isn't base64"))?
            }
            Some(uri) => {
                let path = file
                    .parent()
                    .unwrap_or(Path::new(""))
                    .join(percent_decode(uri));
                let data = read(&path).ok_or_else(|| format!("can't read its buffer `{uri}`"))?;
                other_files.push(path);
                data
            }
        };
        total = total.saturating_add(data.len());
        if total > MAX_BYTES {
            return Err(format!(
                "its buffers hold more than {MAX_BYTES} bytes together"
            ));
        }
        buffers.push(data);
    }
    Ok((buffers, other_files))
}

/// The JSON and binary chunks of a GLB file.
pub fn split_glb(bytes: &[u8]) -> Result<(&[u8], Option<&[u8]>), String> {
    let word = |at: usize| -> Option<u32> {
        Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    if word(4) != Some(2) {
        return Err("not a version 2 GLB file".into());
    }
    let (mut json, mut bin, mut at) = (None, None, 12);
    while let (Some(len), Some(kind)) = (word(at), word(at + 4)) {
        let start = at + 8;
        let chunk = bytes
            .get(start..start + len as usize)
            .ok_or("a GLB chunk runs past the file's end")?;
        match kind {
            0x4E4F_534A => json = json.or(Some(chunk)),
            0x004E_4942 => bin = bin.or(Some(chunk)),
            _ => {}
        }
        at = start + len as usize;
    }
    Ok((json.ok_or("the GLB file has no JSON chunk")?, bin))
}

/// The array under `key`, or an empty one.
pub fn array<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// The index under `key`.
pub fn index(v: &Value, key: &str) -> Option<usize> {
    v.get(key).and_then(Value::as_u64).map(|i| i as usize)
}

/// The numbers under `key`, or `default` where they are missing.
pub fn floats<const N: usize>(v: &Value, key: &str, default: [f32; N]) -> [f32; N] {
    let mut out = default;
    if let Some(a) = v.get(key).and_then(Value::as_array) {
        for (o, x) in out.iter_mut().zip(a) {
            *o = x.as_f64().unwrap_or(0.0) as f32;
        }
    }
    out
}

/// The name, or an empty one.
pub fn name(v: &Value) -> &str {
    v.get("name").and_then(Value::as_str).unwrap_or("")
}

impl<'a> Gltf<'a> {
    /// A document with its buffers, as [`parse`] and [`load_buffers`] give them.
    pub fn new(doc: &'a Value, buffers: Vec<Vec<u8>>) -> Self {
        Self {
            doc,
            buffers,
            values: Cell::new(0),
        }
    }

    /// Counts `n` numbers against [`MAX_VALUES`], before they are read.
    fn meter(&self, n: usize) -> Result<(), String> {
        self.values.set(self.values.get().saturating_add(n));
        if self.values.get() > MAX_VALUES {
            return Err(format!(
                "its accessors give more than {MAX_VALUES} numbers together"
            ));
        }
        Ok(())
    }

    /// An accessor's values, flattened, with its number of components per element.
    /// Normalized integers come back in [0, 1] or [-1, 1].
    pub fn accessor(&self, i: usize) -> Result<(Vec<f64>, usize), String> {
        let a = array(self.doc, "accessors")
            .get(i)
            .ok_or_else(|| format!("accessor {i} doesn't exist"))?;
        if a.get("sparse").is_some() {
            return Err(format!("accessor {i} is sparse, which isn't supported"));
        }
        let count = index(a, "count").unwrap_or(0);
        let comps = match a.get("type").and_then(Value::as_str) {
            Some("SCALAR") => 1,
            Some("VEC2") => 2,
            Some("VEC3") => 3,
            Some("VEC4") => 4,
            Some("MAT4") => 16,
            other => return Err(format!("accessor {i} has an unsupported type {other:?}")),
        };
        let ctype = a.get("componentType").and_then(Value::as_u64).unwrap_or(0);
        let size = match ctype {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            5125 | 5126 => 4,
            other => {
                return Err(format!(
                    "accessor {i} has an unknown component type {other}"
                ));
            }
        };
        let normalized = a.get("normalized").and_then(Value::as_bool) == Some(true);
        let element = comps * size;
        let past = || format!("accessor {i} runs past its buffer");
        let Some(view_i) = index(a, "bufferView") else {
            // All zeros, and no larger than the file's buffers, so a count can't make the
            // import allocate without bound.
            let buffers: usize = self.buffers.iter().map(Vec::len).sum();
            count
                .checked_mul(element)
                .filter(|&bytes| bytes <= buffers)
                .ok_or_else(|| {
                    format!("accessor {i} has no buffer view and is larger than the file's buffers")
                })?;
            self.meter(count * comps)?;
            return Ok((vec![0.0; count * comps], comps));
        };
        let view = array(self.doc, "bufferViews")
            .get(view_i)
            .ok_or_else(|| format!("buffer view {view_i} doesn't exist"))?;
        let buffer = index(view, "buffer")
            .and_then(|b| self.buffers.get(b))
            .ok_or_else(|| format!("buffer view {view_i} names no buffer"))?;
        let start = index(view, "byteOffset")
            .unwrap_or(0)
            .checked_add(index(a, "byteOffset").unwrap_or(0))
            .ok_or_else(past)?;
        let stride = index(view, "byteStride").unwrap_or(element);
        if stride < element {
            return Err(format!(
                "accessor {i}'s elements of {element} bytes don't fit buffer view {view_i}'s stride of {stride}"
            ));
        }
        // The last element must end within the buffer, which bounds every offset below and
        // the values allocated.
        if count > 0 {
            (count - 1)
                .checked_mul(stride)
                .and_then(|last| last.checked_add(start))
                .and_then(|last| last.checked_add(element))
                .filter(|&end| end <= buffer.len())
                .ok_or_else(past)?;
        }
        self.meter(count.saturating_mul(comps))?;
        let mut values = Vec::with_capacity(count * comps);
        for e in 0..count {
            for c in 0..comps {
                let at = start + e * stride + c * size;
                let b = buffer
                    .get(at..at + size)
                    .ok_or_else(|| format!("accessor {i} runs past its buffer"))?;
                let x = match ctype {
                    5120 => f64::from(b[0] as i8),
                    5121 => f64::from(b[0]),
                    5122 => f64::from(i16::from_le_bytes([b[0], b[1]])),
                    5123 => f64::from(u16::from_le_bytes([b[0], b[1]])),
                    5125 => f64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]])),
                    _ => f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
                };
                values.push(match (normalized, ctype) {
                    (true, 5120) => (x / 127.0).max(-1.0),
                    (true, 5121) => x / 255.0,
                    (true, 5122) => (x / 32767.0).max(-1.0),
                    (true, 5123) => x / 65535.0,
                    _ => x,
                });
            }
        }
        Ok((values, comps))
    }

    /// A node's local transform, which may have any scale.
    pub fn local(&self, node: usize) -> Mat4 {
        let Some(n) = array(self.doc, "nodes").get(node) else {
            return Mat4::IDENTITY;
        };
        if n.get("matrix").is_some() {
            return Mat4::from_cols_array(&floats(n, "matrix", Mat4::IDENTITY.to_cols_array()));
        }
        let [x, y, z, w] = floats(n, "rotation", [0.0, 0.0, 0.0, 1.0]);
        Mat4::from_scale_rotation_translation(
            Vec3::from(floats(n, "scale", [1.0; 3])),
            Quat::from_xyzw(x, y, z, w).normalize(),
            Vec3::from(floats(n, "translation", [0.0; 3])),
        )
    }

    /// Each node's parent; fails on a child that doesn't exist or a node with two parents.
    pub fn parents(&self) -> Result<Vec<Option<usize>>, String> {
        let nodes = array(self.doc, "nodes");
        let mut parents = vec![None; nodes.len()];
        for (p, n) in nodes.iter().enumerate() {
            for c in array(n, "children") {
                let c = c.as_u64().map(|c| c as usize).filter(|&c| c < nodes.len());
                let c = c.ok_or_else(|| format!("node {p} has a child that doesn't exist"))?;
                if parents[c].replace(p).is_some() {
                    return Err(format!("node {c} has two parents"));
                }
            }
        }
        Ok(parents)
    }

    /// Each node's world transform in the file; fails on a cycle.
    pub fn world(&self, parents: &[Option<usize>]) -> Result<Vec<Mat4>, String> {
        let mut world: Vec<Option<Mat4>> = vec![None; parents.len()];
        let mut chain = Vec::new();
        for i in 0..parents.len() {
            // Up to the nearest ancestor already placed, then back down.
            let mut at = Some(i);
            let mut above = Mat4::IDENTITY;
            while let Some(n) = at {
                if let Some(m) = world[n] {
                    above = m;
                    break;
                }
                if chain.len() == parents.len() {
                    return Err("the node hierarchy has a cycle".into());
                }
                chain.push(n);
                at = parents[n];
            }
            for n in chain.drain(..).rev() {
                above *= self.local(n);
                world[n] = Some(above);
            }
        }
        Ok(world.into_iter().flatten().collect())
    }

    /// The root nodes of the default scene: the `scene` named, else the first, else every
    /// node without a parent. Fails on a scene that lists a node twice or one with a parent,
    /// which would be imported more than once.
    pub fn roots(&self, parents: &[Option<usize>]) -> Result<Vec<usize>, String> {
        let doc = self.doc;
        let count = parents.len();
        let scene = index(doc, "scene").or_else(|| (!array(doc, "scenes").is_empty()).then_some(0));
        Ok(match scene {
            Some(s) => {
                let scene = array(doc, "scenes")
                    .get(s)
                    .ok_or("its scene doesn't exist")?;
                let mut listed = vec![false; count];
                let mut roots = Vec::new();
                for n in array(scene, "nodes").iter().filter_map(Value::as_u64) {
                    let n = n as usize;
                    if n >= count {
                        continue;
                    }
                    if parents[n].is_some() || std::mem::replace(&mut listed[n], true) {
                        return Err(format!(
                            "its scene lists node {n}, which has a parent or is listed twice"
                        ));
                    }
                    roots.push(n);
                }
                roots
            }
            None => (0..count).filter(|&n| parents[n].is_none()).collect(),
        })
    }
}

/// What a collision node's name prefix makes it (ENG-PHYS, Collision shapes).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CollisionPrefix {
    /// `UCX_`: the convex hull of its mesh.
    ConvexHull,
    /// `UTM_`: its mesh as a triangle mesh.
    TriMesh,
    /// `UBX_`: the bounding box of its mesh.
    Box,
    /// `USP_`: the bounding sphere of its mesh.
    Sphere,
    /// `UCP_`: the bounding capsule of its mesh.
    Capsule,
}

/// The collision prefix of a node's name, any case; such a node is collision and never drawn.
pub fn collision_prefix(name: &str) -> Option<CollisionPrefix> {
    let prefix = name.get(..4)?.to_ascii_uppercase();
    Some(match prefix.as_str() {
        "UCX_" => CollisionPrefix::ConvexHull,
        "UTM_" => CollisionPrefix::TriMesh,
        "UBX_" => CollisionPrefix::Box,
        "USP_" => CollisionPrefix::Sphere,
        "UCP_" => CollisionPrefix::Capsule,
        _ => return None,
    })
}

/// A node's authored level of detail from a name ending in `_lod<n>`, any case: the name
/// before it and n (ENG-REN, Culling and level of detail).
pub fn lod_suffix(name: &str) -> Option<(&str, usize)> {
    let at = name.to_ascii_lowercase().rfind("_lod")?;
    let digits = name.get(at + 4..)?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((name.get(..at)?, digits.parse().ok()?))
}

/// Decodes a URI's `%XX` escapes.
pub fn percent_decode(uri: &str) -> String {
    let b = uri.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = b
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (b[i], hex) {
            (b'%', Some(x)) => {
                out.push(x);
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Decodes standard base64, ignoring padding.
pub fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in text.bytes().filter(|&c| c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collision_prefixes_match_in_any_case_and_only_at_the_start() {
        assert_eq!(
            collision_prefix("UCX_fence"),
            Some(CollisionPrefix::ConvexHull)
        );
        assert_eq!(
            collision_prefix("utm_floor"),
            Some(CollisionPrefix::TriMesh)
        );
        assert_eq!(collision_prefix("UBX_"), Some(CollisionPrefix::Box));
        assert_eq!(collision_prefix("USP_ball"), Some(CollisionPrefix::Sphere));
        assert_eq!(collision_prefix("UCP_post"), Some(CollisionPrefix::Capsule));
        for plain in ["fence", "UCX", "fence_UCX_1", "", "ÜCX_a"] {
            assert_eq!(collision_prefix(plain), None, "{plain}");
        }
    }

    /// A scene that lists a node twice, or one with a parent, would import it more than once.
    #[test]
    fn a_scene_listing_a_node_twice_or_a_child_fails() {
        for listed in [serde_json::json!([0, 0]), serde_json::json!([0, 1])] {
            let doc = serde_json::json!({
                "scenes": [{"nodes": listed}],
                "nodes": [{"children": [1]}, {}],
            });
            let g = Gltf::new(&doc, Vec::new());
            let error = g.roots(&g.parents().unwrap()).unwrap_err();
            assert!(error.contains("listed twice"), "{error}");
        }
    }

    /// A chain of nodes places each one under all its ancestors, in time linear in the nodes.
    #[test]
    fn a_deep_chain_of_nodes_places_each_under_all_its_ancestors() {
        let nodes: Vec<Value> = (0..MAX_NODES)
            .map(|i| {
                let mut n = serde_json::json!({"translation": [1.0, 0.0, 0.0]});
                if i + 1 < MAX_NODES {
                    n["children"] = serde_json::json!([i + 1]);
                }
                n
            })
            .collect();
        let doc = serde_json::json!({ "nodes": nodes });
        let g = Gltf::new(&doc, Vec::new());
        let world = g.world(&g.parents().unwrap()).unwrap();
        for i in [0, 1, 1000, MAX_NODES - 1] {
            let x = world[i].transform_point3(Vec3::ZERO).x;
            assert_eq!(x, (i + 1) as f32);
        }
        let cycle = serde_json::json!({"nodes": [{"children": [1]}, {"children": [0]}]});
        let g = Gltf::new(&cycle, Vec::new());
        let parents = g.parents().unwrap();
        assert!(g.world(&parents).unwrap_err().contains("cycle"));
    }

    /// Accessors read again and again count each time against [`MAX_VALUES`].
    #[test]
    fn rereading_an_accessor_counts_against_the_values_read() {
        let doc = serde_json::json!({
            "accessors": [{"bufferView": 0, "count": 1 << 20, "type": "SCALAR", "componentType": 5121}],
            "bufferViews": [{"buffer": 0}],
        });
        let g = Gltf::new(&doc, vec![vec![0; 1 << 20]]);
        for _ in 0..MAX_VALUES >> 20 {
            g.accessor(0).unwrap();
        }
        assert!(g.accessor(0).unwrap_err().contains("more than"));
    }

    /// An accessor whose declared count or offsets would overflow, outrun its buffer, or
    /// allocate without bound fails instead.
    #[test]
    fn accessors_past_their_buffer_or_without_bound_fail_before_allocating() {
        let gltf = |accessor: Value, view: Value| {
            serde_json::json!({
                "accessors": [accessor],
                "bufferViews": [view],
            })
        };
        let view = serde_json::json!({"buffer": 0, "byteLength": 16});
        let cases = [
            gltf(
                serde_json::json!({"bufferView": 0, "count": u64::MAX, "type": "MAT4", "componentType": 5126}),
                view.clone(),
            ),
            gltf(
                serde_json::json!({"bufferView": 0, "count": 2, "byteOffset": u64::MAX, "type": "SCALAR", "componentType": 5126}),
                view.clone(),
            ),
            gltf(
                serde_json::json!({"bufferView": 0, "count": 1u64 << 40, "type": "SCALAR", "componentType": 5121}),
                serde_json::json!({"buffer": 0, "byteStride": 0}),
            ),
            gltf(
                serde_json::json!({"count": 1u64 << 40, "type": "VEC3", "componentType": 5126}),
                view.clone(),
            ),
            gltf(
                serde_json::json!({"bufferView": 0, "count": 5, "type": "SCALAR", "componentType": 5126}),
                view,
            ),
        ];
        for doc in &cases {
            let g = Gltf::new(doc, vec![vec![0; 16]]);
            assert!(g.accessor(0).is_err(), "{doc}");
        }
        let fits = gltf(
            serde_json::json!({"bufferView": 0, "count": 4, "type": "SCALAR", "componentType": 5126}),
            serde_json::json!({"buffer": 0}),
        );
        let g = Gltf::new(&fits, vec![vec![0; 16]]);
        assert_eq!(g.accessor(0), Ok((vec![0.0; 4], 1)));
    }
}
