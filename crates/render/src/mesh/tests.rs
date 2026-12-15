use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use mudwright_assets::{CookReport, Cooker, KindRegistry};
use serde_json::{Value, json};

use super::gltf::LIGHT_CUTOFF;
use super::*;

/// Builds glTF test files: accessors go into one binary buffer.
struct Builder {
    json: Value,
    bin: Vec<u8>,
}

impl Builder {
    fn new() -> Self {
        Self {
            json: json!({
                "asset": {"version": "2.0"},
                "scene": 0,
                "scenes": [{"nodes": []}],
                "nodes": [], "meshes": [], "accessors": [], "bufferViews": [], "skins": [],
            }),
            bin: Vec::new(),
        }
    }

    fn push(&mut self, key: &str, v: Value) -> usize {
        let a = self.json[key].as_array_mut().unwrap();
        a.push(v);
        a.len() - 1
    }

    fn accessor(&mut self, bytes: Vec<u8>, ctype: u32, ty: &str, count: usize) -> usize {
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
        let view = self.push(
            "bufferViews",
            json!({"buffer": 0, "byteOffset": self.bin.len(), "byteLength": bytes.len()}),
        );
        self.bin.extend(bytes);
        self.push(
            "accessors",
            json!({"bufferView": view, "componentType": ctype, "type": ty, "count": count}),
        )
    }

    fn floats(&mut self, data: &[f32], ty: &str, comps: usize) -> usize {
        let bytes = data.iter().flat_map(|x| x.to_le_bytes()).collect();
        self.accessor(bytes, 5126, ty, data.len() / comps)
    }

    fn u16s(&mut self, data: &[u16], ty: &str, comps: usize) -> usize {
        let bytes = data.iter().flat_map(|x| x.to_le_bytes()).collect();
        self.accessor(bytes, 5123, ty, data.len() / comps)
    }

    fn indices(&mut self, data: &[u32]) -> usize {
        let bytes = data.iter().flat_map(|x| x.to_le_bytes()).collect();
        self.accessor(bytes, 5125, "SCALAR", data.len())
    }

    /// A triangle list primitive from positions and indices.
    fn primitive(&mut self, positions: &[Vec3], indices: &[u32]) -> Value {
        let flat: Vec<f32> = positions.iter().flat_map(|p| p.to_array()).collect();
        let pos = self.floats(&flat, "VEC3", 3);
        let idx = self.indices(indices);
        json!({"attributes": {"POSITION": pos}, "indices": idx})
    }

    fn mesh(&mut self, name: &str, primitives: Vec<Value>) -> usize {
        self.push("meshes", json!({"name": name, "primitives": primitives}))
    }

    /// Adds a node; a root node joins the scene.
    fn node(&mut self, node: Value, root: bool) -> usize {
        let i = self.push("nodes", node);
        if root {
            self.json["scenes"][0]["nodes"]
                .as_array_mut()
                .unwrap()
                .push(json!(i));
        }
        i
    }

    /// The `.gltf` text with the buffer in the external file `bin`.
    fn gltf(&self, bin: &str) -> Vec<u8> {
        let mut j = self.json.clone();
        j["buffers"] = json!([{"uri": bin, "byteLength": self.bin.len()}]);
        serde_json::to_vec(&j).unwrap()
    }

    /// The same file as GLB.
    fn glb(&self) -> Vec<u8> {
        let mut j = self.json.clone();
        j["buffers"] = json!([{"byteLength": self.bin.len()}]);
        let mut text = serde_json::to_vec(&j).unwrap();
        while !text.len().is_multiple_of(4) {
            text.push(b' ');
        }
        let mut bin = self.bin.clone();
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let mut out = b"glTF".to_vec();
        out.extend(2u32.to_le_bytes());
        out.extend(((12 + 8 + text.len() + 8 + bin.len()) as u32).to_le_bytes());
        out.extend((text.len() as u32).to_le_bytes());
        out.extend(0x4E4F_534Au32.to_le_bytes());
        out.extend(text);
        out.extend((bin.len() as u32).to_le_bytes());
        out.extend(0x004E_4942u32.to_le_bytes());
        out.extend(bin);
        out
    }

    /// Imports the `.gltf` form as `models/test.gltf`.
    fn import(&self) -> Result<gltf::Imported, String> {
        let bin = self.bin.clone();
        gltf::import(
            &self.gltf("test.bin"),
            Path::new("models/test.gltf"),
            &|p| (p == Path::new("models/test.bin")).then(|| bin.clone()),
        )
    }
}

