use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use mudwright_assets::{AssetId, AssetKind, CookOutput, CookedPart, Cooker, KindRegistry};
use mudwright_core::math::{Quat, Vec3};
use serde_json::{Value, json};

use super::*;
use crate::{
    BodyDesc, CharacterDesc, CharacterSettings, Layer, Layers, MovementIntent, Owner, PhysicsWorld,
    ShapeError,
};

/// Builds GLB test files: one binary buffer, every node a root.
struct File {
    json: Value,
    bin: Vec<u8>,
}

impl File {
    fn new() -> Self {
        Self {
            json: json!({
                "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": []}],
                "nodes": [], "meshes": [], "accessors": [], "bufferViews": [],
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

    /// A mesh of one triangle-list primitive.
    fn mesh(&mut self, positions: &[Vec3], indices: &[u32]) -> usize {
        let pos = positions
            .iter()
            .flat_map(|p| p.to_array())
            .flat_map(f32::to_le_bytes);
        let pos = self.accessor(pos.collect(), 5126, "VEC3", positions.len());
        let idx = indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        let idx = self.accessor(idx, 5125, "SCALAR", indices.len());
        let prim = json!({"attributes": {"POSITION": pos}, "indices": idx});
        self.push("meshes", json!({"primitives": [prim]}))
    }

    /// Adds a root node.
    fn node(&mut self, node: Value) {
        let i = self.push("nodes", node);
        self.json["scenes"][0]["nodes"]
            .as_array_mut()
            .unwrap()
            .push(json!(i));
    }

    fn glb(&self) -> Vec<u8> {
        let mut j = self.json.clone();
        j["buffers"] = json!([{"byteLength": self.bin.len()}]);
        let mut text = serde_json::to_vec(&j).unwrap();
        while !text.len().is_multiple_of(4) {
            text.push(b' ');
        }
        let mut out = b"glTF".to_vec();
        out.extend(2u32.to_le_bytes());
        out.extend(((12 + 8 + text.len() + 8 + self.bin.len()) as u32).to_le_bytes());
        out.extend((text.len() as u32).to_le_bytes());
        out.extend(0x4E4F_534Au32.to_le_bytes());
        out.extend(text);
        out.extend((self.bin.len() as u32).to_le_bytes());
        out.extend(0x004E_4942u32.to_le_bytes());
        out.extend(&self.bin);
        out
    }
}

/// A box from `min` to `max`: 8 corners, 12 triangles.
fn cuboid(min: Vec3, max: Vec3) -> (Vec<Vec3>, Vec<u32>) {
    let corners = (0..8)
        .map(|i| {
            Vec3::new(
                if i & 1 == 0 { min.x } else { max.x },
                if i & 2 == 0 { min.y } else { max.y },
                if i & 4 == 0 { min.z } else { max.z },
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

fn unit_cube() -> (Vec<Vec3>, Vec<u32>) {
    cuboid(Vec3::splat(-0.5), Vec3::splat(0.5))
}

/// A glTF mesh kind standing in for render's, which physics can't depend on.
fn stand_in_mesh_kind() -> AssetKind {
    AssetKind {
        name: "test_mesh".to_owned(),
        extensions: vec!["gltf".to_owned(), "glb".to_owned()],
        cook_version: 1,
        settings: Default::default(),
        cook: Box::new(|_, _| {
            Ok(CookOutput {
                assets: vec![CookedPart {
                    sub_asset: None,
                    parts: vec![Vec::new()],
                    references: Vec::new(),
                    kind: None,
                }],
                ..CookOutput::default()
            })
        }),
        load: None,
        placeholder: true,
        adds_to: None,
    }
}

fn kinds() -> KindRegistry {
    let mut kinds = KindRegistry::new();
    kinds.register(stand_in_mesh_kind());
    kinds.register(collision_kind());
    kinds
}

/// Cooks a file as `models/test.glb` and loads its collision sub-asset.
fn cook_collision(file: &File) -> CollisionAsset {
    cook_ruled(file, None)
}

/// Cooks a file as `models/test.glb`, under the import rules file `rules` in `models` if
/// there is one, and loads its collision sub-asset.
fn cook_ruled(file: &File, rules: Option<&str>) -> CollisionAsset {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir: PathBuf = std::env::temp_dir().join(format!(
        "mudwright-collision-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::write(dir.join("models/test.glb"), file.glb()).unwrap();
    if let Some(rules) = rules {
        std::fs::write(dir.join("models/import-rules.toml"), rules).unwrap();
    }
    let kinds = kinds();
    let report = Cooker::new(&kinds, &dir).cook_all();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let result = report
        .results
        .values()
        .find(|r| r.file == Path::new("models/test.glb"))
        .unwrap();
    let asset = result
        .assets
        .iter()
        .find(|a| a.name == "models/test#collision")
        .unwrap();
    assert_eq!(asset.kind, collision_kind().id());
    assert!(result.assets[0].sub_assets.contains(&asset.id));
    let value = (collision_kind().load.unwrap())(0, asset.parts[0].clone().into()).unwrap();
    value.downcast_ref::<CollisionAsset>().unwrap().clone()
}

/// Whether two point sets are the same, in any order, within `tolerance`.
fn same_points(a: &[Vec3], b: &[Vec3], tolerance: f32) -> bool {
    a.len() == b.len()
        && a.iter()
            .all(|p| b.iter().any(|q| p.distance(*q) <= tolerance))
}

/// A fence of 10 planks set alternately 3 cm forward and back, between two rails, so its own
/// surface would snag a character; with a `UCX_` box around it if `hull`.
fn fence(hull: bool) -> File {
    let mut file = File::new();
    let (mut positions, mut indices) = (Vec::new(), Vec::new());
    let mut add = |(p, i): (Vec<Vec3>, Vec<u32>)| {
        let base = positions.len() as u32;
        positions.extend(p);
        indices.extend(i.iter().map(|i| i + base));
    };
    for k in 0..10 {
        let (x, z) = (k as f32 * 0.25, if k % 2 == 0 { 0.03 } else { -0.03 });
        add(cuboid(
            Vec3::new(x - 0.05, 0.0, z - 0.025),
            Vec3::new(x + 0.05, 1.2, z + 0.025),
        ));
    }
    for y in [0.3, 0.9] {
        add(cuboid(
            Vec3::new(-0.15, y, 0.055),
            Vec3::new(2.4, y + 0.1, 0.085),
        ));
    }
    let mesh = file.mesh(&positions, &indices);
    file.node(json!({"name": "fence", "mesh": mesh}));
    if hull {
        let (p, i) = unit_cube();
        let mesh = file.mesh(&p, &i);
        file.node(json!({
            "name": "UCX_fence", "mesh": mesh,
            "translation": [1.15, 0.65, 0.0], "scale": [2.7, 1.3, 0.2],
        }));
    }
    file
}

const TICK: f32 = 1.0 / 60.0;

fn scenery_owner() -> Owner {
    Owner::Scenery {
        area: std::sync::Arc::from("test"),
        item: 0,
        asset: AssetId::of("models/test#collision"),
    }
}

/// A world with a floor at height 0 and the asset placed as static scenery.
fn world_with(asset: &CollisionAsset) -> PhysicsWorld {
    let mut w = PhysicsWorld::new(Layers::new(), TICK);
    let floor = Shape::Box {
        half_extents: Vec3::new(30.0, 0.1, 30.0),
    };
    w.add_body(BodyDesc::new(
        BodyKind::Static,
        Pose::at(Vec3::new(0.0, -0.1, 0.0)),
        floor,
        Layer::WORLD,
        scenery_owner(),
    ))
    .unwrap();
    w.add_body(BodyDesc {
        parts: asset.parts_for(BodyKind::Static),
        ..BodyDesc::new(
            BodyKind::Static,
            Pose::IDENTITY,
            Shape::Sphere { radius: 1.0 },
            Layer::WORLD,
            scenery_owner(),
        )
    })
    .unwrap();
    w
}

// req: ENG-PHYS-003
#[test]
fn a_ucx_box_around_a_detailed_fence_cooks_to_that_hull_and_a_character_slides_along_it() {
    let asset = cook_collision(&fence(true));
    let corners = cuboid(Vec3::new(-0.2, 0.0, -0.1), Vec3::new(2.5, 1.3, 0.1)).0;
    assert_eq!(asset.hull, None);
    assert_eq!(asset.parts.len(), 1);
    let (pose, Shape::ConvexHull { points }) = &asset.parts[0] else {
        panic!("{:?}", asset.parts);
    };
    assert_eq!(*pose, Pose::IDENTITY);
    assert!(same_points(points, &corners, 1e-5), "{points:?}");

    // Walking at 45° into the fence's face, the character slides along it: its distance from
    // the face holds within 1 mm, and it advances along the fence every tick.
    let mut w = world_with(&asset);
    let c = w.add_character(CharacterDesc {
        position: Vec3::new(-0.5, 0.0, -1.2),
        settings: CharacterSettings::default(),
        owner: Owner::Entity(1),
        persistent_id: 1,
    });
    let speed = CharacterSettings::default().walking_speed;
    let velocity = Vec3::new(1.0, 0.0, 1.0).normalize() * speed;
    w.set_intent(
        c,
        MovementIntent {
            velocity,
            ..MovementIntent::default()
        },
    );
    let mut sliding = Vec::new();
    let mut last = w.pose(c).unwrap().position;
    for _ in 0..150 {
        w.move_characters();
        w.step();
        let at = w.pose(c).unwrap().position;
        // Touching from the first tick that doesn't carry it toward the fence at full speed.
        if !sliding.is_empty() || at.z - last.z < 0.5 * velocity.z * TICK {
            sliding.push(at);
        }
        last = at;
    }
    assert!(
        sliding.len() > 60,
        "touched the fence for {} ticks",
        sliding.len()
    );
    let (lo, hi) = sliding.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| {
        (lo.min(p.z), hi.max(p.z))
    });
    assert!(hi - lo < 0.001, "z from {lo} to {hi}");
    assert!(hi < -0.399, "the capsule reaches into the fence: {hi}");
    // It never stalls on the fence, and keeps its speed along it.
    let steps: Vec<f32> = sliding.windows(2).map(|p| p[1].x - p[0].x).collect();
    let along = velocity.x * TICK;
    assert!(steps.iter().all(|&d| d > 0.25 * along), "{steps:?}");
    let mean = steps.iter().sum::<f32>() / steps.len() as f32;
    assert!(mean > 0.95 * along, "{mean} m per tick");
}

// req: ENG-PHYS-003
#[test]
fn primitive_prefixes_bound_their_mesh_in_the_nodes_space_and_the_render_mesh_is_ignored() {
    let mut file = File::new();
    let (p, i) = unit_cube();
    let turn = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
    let mesh = file.mesh(&p, &i);
    file.node(json!({"name": "crate", "mesh": mesh}));
    let r = turn.to_array();
    for name in ["UBX_lid", "USP_knob"] {
        let mesh = file.mesh(&p, &i);
        file.node(json!({
            "name": name, "mesh": mesh,
            "translation": [0.0, 1.0, 0.0], "rotation": r, "scale": [2.0, 1.0, 1.0],
        }));
    }
    // Points on a capsule of radius 0.3 whose axis runs 0.6 m each way.
    let mut ring: Vec<Vec3> = [(0.3, 0.0), (-0.3, 0.0), (0.0, 0.3), (0.0, -0.3)]
        .iter()
        .flat_map(|&(x, z)| [Vec3::new(x, 0.6, z), Vec3::new(x, -0.6, z)])
        .collect();
    ring.extend([Vec3::new(0.0, 0.9, 0.0), Vec3::new(0.0, -0.9, 0.0)]);
    let tris: Vec<u32> = (0..8).flat_map(|k| [k, (k + 1) % 10, 8 + k % 2]).collect();
    let mesh = file.mesh(&ring, &tris);
    file.node(json!({"name": "ucp_post", "mesh": mesh, "translation": [3.0, 0.0, 0.0]}));
    let mesh = file.mesh(&p, &i);
    file.node(json!({"name": "UTM_floor", "mesh": mesh, "translation": [0.0, -1.0, 0.0]}));

    let asset = cook_collision(&file);
    assert_eq!(asset.hull, None);
    let at = |position: Vec3, rotation: Quat| Pose { position, rotation };
    let close = |a: &Pose, b: &Pose| {
        a.position.distance(b.position) < 1e-5 && a.rotation.dot(b.rotation).abs() > 1.0 - 1e-6
    };
    let [
        (lid, Shape::Box { half_extents }),
        (knob, Shape::Sphere { radius }),
        (
            post,
            Shape::Capsule {
                half_height,
                radius: post_radius,
            },
        ),
        (floor, Shape::TriMesh { vertices, .. }),
    ] = asset.parts.as_slice()
    else {
        panic!("{:?}", asset.parts);
    };
    assert!(close(lid, &at(Vec3::Y, turn)));
    assert!(half_extents.distance(Vec3::new(1.0, 0.5, 0.5)) < 1e-6);
    assert!(close(knob, &at(Vec3::Y, turn)));
    assert!((radius - 3f32.sqrt() * 0.5 * 2.0).abs() < 1e-5);
    assert!(close(post, &at(Vec3::new(3.0, 0.0, 0.0), Quat::IDENTITY)));
    assert!((half_height - 0.6).abs() < 1e-5 && (post_radius - 0.3).abs() < 1e-5);
    assert_eq!(*floor, Pose::IDENTITY);
    let moved: Vec<Vec3> = p.iter().map(|v| *v - Vec3::Y).collect();
    assert!(same_points(vertices, &moved, 1e-6));
}

/// A bumpy sphere of radius about 0.5 m, centered 1 m up: `segments` around, `rings` from
/// pole to pole, with the seam's vertices repeated as exporters write them.
fn bumpy_sphere(segments: u32, rings: u32) -> (Vec<Vec3>, Vec<u32>) {
    let mut positions = Vec::new();
    for r in 0..=rings {
        let theta = std::f32::consts::PI * r as f32 / rings as f32;
        for s in 0..=segments {
            let phi = std::f32::consts::TAU * s as f32 / segments as f32;
            let radius = 0.5 + 0.03 * (5.0 * theta).sin() * (4.0 * phi).sin();
            positions.push(
                Vec3::new(
                    theta.sin() * phi.cos(),
                    theta.cos(),
                    theta.sin() * phi.sin(),
                ) * radius
                    + Vec3::Y,
            );
        }
    }
    let mut indices = Vec::new();
    for r in 0..rings {
        for s in 0..segments {
            let a = r * (segments + 1) + s;
            let b = a + segments + 1;
            indices.extend([a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    (positions, indices)
}

/// The distance from `p` to the triangle `abc` (Ericson, Real-Time Collision Detection 5.1.5).
fn to_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> f32 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return p.distance(a);
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return p.distance(b);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return p.distance(a + ab * (d1 / (d1 - d3)));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return p.distance(c);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return p.distance(a + ac * (d2 / (d2 - d6)));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        return p.distance(b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6))));
    }
    let denom = 1.0 / (va + vb + vc);
    p.distance(a + ab * (vb * denom) + ac * (vc * denom))
}

/// The one-sided Hausdorff distance from mesh `a` to mesh `b`, sampled at `a`'s vertices,
/// edge midpoints, and triangle centers.
fn one_sided(a: (&[Vec3], &[[u32; 3]]), b: (&[Vec3], &[[u32; 3]])) -> f32 {
    let corners = |t: &[u32; 3], v: &[Vec3]| t.map(|i| v[i as usize]);
    let mut samples: Vec<Vec3> = a.0.to_vec();
    for t in a.1 {
        let [p, q, r] = corners(t, a.0);
        samples.extend([
            (p + q + r) / 3.0,
            (p + q) / 2.0,
            (q + r) / 2.0,
            (r + p) / 2.0,
        ]);
    }
    samples
        .iter()
        .map(|&s| {
            b.1.iter()
                .map(|t| {
                    let [p, q, r] = corners(t, b.0);
                    to_triangle(s, p, q, r)
                })
                .fold(f32::MAX, f32::min)
        })
        .fold(0.0, f32::max)
}

// req: ENG-PHYS-004
#[test]
fn a_file_without_collision_cooks_to_a_simplified_triangle_mesh_and_a_hull_of_64_vertices() {
    let (positions, indices) = bumpy_sphere(48, 24);
    let mut file = File::new();
    let mesh = file.mesh(&positions, &indices);
    file.node(json!({"name": "boulder", "mesh": mesh}));
    // A coarser level of detail, set aside where any use of it would show.
    let (p, i) = unit_cube();
    let mesh = file.mesh(&p, &i);
    file.node(json!({"name": "boulder_LOD1", "mesh": mesh, "translation": [10.0, 0.0, 0.0]}));
    let asset = cook_collision(&file);

    // Used as scenery: a triangle mesh within 2 cm of the render mesh, both ways.
    let [
        (
            pose,
            Shape::TriMesh {
                vertices,
                triangles,
            },
        ),
    ] = asset.parts.as_slice()
    else {
        panic!("{:?}", asset.parts);
    };
    assert_eq!(*pose, Pose::IDENTITY);
    let source: Vec<[u32; 3]> = indices.as_chunks::<3>().0.to_vec();
    assert!(
        triangles.len() < source.len() / 2,
        "{} triangles",
        triangles.len()
    );
    assert!(vertices.iter().all(|v| v.x < 1.0));
    let there = one_sided((vertices, triangles), (&positions, &source));
    let back = one_sided((&positions, &source), (vertices, triangles));
    assert!(
        there.max(back) <= SIMPLIFY_ERROR,
        "Hausdorff {there} / {back}"
    );

    // Used as a loose object: a convex hull of at most 64 of the render mesh's vertices.
    assert!(hull_vertices(&positions).unwrap().len() > MAX_HULL_VERTICES);
    let Some(Shape::ConvexHull { points }) = &asset.hull else {
        panic!("{:?}", asset.hull);
    };
    assert!((4..=MAX_HULL_VERTICES).contains(&points.len()));
    assert!(
        points
            .iter()
            .all(|p| positions.iter().any(|q| p.distance(*q) < 1e-6))
    );
    // It still reaches the sphere's extremes within the bumps.
    let reach = |d: Vec3| {
        points
            .iter()
            .map(|p| (*p - Vec3::Y).dot(d))
            .fold(f32::MIN, f32::max)
    };
    for d in [
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Y,
        Vec3::NEG_Y,
        Vec3::Z,
        Vec3::NEG_Z,
    ] {
        assert!(reach(d) > 0.45, "{d}: {}", reach(d));
    }

    // Both become bodies of their kind; the triangle mesh can't be a loose object's.
    let mut w = PhysicsWorld::new(Layers::new(), TICK);
    let body = |kind, parts| BodyDesc {
        parts,
        ..BodyDesc::new(
            kind,
            Pose::IDENTITY,
            Shape::Sphere { radius: 1.0 },
            Layer::WORLD,
            scenery_owner(),
        )
    };
    let static_parts = asset.parts_for(BodyKind::Static);
    assert!(
        w.add_body(body(BodyKind::Static, static_parts.clone()))
            .is_ok()
    );
    let loose = BodyDesc {
        layer: Layer::LOOSE_OBJECT,
        ..body(BodyKind::Dynamic, asset.parts_for(BodyKind::Dynamic))
    };
    assert!(w.add_body(loose).is_ok());
    assert_eq!(
        w.add_body(body(BodyKind::Dynamic, static_parts)),
        Err(ShapeError::NoInside)
    );
}

// req: ENG-PHYS-005
#[test]
fn the_collision_kind_has_no_placeholder_and_a_corrupted_asset_fails_to_load() {
    let kind = collision_kind();
    assert!(!kind.placeholder);
    // Before any cook, the collision sub-asset of a glTF file is known to be of this kind, so
    // a failed cook leaves it without a placeholder even though meshes have one.
    let kinds = kinds();
    assert!(
        !kinds
            .of_asset("glb", Some(COLLISION_SUB_ASSET))
            .unwrap()
            .placeholder
    );
    assert!(kinds.of_asset("glb", None).unwrap().placeholder);

    let load = kind.load.unwrap();
    let asset = CollisionAsset {
        parts: vec![
            (
                Pose::at(Vec3::Y),
                Shape::Box {
                    half_extents: Vec3::ONE,
                },
            ),
            (
                Pose::IDENTITY,
                Shape::TriMesh {
                    vertices: vec![Vec3::ZERO, Vec3::X, Vec3::Z],
                    triangles: vec![[0, 1, 2]],
                },
            ),
        ],
        hull: Some(Shape::ConvexHull {
            points: cuboid(Vec3::ZERO, Vec3::ONE).0,
        }),
        surface: Some("stone".into()),
    };
    let bytes = asset.encode();
    assert_eq!(CollisionAsset::decode(&bytes), Ok(asset));
    // Every cut fails, and no flipped byte panics.
    for len in 0..bytes.len() {
        assert!(
            load(0, bytes[..len].to_vec().into()).is_err(),
            "cut at {len}"
        );
    }
    for at in 0..bytes.len() {
        let mut bad = bytes.clone();
        bad[at] ^= 0xA5;
        let _ = load(0, bad.into());
    }
    let mut huge = bytes.clone();
    huge[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(load(0, huge.into()).is_err());
}

#[test]
fn a_flat_ucx_node_fails_the_cook_naming_it() {
    let mut file = File::new();
    let flat = [Vec3::ZERO, Vec3::X, Vec3::Z, Vec3::new(1.0, 0.0, 1.0)];
    let mesh = file.mesh(&flat, &[0, 1, 2, 1, 3, 2]);
    file.node(json!({"name": "UCX_sheet", "mesh": mesh}));
    let bytes = file.glb();
    let error = cook(&bytes, Path::new("models/test.glb"), &|_| None).unwrap_err();
    assert!(error.contains("UCX_sheet"), "{error}");
}

// req: ENG-MOD-034
#[test]
fn a_ucx_node_over_4096_vertices_fails_the_cook_naming_it() {
    let (positions, indices) = bumpy_sphere(64, 64);
    assert!(positions.len() > MAX_AUTHORED_HULL_VERTICES);
    let mut file = File::new();
    let mesh = file.mesh(&positions, &indices);
    file.node(json!({"name": "UCX_ball", "mesh": mesh}));
    let error = cook(&file.glb(), Path::new("models/test.glb"), &|_| None).unwrap_err();
    assert!(
        error.contains("UCX_ball") && error.contains("over the limit of 4096"),
        "{error}"
    );
}

#[test]
fn a_volume_takes_the_generated_hull_or_authored_shapes_with_an_inside_never_a_triangle_mesh() {
    let (p, i) = unit_cube();
    let cooked = |names: &[&str]| {
        let mut file = File::new();
        for (k, name) in names.iter().enumerate() {
            let mesh = file.mesh(&p, &i);
            file.node(
                json!({"name": name, "mesh": mesh, "translation": [k as f32 * 3.0, 0.0, 0.0]}),
            );
        }
        cook_collision(&file)
    };
    // Generated: the hull, as a loose object takes it.
    let generated = cooked(&["rock"]);
    assert_eq!(
        generated.volume_parts(),
        Some(generated.parts_for(BodyKind::Dynamic))
    );
    // Authored hulls and primitives: all of them.
    let solid = cooked(&["UCX_a", "UBX_b", "USP_c"]);
    assert_eq!(solid.volume_parts(), Some(solid.parts.clone()));
    // A triangle mesh alone, or among other shapes: none.
    assert_eq!(cooked(&["UTM_floor"]).volume_parts(), None);
    assert_eq!(cooked(&["UCX_a", "UTM_floor"]).volume_parts(), None);
}

// req: ENG-AUD-027
#[test]
fn an_import_rule_tags_a_collision_asset_with_its_surface_and_a_file_without_one_is_untagged() {
    let tagged = cook_ruled(
        &fence(true),
        Some("[[rule]]\nfiles = \"test.*\"\nsurface = \"wood\"\n"),
    );
    assert_eq!(tagged.surface.as_deref(), Some("wood"));
    assert_eq!(tagged.parts, cook_collision(&fence(true)).parts);
    let untagged = cook_ruled(
        &fence(true),
        Some("[[rule]]\nfiles = \"other.*\"\nsurface = \"wood\"\n"),
    );
    assert_eq!(untagged.surface, None);
    let decoded = CollisionAsset::decode(&tagged.encode()).unwrap();
    assert_eq!(decoded.surface.as_deref(), Some("wood"));
}