/// A cube of side 1 around the origin: 8 corners, 12 triangles.
fn cube() -> (Vec<Vec3>, Vec<u32>) {
    let corners = (0..8)
        .map(|i| {
            Vec3::new(
                (i & 1) as f32 - 0.5,
                ((i >> 1) & 1) as f32 - 0.5,
                ((i >> 2) & 1) as f32 - 0.5,
            )
        })
        .collect();
    let faces = [
        [0, 2, 3, 1],
        [4, 5, 7, 6],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 4, 6, 2],
        [1, 3, 7, 5],
    ];
    let indices = faces
        .iter()
        .flat_map(|[a, b, c, d]| [*a, *b, *c, *a, *c, *d])
        .collect();
    (corners, indices)
}

/// A flat strip of `n` triangles in the XZ plane, with texture coordinates 1 unit per meter.
fn strip(n: u32) -> (Vec<Vec3>, Vec<u32>) {
    let columns = n.div_ceil(2) + 1;
    let positions = (0..columns)
        .flat_map(|c| [Vec3::new(c as f32, 0.0, 0.0), Vec3::new(c as f32, 0.0, 1.0)])
        .collect();
    let indices = (0..n)
        .flat_map(|t| {
            let c = t / 2 * 2;
            if t % 2 == 0 {
                [c, c + 1, c + 2]
            } else {
                [c + 1, c + 3, c + 2]
            }
        })
        .collect();
    (positions, indices)
}

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-mesh-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(path.join("models")).unwrap();
        Self(path)
    }
    fn write(&self, rel: &str, bytes: &[u8]) {
        std::fs::write(self.0.join(rel), bytes).unwrap();
    }
    fn cook(&self) -> CookReport {
        let mut kinds = KindRegistry::new();
        kinds.register(mesh_kind());
        Cooker::new(&kinds, &self.0).cook_all()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The cooked mesh of `models/<name>` in a report, read back through the load function.
fn cooked(report: &CookReport, name: &str) -> MeshData {
    let result = report
        .results
        .values()
        .find(|r| r.file == Path::new("models").join(name))
        .unwrap();
    let kind = mesh_kind();
    let value = (kind.load.unwrap())(0, result.assets[0].parts[0].clone().into()).unwrap();
    value.downcast_ref::<MeshData>().unwrap().clone()
}

/// A skinned triangle whose skin has `bones` joints under one root node, with the given
/// joint and weight sets on every vertex.
fn skinned(bones: usize, sets: &[([u16; 4], [f32; 4])]) -> Builder {
    let mut b = Builder::new();
    let (positions, indices) = strip(1);
    let mut prim = b.primitive(&positions, &indices);
    for (k, (joints, weights)) in sets.iter().enumerate() {
        let j: Vec<u16> = positions.iter().flat_map(|_| *joints).collect();
        let w: Vec<f32> = positions.iter().flat_map(|_| *weights).collect();
        prim["attributes"][format!("JOINTS_{k}")] = json!(b.u16s(&j, "VEC4", 4));
        prim["attributes"][format!("WEIGHTS_{k}")] = json!(b.floats(&w, "VEC4", 4));
    }
    let mesh = b.mesh("Body", vec![prim]);
    let joints: Vec<usize> = (0..bones)
        .map(|i| b.node(json!({"name": format!("bone{i}")}), false))
        .collect();
    b.node(json!({"name": "Armature", "children": joints}), true);
    let skin = b.push("skins", json!({"name": "Armature", "joints": joints}));
    b.node(json!({"name": "Body", "mesh": mesh, "skin": skin}), true);
    b
}

// req: ENG-REN-048
#[test]
fn a_vertex_keeps_its_4_strongest_influences_with_weights_summing_to_1() {
    // 6 influences: joints 0..6 with these weights; joints 2 and 5 tie at 0.1.
    let b = skinned(
        6,
        &[
            ([0, 1, 2, 3], [0.05, 0.3, 0.1, 0.25]),
            ([4, 5, 0, 0], [0.2, 0.1, 0.0, 0.0]),
        ],
    );
    let mesh = b.import().unwrap().mesh;
    assert_eq!(mesh.bones.len(), 6);
    let p = &mesh.primitives[0];
    assert!(p.skinned);
    for v in &p.levels[0].vertices {
        // The strongest first; of the tie, the lower joint stays.
        assert_eq!(v.joints, [1, 3, 4, 2]);
        let names: Vec<&str> = v
            .joints
            .iter()
            .map(|&j| mesh.bones[usize::from(j)].name.as_str())
            .collect();
        assert_eq!(names, ["bone1", "bone3", "bone4", "bone2"]);
        let sum: f32 = v.weights.iter().sum();
        assert!((sum - 1.0).abs() < 1e-6, "weights sum to {sum}");
        let kept = 0.3 + 0.25 + 0.2 + 0.1;
        assert!((v.weights[0] - 0.3 / kept).abs() < 1e-6);
    }
}

#[test]
fn a_skin_joint_naming_no_node_is_left_out_without_a_crash() {
    let mut b = skinned(2, &[([0, 1, 0, 0], [0.5, 0.5, 0.0, 0.0])]);
    b.json["skins"][0]["joints"]
        .as_array_mut()
        .unwrap()
        .push(json!(99));
    let mesh = b.import().unwrap().mesh;
    assert_eq!(mesh.bones.len(), 2);
}

#[test]
fn bones_come_parents_first_with_their_parents() {
    let mut b = Builder::new();
    let (positions, indices) = strip(1);
    let mut prim = b.primitive(&positions, &indices);
    prim["attributes"]["JOINTS_0"] = json!(b.u16s(&[0; 16], "VEC4", 4));
    prim["attributes"]["WEIGHTS_0"] = json!(b.floats(&[1.0, 0.0, 0.0, 0.0].repeat(4), "VEC4", 4));
    let mesh = b.mesh("Body", vec![prim]);
    // The skin lists the hand before its parent, the arm.
    let hand = b.node(
        json!({"name": "hand", "translation": [0.0, 0.0, 0.5]}),
        false,
    );
    let arm = b.node(json!({"name": "arm", "children": [hand]}), true);
    let skin = b.push("skins", json!({"joints": [hand, arm]}));
    b.node(json!({"name": "Body", "mesh": mesh, "skin": skin}), true);
    let mesh = b.import().unwrap().mesh;
    let names: Vec<&str> = mesh.bones.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["arm", "hand"]);
    assert_eq!(mesh.bones[1].parent, Some(0));
    assert_eq!(mesh.bones[1].translation, Vec3::new(0.0, 0.0, 0.5));
    // Joint 0 of the source is the hand, now bone 1.
    assert_eq!(mesh.primitives[0].levels[0].vertices[0].joints[0], 1);
}

#[test]
fn socket_nodes_become_sockets_on_their_nearest_bone_and_survive_the_cooked_form() {
    let mut b = Builder::new();
    let (positions, indices) = strip(1);
    let mut prim = b.primitive(&positions, &indices);
    prim["attributes"]["JOINTS_0"] = json!(b.u16s(&[0; 16], "VEC4", 4));
    prim["attributes"]["WEIGHTS_0"] = json!(b.floats(&[1.0, 0.0, 0.0, 0.0].repeat(4), "VEC4", 4));
    let mesh = b.mesh("Body", vec![prim]);
    // The grip hangs 10 cm along the hand, below a helper node that isn't a joint and is
    // turned a quarter turn about y.
    let grip = b.node(
        json!({"name": "socket_grip", "translation": [0.0, 0.0, 0.1]}),
        false,
    );
    let helper = b.node(
        json!({"name": "helper", "rotation": [0.0, 0.70710677, 0.0, 0.70710677], "children": [grip]}),
        false,
    );
    let hand = b.node(
        json!({"name": "hand", "translation": [0.0, 0.0, 0.5], "children": [helper]}),
        false,
    );
    let arm = b.node(json!({"name": "arm", "children": [hand]}), true);
    b.node(json!({"name": "socket_stray"}), true);
    let skin = b.push("skins", json!({"joints": [hand, arm]}));
    b.node(json!({"name": "Body", "mesh": mesh, "skin": skin}), true);
    let out = b.import().unwrap();
    assert_eq!(out.mesh.sockets.len(), 1, "the stray socket has no bone");
    let s = &out.mesh.sockets[0];
    assert_eq!((s.name.as_str(), s.bone.as_str()), ("grip", "hand"));
    assert!((s.translation - Vec3::new(0.1, 0.0, 0.0)).length() < 1e-5);
    let quarter = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
    assert!(
        s.rotation.dot(quarter).abs() > 1.0 - 1e-6,
        "{:?}",
        s.rotation
    );
    assert!(
        out.warnings.iter().any(|w| w.contains("socket_stray")),
        "{:?}",
        out.warnings
    );
    let back = MeshData::decode(&out.mesh.encode()).unwrap();
    assert_eq!(back.sockets, out.mesh.sockets);
}

// req: ENG-REN-056
#[test]
fn a_skeleton_of_257_bones_fails_the_cook_naming_the_asset() {
    let dir = Dir::new();
    for (file, bones) in [("big", 257), ("fits", 256)] {
        let b = skinned(bones, &[([0, 0, 0, 0], [1.0, 0.0, 0.0, 0.0])]);
        dir.write(
            &format!("models/{file}.gltf"),
            &b.gltf(&format!("{file}.bin")),
        );
        dir.write(&format!("models/{file}.bin"), &b.bin);
    }
    let report = dir.cook();
    assert_eq!(report.errors.len(), 1, "{:?}", report.errors);
    let error = &report.errors[0];
    assert!(error.starts_with("models/big.gltf: "), "{error}");
    assert!(error.contains("257 bones"), "{error}");
    assert_eq!(cooked(&report, "fits.gltf").bones.len(), 256);
}

// req: ENG-REN-014
#[test]
fn authored_levels_of_detail_cook_to_exactly_those_levels() {
    let mut b = Builder::new();
    let (p0, i0) = strip(40);
    let (p1, i1) = strip(10);
    let fine = b.primitive(&p0, &i0);
    let coarse = b.primitive(&p1, &i1);
    let m0 = b.mesh("Rock", vec![fine]);
    let m1 = b.mesh("Rock_coarse", vec![coarse]);
    b.node(json!({"name": "Rock_LOD0", "mesh": m0}), true);
    b.node(json!({"name": "Rock_LOD1", "mesh": m1}), true);
    let mesh = b.import().unwrap().mesh;
    // One node and one primitive, with the 2 authored levels as its levels.
    assert_eq!(mesh.nodes.len(), 1);
    assert_eq!(mesh.primitives.len(), 1);
    let triangles: Vec<usize> = mesh.primitives[0]
        .levels
        .iter()
        .map(Level::triangles)
        .collect();
    assert_eq!(triangles, [40, 10]);
    assert_eq!(mesh.info().levels, 2);
}

#[test]
fn a_plain_name_is_level_0_and_a_missing_level_fails() {
    let mut b = Builder::new();
    let (p, i) = strip(4);
    let prim = b.primitive(&p, &i);
    let m = b.mesh("Tree", vec![prim]);
    b.node(json!({"name": "Tree", "mesh": m}), true);
    b.node(json!({"name": "tree_lod1", "mesh": m}), true);
    assert_eq!(b.import().unwrap().mesh.primitives[0].levels.len(), 2);
    b.node(json!({"name": "Tree_LOD3", "mesh": m}), true);
    let error = b.import().unwrap_err();
    assert!(error.contains("level of detail 3 but no 2"), "{error}");
}

// req: ENG-REN-050
#[test]
fn a_gltf_light_is_imported_and_placed_with_every_instance() {
    let mut b = Builder::new();
    let (p, i) = cube();
    let prim = b.primitive(&p, &i);
    let m = b.mesh("Torch", vec![prim]);
    b.json["extensionsUsed"] = json!(["KHR_lights_punctual"]);
    b.json["extensions"] = json!({"KHR_lights_punctual": {"lights": [
        {"name": "flame", "type": "point", "color": [1.0, 0.6, 0.2], "intensity": 40.0, "range": 6.0},
        {"name": "glow", "type": "point", "intensity": 10.0},
    ]}});
    let flame = b.node(
        json!({"name": "flame", "translation": [0.0, 0.5, 0.0],
               "extensions": {"KHR_lights_punctual": {"light": 0}}}),
        false,
    );
    let glow = b.node(
        json!({"name": "glow", "extensions": {"KHR_lights_punctual": {"light": 1}}}),
        false,
    );
    b.node(
        json!({"name": "Torch", "mesh": m, "scale": [2.0, 2.0, 2.0], "children": [flame, glow]}),
        true,
    );
    let mesh = b.import().unwrap().mesh;
    assert_eq!(mesh.lights.len(), 2);
    // A light without a range ends where its reach falls to the cutoff.
    assert!((mesh.lights[1].range - (10.0 / LIGHT_CUTOFF).sqrt()).abs() < 1e-4);

    // Placed as 3 scenery items: 3 lights at the torches' flames, each with the light's
    // color and range.
    let area: Arc<str> = Arc::from("village");
    let places = [
        Vec3::new(10.0, 0.0, 0.0),
        Vec3::new(0.0, 0.0, -5.0),
        Vec3::new(3.0, 1.0, 3.0),
    ];
    let mut scene = crate::Scene::new();
    for at in places {
        for light in mesh.placed_lights(Affine3A::from_translation(at), &area) {
            scene.add_light(light);
        }
    }
    let flames: Vec<LocalLight> = places
        .iter()
        .map(|&at| mesh.placed_lights(Affine3A::from_translation(at), &area)[0].clone())
        .collect();
    for (light, at) in flames.iter().zip(places) {
        // The node's scale of 2 doubles the flame's height above the torch's origin.
        assert!((light.position - (at + Vec3::new(0.0, 1.0, 0.0))).length() < 1e-5);
        assert_eq!(light.color, Vec3::new(1.0, 0.6, 0.2));
        assert_eq!((light.intensity, light.range), (40.0, 6.0));
        assert_eq!(light.shape, LightShape::Point);
    }
}

#[test]
fn a_spot_light_points_down_its_node_and_a_directional_one_is_left_out_with_a_warning() {
    let mut b = Builder::new();
    b.json["extensions"] = json!({"KHR_lights_punctual": {"lights": [
        {"type": "spot", "intensity": 5.0, "range": 3.0, "spot": {"outerConeAngle": 0.5}},
        {"name": "sun", "type": "directional"},
    ]}});
    // Rotated a quarter turn about X: -Z turns to -Y.
    let r = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
    b.node(
        json!({"name": "lamp", "rotation": r.to_array(),
               "extensions": {"KHR_lights_punctual": {"light": 0}}}),
        true,
    );
    b.node(
        json!({"name": "sky", "extensions": {"KHR_lights_punctual": {"light": 1}}}),
        true,
    );
    let imported = b.import().unwrap();
    assert_eq!(imported.mesh.lights.len(), 1);
    let LightShape::Spot {
        direction, outer, ..
    } = imported.mesh.lights[0].shape
    else {
        panic!("not a spot light");
    };
    assert!((direction - Vec3::NEG_Y).length() < 1e-5, "{direction}");
    assert_eq!(outer, 0.5);
    assert_eq!(imported.warnings.len(), 1);
    assert!(imported.warnings[0].contains("`sun`"));
}

// req: ENG-ASSET-056
#[test]
fn a_scale_that_isnt_uniform_is_baked_into_the_vertices_with_one_warning() {
    let mut b = Builder::new();
    let (p, i) = cube();
    let prim = b.primitive(&p, &i);
    let m = b.mesh("Crate", vec![prim]);
    b.node(
        json!({"name": "Tall crate", "mesh": m, "scale": [1.0, 2.0, 1.0], "translation": [0.0, 1.0, 0.0]}),
        true,
    );
    let dir = Dir::new();
    dir.write("models/crate.gltf", &b.gltf("crate.bin"));
    dir.write("models/crate.bin", &b.bin);
    let report = dir.cook();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    let warning = &report.warnings[0];
    assert!(
        warning.starts_with("models/crate.gltf: ") && warning.contains("`Tall crate`"),
        "{warning}"
    );
    let mesh = cooked(&report, "crate.gltf");
    // The source cube is 1 m tall; the cooked mesh's bounds are 2 m tall.
    let size = mesh.bounds_max - mesh.bounds_min;
    assert!((size - Vec3::new(1.0, 2.0, 1.0)).length() < 1e-5, "{size}");
    assert_eq!(mesh.nodes[0].scale, 1.0);
    assert_eq!(mesh.nodes[0].translation, Vec3::new(0.0, 1.0, 0.0));
    // Normals of the stretched faces stay unit length.
    for v in &mesh.primitives[0].levels[0].vertices {
        assert!((v.normal.length() - 1.0).abs() < 1e-5);
    }
}

#[test]
fn a_uniform_scale_stays_on_the_node_without_a_warning() {
    let mut b = Builder::new();
    let (p, i) = cube();
    let prim = b.primitive(&p, &i);
    let m = b.mesh("Crate", vec![prim]);
    b.node(
        json!({"name": "Big", "mesh": m, "scale": [3.0, 3.0, 3.0]}),
        true,
    );
    let imported = b.import().unwrap();
    assert!(imported.warnings.is_empty());
    assert_eq!(imported.mesh.nodes[0].scale, 3.0);
    let info = imported.mesh.info();
    assert!((info.bounds.radius - 3.0 * 0.75f32.sqrt()).abs() < 1e-5);
    assert_eq!(imported.other_files, [PathBuf::from("models/test.bin")]);
}

#[test]
fn glb_and_gltf_cook_to_the_same_mesh_which_survives_encoding() {
    let mut b = Builder::new();
    let (p, i) = strip(6);
    let flat: Vec<f32> = p.iter().flat_map(|x| [x.x, x.z]).collect();
    let mut prim = b.primitive(&p, &i);
    prim["attributes"]["TEXCOORD_0"] = json!(b.floats(&flat, "VEC2", 2));
    let m = b.mesh("Floor", vec![prim]);
    b.node(json!({"name": "Floor", "mesh": m}), true);
    let from_gltf = b.import().unwrap().mesh;
    let from_glb = gltf::import(&b.glb(), Path::new("models/floor.glb"), &|_| None)
        .unwrap()
        .mesh;
    assert_eq!(from_gltf, from_glb);
    // Texture coordinates of 1 unit per meter, and normals computed facing up or down.
    assert!((from_gltf.uv_density - 1.0).abs() < 1e-5);
    assert!(from_gltf.primitives[0].levels[0].vertices[0].normal.y.abs() > 0.99);
    let bytes = from_gltf.encode();
    assert_eq!(MeshData::decode(&bytes).unwrap(), from_gltf);
    assert!(MeshData::decode(&bytes[..bytes.len() - 1]).is_err());
}

#[test]
fn a_missing_buffer_fails_naming_it() {
    let mut b = Builder::new();
    let (p, i) = strip(2);
    let prim = b.primitive(&p, &i);
    let m = b.mesh("Floor", vec![prim]);
    b.node(json!({"mesh": m}), true);
    let error =
        gltf::import(&b.gltf("gone.bin"), Path::new("models/f.gltf"), &|_| None).unwrap_err();
    assert!(error.contains("`gone.bin`"), "{error}");
}

/// A unit UV sphere of `2 * segments * (rings - 1)` triangles, with a texture seam where its
/// longitude wraps and at its poles: vertices there share a position but not their texture
/// coordinates.
fn uv_sphere(segments: u32, rings: u32) -> (Vec<Vec3>, Vec<f32>, Vec<u32>) {
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    for r in 0..=rings {
        for c in 0..=segments {
            let theta = std::f32::consts::PI * r as f32 / rings as f32;
            let phi = std::f32::consts::TAU * (c % segments) as f32 / segments as f32;
            let p = match r {
                0 => Vec3::Y,
                _ if r == rings => Vec3::NEG_Y,
                _ => Vec3::new(
                    theta.sin() * phi.cos(),
                    theta.cos(),
                    theta.sin() * phi.sin(),
                ),
            };
            positions.push(p);
            uvs.extend([c as f32 / segments as f32, r as f32 / rings as f32]);
        }
    }
    let at = |r: u32, c: u32| r * (segments + 1) + c;
    let mut indices = Vec::new();
    for r in 0..rings {
        for c in 0..segments {
            let (a, b, d, e) = (at(r, c), at(r + 1, c), at(r + 1, c + 1), at(r, c + 1));
            if r != 0 {
                indices.extend([a, d, e]);
            }
            if r != rings - 1 {
                indices.extend([a, b, d]);
            }
        }
    }
    (positions, uvs, indices)
}

/// A glTF of one sphere node; with `skinned`, two bones blend from the bottom to the top.
fn sphere_gltf(segments: u32, rings: u32, skinned: bool) -> Builder {
    let mut b = Builder::new();
    let (positions, uvs, indices) = uv_sphere(segments, rings);
    let mut prim = b.primitive(&positions, &indices);
    prim["attributes"]["TEXCOORD_0"] = json!(b.floats(&uvs, "VEC2", 2));
    let mesh = if skinned {
        let joints: Vec<u16> = positions.iter().flat_map(|_| [0, 1, 0, 0]).collect();
        let weights: Vec<f32> = positions
            .iter()
            .flat_map(|p| {
                let top = ((p.y + 1.0) / 2.0).clamp(0.0, 1.0);
                [1.0 - top, top, 0.0, 0.0]
            })
            .collect();
        prim["attributes"]["JOINTS_0"] = json!(b.u16s(&joints, "VEC4", 4));
        prim["attributes"]["WEIGHTS_0"] = json!(b.floats(&weights, "VEC4", 4));
        b.mesh("Body", vec![prim])
    } else {
        b.mesh("Ball", vec![prim])
    };
    if skinned {
        let lower = b.node(json!({"name": "lower"}), false);
        let upper = b.node(json!({"name": "upper"}), false);
        b.node(
            json!({"name": "Armature", "children": [lower, upper]}),
            true,
        );
        let skin = b.push("skins", json!({"joints": [lower, upper]}));
        b.node(json!({"name": "Body", "mesh": mesh, "skin": skin}), true);
    } else {
        b.node(json!({"name": "Ball", "mesh": mesh}), true);
    }
    b
}

/// Asserts that triangles form a closed surface, without a crack: every edge between two
/// positions is shared by an even number of triangles, 2 or more where simplification pinched
/// the surface.
fn assert_closed(positions: &[Vec3], indices: &[u32]) {
    let edges = edges_by_position(positions, indices);
    let open = edges.values().filter(|&&n| n % 2 == 1).count();
    assert_eq!(
        open,
        0,
        "{open} open edges in {} triangles",
        indices.len() / 3
    );
}

/// Each undirected edge between two positions with the number of triangles that use it.
fn edges_by_position(positions: &[Vec3], indices: &[u32]) -> BTreeMap<[[u32; 3]; 2], usize> {
    let key = |i: u32| {
        positions[i as usize]
            .to_array()
            .map(|x| (x + 0.0).to_bits())
    };
    let mut edges = BTreeMap::new();
    for t in indices.as_chunks::<3>().0 {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            let (a, b) = (key(a), key(b));
            assert_ne!(a, b, "a degenerate triangle");
            *edges
                .entry(if a < b { [a, b] } else { [b, a] })
                .or_default() += 1;
        }
    }
    edges
}

// req: ENG-REN-013
#[test]
fn a_10000_triangle_mesh_cooks_to_3_extra_levels_each_at_most_55_percent_of_the_last() {
    let dir = Dir::new();
    let b = sphere_gltf(100, 51, false);
    dir.write("models/ball.gltf", &b.gltf("ball.bin"));
    dir.write("models/ball.bin", &b.bin);
    let report = dir.cook();
    let mesh = cooked(&report, "ball.gltf");
    let triangles: Vec<usize> = mesh.primitives[0]
        .levels
        .iter()
        .map(Level::triangles)
        .collect();
    assert_eq!(triangles[0], 10_000);
    assert!(triangles.len() > 3, "{triangles:?}");
    for pair in triangles.windows(2) {
        assert!(pair[1] * 100 <= pair[0] * 55, "{triangles:?}");
    }
    assert_eq!(mesh.info().levels as usize, triangles.len());
    // The levels stay closed: simplifying collapsed the seam's vertices together.
    for level in &mesh.primitives[0].levels {
        let positions: Vec<Vec3> = level.vertices.iter().map(|v| v.position).collect();
        assert_closed(&positions, &level.indices);
    }
}

// req: ENG-REN-013
#[test]
fn a_skinned_mesh_gets_levels_that_animate_without_detached_vertices() {
    let mesh = sphere_gltf(100, 51, true).import().unwrap().mesh;
    let levels = &mesh.primitives[0].levels;
    assert!(mesh.primitives[0].skinned);
    assert!(levels.len() > 3, "{}", levels.len());
    // A pose that bends the upper bone away from the lower one.
    let bones = [
        Mat4::IDENTITY,
        Mat4::from_rotation_translation(Quat::from_rotation_z(1.0), Vec3::new(0.3, 0.2, 0.0)),
    ];
    let skin = |v: &Vertex| {
        v.joints
            .iter()
            .zip(v.weights)
            .map(|(&j, w)| bones[j as usize].transform_point3(v.position) * w)
            .sum::<Vec3>()
    };
    let finest: Vec<Vertex> = levels[0].vertices.clone();
    for level in levels {
        // Every vertex is one of the finest level's, with its own bone influences.
        for v in &level.vertices {
            assert!(finest.contains(v));
        }
        // Posed, each level is still a closed surface: no vertex came apart from its seam.
        let posed: Vec<Vec3> = level.vertices.iter().map(skin).collect();
        assert_closed(&posed, &level.indices);
    }
}

// req: ENG-REN-013
#[test]
fn a_300_triangle_mesh_gets_no_generated_levels() {
    // 2 * 10 * 15 triangles.
    let mesh = sphere_gltf(10, 16, false).import().unwrap().mesh;
    assert_eq!(mesh.primitives[0].levels.len(), 1);
    assert_eq!(mesh.primitives[0].levels[0].triangles(), 300);
    // 500 triangles is enough: 250 and 125 are generated, and 62 would be too few.
    let mesh = sphere_gltf(10, 26, false).import().unwrap().mesh;
    let triangles: Vec<usize> = mesh.primitives[0]
        .levels
        .iter()
        .map(Level::triangles)
        .collect();
    assert_eq!(triangles.len(), 3, "{triangles:?}");
    assert_eq!(triangles[0], 500);
}

/// A tree: a trunk strip from the ground to 4 m without vertex colors, and leaves from 3 m to
/// 5 m whose vertex colors' red channel rises from 0.25 to 1.
fn tree() -> Builder {
    let mut b = Builder::new();
    let trunk_at = [0.0, 0.0, 4.0, 4.0].map(|y| Vec3::new(0.0, y, 0.0));
    let trunk_at = [
        trunk_at[0] + Vec3::X * -0.1,
        trunk_at[1] + Vec3::X * 0.1,
        trunk_at[2] + Vec3::X * 0.1,
        trunk_at[3] + Vec3::X * -0.1,
    ];
    let trunk = b.primitive(&trunk_at, &[0, 1, 2, 0, 2, 3]);
    let leaves_at = [
        Vec3::new(-1.0, 3.0, 0.0),
        Vec3::new(1.0, 3.0, 0.0),
        Vec3::new(1.0, 5.0, 0.0),
        Vec3::new(-1.0, 5.0, 0.0),
    ];
    let mut leaves = b.primitive(&leaves_at, &[0, 1, 2, 0, 2, 3]);
    let colors: Vec<f32> = [0.25, 0.5, 1.0, 0.75]
        .iter()
        .flat_map(|&r| [r, 0.0, 0.0, 1.0])
        .collect();
    leaves["attributes"]["COLOR_0"] = json!(b.floats(&colors, "VEC4", 4));
    let m = b.mesh("Tree", vec![trunk, leaves]);
    b.node(json!({"name": "Tree", "mesh": m}), true);
    b
}

/// The sway weights of a cooked mesh's primitive.
fn sway_of(mesh: &MeshData, primitive: usize) -> Vec<f32> {
    mesh.primitives[primitive].levels[0]
        .vertices
        .iter()
        .map(|v| v.sway)
        .collect()
}

// req: ENG-REN-037
#[test]
fn a_vegetation_mesh_sways_by_its_vertex_colors_or_else_by_height() {
    let dir = Dir::new();
    let b = tree();
    dir.write("models/tree.gltf", &b.gltf("tree.bin"));
    dir.write("models/tree.bin", &b.bin);

    // Not flagged: nothing sways, vertex colors or not.
    let report = dir.cook();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let still = cooked(&report, "tree.gltf");
    assert!(
        still
            .primitives
            .iter()
            .all(|p| p.levels[0].vertices.iter().all(|v| v.sway == 0.0))
    );

    // Flagged by an import rule: the leaves sway by their colors' red channel, the trunk by
    // its height as a share of the tree's 5 m, so its base stays still.
    dir.write(
        "models/import-rules.toml",
        b"[[rule]]\nfiles = \"tree.*\"\nvegetation = true\n",
    );
    let report = dir.cook();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let tree = cooked(&report, "tree.gltf");
    assert_eq!(sway_of(&tree, 0), vec![0.0, 0.0, 0.8, 0.8]);
    assert_eq!(sway_of(&tree, 1), vec![0.25, 0.5, 1.0, 0.75]);
    assert_eq!(MeshData::decode(&tree.encode()).unwrap(), tree);

    // A value that isn't true or false fails the cook.
    dir.write(
        "models/import-rules.toml",
        b"[[rule]]\nfiles = \"tree.*\"\nvegetation = \"yes\"\n",
    );
    let report = dir.cook();
    assert_eq!(report.errors.len(), 1, "{:?}", report.errors);
    assert!(
        report.errors[0].contains("vegetation"),
        "{:?}",
        report.errors
    );
}

/// A crate mesh, with collision nodes beside it and below it if `collision`.
fn crate_with_collision(collision: bool) -> Builder {
    let mut b = Builder::new();
    let (p, i) = cube();
    let mut children = Vec::new();
    if collision {
        let prim = b.primitive(&p, &i);
        let mesh = b.mesh("lid", vec![prim]);
        children.push(b.node(json!({"name": "UBX_lid", "mesh": mesh}), false));
        for name in ["UCX_crate", "UTM_crate_floor"] {
            let prim = b.primitive(&p, &i);
            let mesh = b.mesh(name, vec![prim]);
            let node = json!({"name": name, "mesh": mesh, "translation": [0.0, 1.0, 0.0]});
            b.node(node, true);
        }
    }
    let prim = b.primitive(&p, &i);
    let mesh = b.mesh("crate", vec![prim]);
    b.node(
        json!({"name": "crate", "mesh": mesh, "children": children}),
        true,
    );
    b
}

// req: ENG-PHYS-040
#[test]
fn collision_nodes_cook_to_none_of_the_drawn_mesh() {
    let with = crate_with_collision(true).import().unwrap();
    let without = crate_with_collision(false).import().unwrap();
    assert_eq!(with.mesh.encode(), without.mesh.encode());
    assert_eq!(with.warnings, without.warnings);
    assert_eq!(with.mesh.nodes.len(), 1);
}

mod materials;
