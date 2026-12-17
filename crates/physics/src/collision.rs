//! The collision asset kind (ENG-PHYS, Collision shapes): cooked from the glTF files that
//! render's meshes come from, as the sub-asset [`COLLISION_SUB_ASSET`] of each, from its
//! authored collision nodes or generated from its render mesh.

use std::any::Any;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use meshoptimizer as mo;
use mudwright_assets::{AddsTo, AssetKind, CookOutput, CookedPart, Setting};
use mudwright_core::math::{Mat4, Vec3};
use mudwright_gltf::{
    CollisionPrefix, Gltf, Value, array, collision_prefix, index, load_buffers, lod_suffix, name,
    parse,
};
use parry3d::query::PointQuery;
use parry3d::transformation::try_convex_hull;

use crate::shape::{HeightField, Pose, Shape};
use crate::world::BodyKind;

/// The collision asset kind's name.
pub const COLLISION_KIND: &str = "collision";
/// The name of the sub-asset that holds a glTF file's collision: `<file>#collision`.
pub const COLLISION_SUB_ASSET: &str = "collision";
/// The import setting that gives a collision asset its surface tag (ENG-AUD, Sounds from
/// animation, surfaces, and effects); empty, its default, for none.
pub const SURFACE_SETTING: &str = "surface";
/// A generated convex hull has at most this many vertices.
pub const MAX_HULL_VERTICES: usize = 64;
/// The most vertices a `UCX_` node's mesh may have, so its hull cooks within the cook budget
/// (ENG-MOD-034).
pub const MAX_AUTHORED_HULL_VERTICES: usize = 4096;
/// A generated triangle mesh lies within this distance of the render mesh, in meters.
pub const SIMPLIFY_ERROR: f32 = 0.02;

/// How often the simplifier's target is halved before the mesh stays as it is.
const SIMPLIFY_TRIES: usize = 4;
/// The first word of the cooked format, with its version.
const MAGIC: u32 = 0x4C4F_4302;

/// A collision asset, as loaded.
#[derive(Clone, PartialEq, Debug)]
pub struct CollisionAsset {
    /// The authored shapes, or the generated triangle mesh, each placed in the file's space.
    pub parts: Vec<(Pose, Shape)>,
    /// The generated convex hull a loose object uses; `None` when the shapes are authored.
    pub hull: Option<Shape>,
    /// The surface tag, from the [`SURFACE_SETTING`] import setting; `None` untagged.
    pub surface: Option<Arc<str>>,
}

impl CollisionAsset {
    /// The parts of a body of this kind: a dynamic body takes the generated hull where there
    /// is one, every other body the parts.
    pub fn parts_for(&self, kind: BodyKind) -> Vec<(Pose, Shape)> {
        match (&self.hull, kind) {
            (Some(hull), BodyKind::Dynamic) => vec![(Pose::IDENTITY, hull.clone())],
            _ => self.parts.clone(),
        }
    }

    /// The parts of a body that needs an inside: a loose object, a trigger, or a water body.
    /// That is the generated hull where there is one, otherwise the authored shapes; `None`
    /// if a triangle mesh is among those, which makes the asset invalid content for such a
    /// use (ENG-PHYS-041, ENG-PHYS-065).
    pub fn volume_parts(&self) -> Option<Vec<(Pose, Shape)>> {
        match &self.hull {
            Some(hull) => Some(vec![(Pose::IDENTITY, hull.clone())]),
            None if self.parts.iter().all(|(_, s)| s.has_inside()) => Some(self.parts.clone()),
            None => None,
        }
    }

    /// The cooked bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer(Vec::new());
        w.u32(MAGIC);
        w.len(self.parts.len());
        for (pose, shape) in &self.parts {
            w.vec(pose.position);
            for x in pose.rotation.to_array() {
                w.f32(x);
            }
            w.shape(shape);
        }
        match &self.hull {
            None => w.u32(0),
            Some(hull) => {
                w.u32(1);
                w.shape(hull);
            }
        }
        let tag = self.surface.as_deref().unwrap_or("");
        w.len(tag.len());
        w.0.extend(tag.as_bytes());
        w.0
    }

    /// Reads cooked bytes; fails on anything malformed, never panics.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        let mut r = Reader(bytes);
        if r.u32()? != MAGIC {
            return Err("not a collision asset of this version".into());
        }
        let count = r.len(32)?;
        let mut parts = Vec::with_capacity(count);
        for _ in 0..count {
            let position = r.vec()?;
            let [x, y, z, w] = [r.f32()?, r.f32()?, r.f32()?, r.f32()?];
            let rotation = mudwright_core::math::Quat::from_xyzw(x, y, z, w);
            if !rotation.is_normalized() {
                return Err("a part's rotation isn't a unit quaternion".into());
            }
            parts.push((Pose { position, rotation }, r.shape()?));
        }
        let hull = match r.u32()? {
            0 => None,
            1 => Some(r.shape()?),
            other => return Err(format!("unknown hull flag {other}")),
        };
        let surface = r.text()?;
        if !r.0.is_empty() {
            return Err("trailing bytes after the collision asset".into());
        }
        Ok(CollisionAsset {
            parts,
            hull,
            surface: (!surface.is_empty()).then(|| Arc::from(surface.as_str())),
        })
    }
}

/// The collision asset kind, to register with the assets crate: it adds its sub-asset to
/// every glTF and GLB file, and has no placeholder (ENG-PHYS-005).
pub fn collision_kind() -> AssetKind {
    AssetKind {
        name: COLLISION_KIND.to_owned(),
        extensions: Vec::new(),
        cook_version: 3,
        settings: [(SURFACE_SETTING.to_owned(), Setting::String(String::new()))].into(),
        cook: Box::new(|input, read| {
            let surface = match input.settings.get(SURFACE_SETTING) {
                None => None,
                Some(v) => {
                    let tag = v
                        .as_str()
                        .ok_or("the `surface` import setting must be text")?;
                    (!tag.is_empty()).then(|| Arc::from(tag))
                }
            };
            let (mut asset, other_files) = cook(input.bytes, input.file, read)?;
            asset.surface = surface;
            Ok(CookOutput {
                assets: vec![CookedPart {
                    sub_asset: None,
                    parts: vec![asset.encode()],
                    references: Vec::new(),
                    kind: None,
                }],
                other_files,
                warnings: Vec::new(),
            })
        }),
        load: Some(Arc::new(|_, bytes: mudwright_assets::Blocks| {
            let bytes = bytes.into_vec();
            CollisionAsset::decode(&bytes).map(|a| Arc::new(a) as Arc<dyn Any + Send + Sync>)
        })),
        placeholder: false,
        adds_to: Some(AddsTo {
            extensions: vec!["gltf".to_owned(), "glb".to_owned()],
            sub_asset: Some(COLLISION_SUB_ASSET.to_owned()),
        }),
    }
}

/// Cooks a glTF file's collision. Collision nodes and everything below them are left out of
/// the render mesh, as render leaves them out of the drawn mesh, and so are coarser levels of
/// detail.
fn cook(
    bytes: &[u8],
    file: &Path,
    read: &dyn Fn(&Path) -> Option<Vec<u8>>,
) -> Result<(CollisionAsset, Vec<PathBuf>), String> {
    let (doc, bin) = parse(bytes)?;
    let (buffers, other_files) = load_buffers(&doc, bin, file, read)?;
    let g = Gltf::new(&doc, buffers);
    let parents = g.parents()?;
    let world = g.world(&parents)?;
    let nodes = array(&doc, "nodes");
    let mut authored = Vec::new();
    let mut render = Triangles::default();
    let mut stack: Vec<usize> = g.roots(&parents)?.into_iter().rev().collect();
    let mut seen = vec![false; nodes.len()];
    while let Some(n) = stack.pop() {
        if std::mem::replace(&mut seen[n], true) {
            continue;
        }
        let node = &nodes[n];
        // Generated collision comes from the finest level of detail only.
        if lod_suffix(name(node)).is_some_and(|(_, level)| level > 0) {
            continue;
        }
        let prefix = collision_prefix(name(node));
        if let Some(mesh) = index(node, "mesh") {
            let local = triangles(&g, mesh)?;
            match prefix {
                Some(p) => authored.push(
                    authored_shape(p, &local, world[n])
                        .map_err(|e| format!("collision node `{}` {e}", name(node)))?,
                ),
                None => render.append(&local, world[n]),
            }
        }
        if prefix.is_none() {
            for c in array(node, "children")
                .iter()
                .rev()
                .filter_map(Value::as_u64)
            {
                stack.push(c as usize);
            }
        }
    }
    let asset = if authored.is_empty() {
        generate(&render)
    } else {
        CollisionAsset {
            parts: authored,
            hull: None,
            surface: None,
        }
    };
    Ok((asset, other_files))
}

/// Triangles: positions, and indices in threes.
#[derive(Default)]
struct Triangles {
    positions: Vec<Vec3>,
    indices: Vec<u32>,
}

impl Triangles {
    fn append(&mut self, other: &Triangles, transform: Mat4) {
        let base = self.positions.len() as u32;
        self.positions.extend(
            other
                .positions
                .iter()
                .map(|p| transform.transform_point3(*p)),
        );
        self.indices.extend(other.indices.iter().map(|i| base + i));
    }
}

/// The triangle-list primitives of a glTF mesh, in its node's space; others are skipped, as
/// render skips them with a warning.
fn triangles(g: &Gltf<'_>, mesh: usize) -> Result<Triangles, String> {
    let mesh = array(g.doc, "meshes")
        .get(mesh)
        .ok_or_else(|| format!("mesh {mesh} doesn't exist"))?;
    let mut out = Triangles::default();
    for prim in array(mesh, "primitives") {
        if index(prim, "mode").unwrap_or(4) != 4 {
            continue;
        }
        let attrs = prim.get("attributes").unwrap_or(&Value::Null);
        let Some(pos) = index(attrs, "POSITION") else {
            continue;
        };
        let (values, comps) = g.accessor(pos)?;
        if comps != 3 {
            return Err(format!("accessor {pos} holds positions that aren't 3D"));
        }
        let count = values.len() / 3;
        let local = Triangles {
            positions: values
                .as_chunks::<3>()
                .0
                .iter()
                .map(|[x, y, z]| Vec3::new(*x as f32, *y as f32, *z as f32))
                .collect(),
            indices: match index(prim, "indices") {
                Some(i) => g.accessor(i)?.0.iter().map(|&x| x as u32).collect(),
                None => (0..count as u32).collect(),
            },
        };
        if local.indices.iter().any(|&i| i as usize >= count)
            || !local.indices.len().is_multiple_of(3)
        {
            return Err("a primitive's indices don't form triangles of its vertices".into());
        }
        out.append(&local, Mat4::IDENTITY);
    }
    Ok(out)
}

/// The shape a collision node's prefix makes of its mesh, placed in the file's space. A
/// primitive is the bounding shape of the mesh in the node's space.
fn authored_shape(
    prefix: CollisionPrefix,
    mesh: &Triangles,
    world: Mat4,
) -> Result<(Pose, Shape), String> {
    if mesh.positions.is_empty() {
        return Err("has no vertices".into());
    }
    let in_file = || -> Vec<Vec3> {
        mesh.positions
            .iter()
            .map(|p| world.transform_point3(*p))
            .collect()
    };
    let (scale, rotation, _) = world.to_scale_rotation_translation();
    let scale = scale.abs();
    let (min, max) = mesh.positions.iter().fold(
        (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
        |(lo, hi), p| (lo.min(*p), hi.max(*p)),
    );
    let center = (min + max) * 0.5;
    let pose = Pose {
        position: world.transform_point3(center),
        rotation,
    };
    Ok(match prefix {
        CollisionPrefix::ConvexHull => {
            if mesh.positions.len() > MAX_AUTHORED_HULL_VERTICES {
                return Err(format!(
                    "has {} vertices, over the limit of {MAX_AUTHORED_HULL_VERTICES} for a convex hull",
                    mesh.positions.len()
                ));
            }
            let points = hull_vertices(&in_file()).ok_or("has no volume")?;
            (Pose::IDENTITY, Shape::ConvexHull { points })
        }
        CollisionPrefix::TriMesh => (
            Pose::IDENTITY,
            Shape::TriMesh {
                vertices: in_file(),
                triangles: mesh.indices.as_chunks::<3>().0.to_vec(),
            },
        ),
        CollisionPrefix::Box => (
            pose,
            Shape::Box {
                half_extents: (max - min) * 0.5 * scale,
            },
        ),
        CollisionPrefix::Sphere => {
            let radius = mesh
                .positions
                .iter()
                .map(|p| p.distance(center))
                .fold(0.0, f32::max);
            (
                pose,
                Shape::Sphere {
                    radius: radius * scale.max_element(),
                },
            )
        }
        CollisionPrefix::Capsule => {
            // The radius reaches every vertex around the Y axis; the axis is as short as
            // still reaches every vertex within the caps.
            let around = |p: &Vec3| ((p.x - center.x).powi(2) + (p.z - center.z).powi(2)).sqrt();
            let radius = mesh.positions.iter().map(around).fold(0.0, f32::max);
            let half_height = mesh
                .positions
                .iter()
                .map(|p| (p.y - center.y).abs() - (radius * radius - around(p).powi(2)).sqrt())
                .fold(0.0, f32::max);
            (
                pose,
                Shape::Capsule {
                    half_height: half_height * scale.y,
                    radius: radius * scale.x.max(scale.z),
                },
            )
        }
    })
}

/// Generated collision: the render mesh, welded and simplified within [`SIMPLIFY_ERROR`], and
/// its convex hull of at most [`MAX_HULL_VERTICES`] vertices.
fn generate(render: &Triangles) -> CollisionAsset {
    let mut welded: HashMap<[u32; 3], u32> = HashMap::new();
    let mut positions: Vec<Vec3> = Vec::new();
    let remap: Vec<u32> = render
        .positions
        .iter()
        .map(|p| {
            // -0.0 and 0.0 are one position.
            let key = (*p + Vec3::ZERO).to_array().map(f32::to_bits);
            *welded.entry(key).or_insert_with(|| {
                positions.push(*p);
                positions.len() as u32 - 1
            })
        })
        .collect();
    let indices: Vec<u32> = render
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| t.map(|i| remap[i as usize]))
        .filter(|[a, b, c]| a != b && b != c && a != c)
        .flatten()
        .collect();
    let hull = reduced_hull(&positions).map(|points| Shape::ConvexHull { points });
    if indices.is_empty() {
        return CollisionAsset {
            parts: Vec::new(),
            hull,
            surface: None,
        };
    }
    // The simplifier's error metric doesn't bound the distance between the meshes, so each
    // result is measured, and the target halved until it fits; the welded mesh always does.
    let source: Vec<[u32; 3]> = indices.as_chunks::<3>().0.to_vec();
    let flat: Vec<f32> = positions.iter().flat_map(|p| p.to_array()).collect();
    let mut target = SIMPLIFY_ERROR;
    let mut simplified = indices.clone();
    for _ in 0..SIMPLIFY_TRIES {
        let mut out = vec![0u32; indices.len()];
        let kept = mo::simplify(
            &mut out,
            &indices,
            indices.len(),
            &flat,
            positions.len(),
            12,
            0,
            target,
            mo::SIMPLIFY_ERROR_ABSOLUTE,
            None,
        )
        .unwrap_or(0);
        let candidate: Vec<[u32; 3]> = out[..kept].as_chunks::<3>().0.to_vec();
        if within(
            (&positions, &source),
            (&positions, &candidate),
            SIMPLIFY_ERROR,
        ) {
            simplified = out[..kept].to_vec();
            break;
        }
        target *= 0.5;
    }
    // Only the vertices still used, in first-use order.
    let mut used = vec![u32::MAX; positions.len()];
    let mut vertices = Vec::new();
    let mut triangles = Vec::with_capacity(simplified.len() / 3);
    for t in simplified.as_chunks::<3>().0 {
        let mut tri = [0; 3];
        for (slot, &i) in tri.iter_mut().zip(t) {
            if used[i as usize] == u32::MAX {
                used[i as usize] = vertices.len() as u32;
                vertices.push(positions[i as usize]);
            }
            *slot = used[i as usize];
        }
        triangles.push(tri);
    }
    CollisionAsset {
        parts: vec![(
            Pose::IDENTITY,
            Shape::TriMesh {
                vertices,
                triangles,
            },
        )],
        hull,
        surface: None,
    }
}

/// Whether two meshes lie within `limit` of each other, measured from each one's vertices,
/// edge midpoints, and triangle centers to the other's surface, up to the first one farther
/// away; false if either has no triangles.
fn within(a: (&[Vec3], &[[u32; 3]]), b: (&[Vec3], &[[u32; 3]]), limit: f32) -> bool {
    let one_way = |from: (&[Vec3], &[[u32; 3]]), to: (&[Vec3], &[[u32; 3]])| {
        let vertices = to.0.iter().map(|p| parry_vector(*p)).collect();
        let Ok(surface) = parry3d::shape::TriMesh::new(vertices, to.1.to_vec()) else {
            return false;
        };
        let near = |p: Vec3| surface.distance_to_local_point(parry_vector(p), false) <= limit;
        from.1.iter().all(|t| {
            let [p, q, r] = t.map(|i| from.0[i as usize]);
            near(p)
                && near((p + q) * 0.5)
                && near((q + r) * 0.5)
                && near((r + p) * 0.5)
                && near((p + q + r) / 3.0)
        })
    };
    one_way(a, b) && one_way(b, a)
}

fn parry_vector(p: Vec3) -> parry3d::math::Vector3 {
    parry3d::math::Vector3::new(p.x, p.y, p.z)
}

/// The vertices of the convex hull of `points`, or `None` if it has no volume.
fn hull_vertices(points: &[Vec3]) -> Option<Vec<Vec3>> {
    let (vertices, faces) = hull(points)?;
    let volume = faces
        .iter()
        .map(|f| {
            let [a, b, c] = f.map(|i| vertices[i as usize]);
            a.dot(b.cross(c))
        })
        .sum::<f32>()
        .abs()
        / 6.0;
    (vertices.len() >= 4 && volume > 1e-9).then_some(vertices)
}

/// The convex hull of `points`: its vertices and triangles.
fn hull(points: &[Vec3]) -> Option<(Vec<Vec3>, Vec<[u32; 3]>)> {
    let input: Vec<_> = points.iter().map(|p| parry_vector(*p)).collect();
    let (vertices, faces) = try_convex_hull(&input).ok()?;
    let vertices = vertices.iter().map(|v| Vec3::new(v.x, v.y, v.z)).collect();
    Some((vertices, faces))
}

/// The vertices of a convex hull of at most [`MAX_HULL_VERTICES`] of `points`, or `None` if
/// they have no volume: starting from a tetrahedron, the point farthest outside the hull chosen
/// so far joins it, until the limit. Hull vertices are always the farthest, so the points of a
/// large mesh need no hull of their own first.
fn reduced_hull(points: &[Vec3]) -> Option<Vec<Vec3>> {
    if points.len() <= MAX_HULL_VERTICES {
        return hull_vertices(points);
    }
    let mut chosen = tetrahedron(points);
    let mut taken = vec![false; points.len()];
    chosen.iter().for_each(|&i| taken[i] = true);
    while chosen.len() < MAX_HULL_VERTICES {
        let hull: Vec<Vec3> = chosen.iter().map(|&i| points[i]).collect();
        let planes = planes(&hull);
        let outside = |p: Vec3| {
            planes
                .iter()
                .map(|(n, d)| n.dot(p) - d)
                .fold(f32::MIN, f32::max)
        };
        let next = (0..points.len())
            .filter(|&i| !taken[i])
            .map(|i| (i, outside(points[i])))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        match next {
            Some((i, d)) if d > 1e-6 => {
                chosen.push(i);
                taken[i] = true;
            }
            _ => break,
        }
    }
    let hull: Vec<Vec3> = chosen.iter().map(|&i| points[i]).collect();
    hull_vertices(&hull)
}

/// Four of `points` spanning a volume: the two farthest apart along the longest axis, the
/// one farthest from their line, and the one farthest from the plane of those three.
fn tetrahedron(points: &[Vec3]) -> Vec<usize> {
    let farthest = |score: &dyn Fn(Vec3) -> f32| {
        (0..points.len())
            .max_by(|&a, &b| score(points[a]).total_cmp(&score(points[b])))
            .unwrap_or(0)
    };
    let a = farthest(&|p| -p.x);
    let b = farthest(&|p| p.distance(points[a]));
    let line = (points[b] - points[a]).normalize_or_zero();
    let c = farthest(&|p| (p - points[a]).cross(line).length());
    let normal = (points[b] - points[a])
        .cross(points[c] - points[a])
        .normalize_or_zero();
    let d = farthest(&|p| normal.dot(p - points[a]).abs());
    vec![a, b, c, d]
}

/// The outward face planes of a convex point set's hull, as (normal, offset).
fn planes(points: &[Vec3]) -> Vec<(Vec3, f32)> {
    let Some((v, faces)) = hull(points) else {
        return Vec::new();
    };
    let center = v.iter().copied().sum::<Vec3>() / v.len().max(1) as f32;
    faces
        .iter()
        .filter_map(|f| {
            let [a, b, c] = f.map(|i| v[i as usize]);
            let mut n = (b - a).cross(c - a).normalize_or_zero();
            if n == Vec3::ZERO {
                return None;
            }
            if n.dot(center - a) > 0.0 {
                n = -n;
            }
            Some((n, n.dot(a)))
        })
        .collect()
}

struct Writer(Vec<u8>);

impl Writer {
    fn u32(&mut self, x: u32) {
        self.0.extend(x.to_le_bytes());
    }
    fn len(&mut self, n: usize) {
        self.u32(n as u32);
    }
    fn f32(&mut self, x: f32) {
        self.0.extend(x.to_le_bytes());
    }
    fn vec(&mut self, v: Vec3) {
        for x in v.to_array() {
            self.f32(x);
        }
    }
    fn shape(&mut self, shape: &Shape) {
        match shape {
            Shape::Sphere { radius } => {
                self.u32(0);
                self.f32(*radius);
            }
            Shape::Box { half_extents } => {
                self.u32(1);
                self.vec(*half_extents);
            }
            Shape::Capsule {
                half_height,
                radius,
            } => {
                self.u32(2);
                self.f32(*half_height);
                self.f32(*radius);
            }
            Shape::ConvexHull { points } => {
                self.u32(3);
                self.len(points.len());
                points.iter().for_each(|p| self.vec(*p));
            }
            Shape::TriMesh {
                vertices,
                triangles,
            } => {
                self.u32(4);
                self.len(vertices.len());
                vertices.iter().for_each(|p| self.vec(*p));
                self.len(triangles.len());
                for t in triangles {
                    t.iter().for_each(|i| self.u32(*i));
                }
            }
            // A collision asset never holds a height field: the terrain has its own asset.
            Shape::HeightField(HeightField { .. }) | Shape::Terrain(_) => self.u32(u32::MAX),
        }
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn u32(&mut self) -> Result<u32, String> {
        let (head, rest) = self
            .0
            .split_first_chunk::<4>()
            .ok_or("the collision asset ends early")?;
        self.0 = rest;
        Ok(u32::from_le_bytes(*head))
    }
    /// A count of items of `size` bytes each, checked against the bytes left.
    fn len(&mut self, size: usize) -> Result<usize, String> {
        let n = self.u32()? as usize;
        if n.saturating_mul(size) > self.0.len() {
            return Err("the collision asset ends early".into());
        }
        Ok(n)
    }
    fn f32(&mut self) -> Result<f32, String> {
        let x = f32::from_bits(self.u32()?);
        if x.is_finite() {
            Ok(x)
        } else {
            Err("the collision asset holds a number that isn't finite".into())
        }
    }
    /// A text of a length and its UTF-8 bytes.
    fn text(&mut self) -> Result<String, String> {
        let n = self.len(1)?;
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        String::from_utf8(head.to_vec()).map_err(|_| "the surface tag isn't UTF-8".to_owned())
    }
    fn vec(&mut self) -> Result<Vec3, String> {
        Ok(Vec3::new(self.f32()?, self.f32()?, self.f32()?))
    }
    fn shape(&mut self) -> Result<Shape, String> {
        let positive = |x: f32| {
            if x >= 0.0 {
                Ok(x)
            } else {
                Err("a shape has a negative size".to_owned())
            }
        };
        Ok(match self.u32()? {
            0 => Shape::Sphere {
                radius: positive(self.f32()?)?,
            },
            1 => Shape::Box {
                half_extents: self.vec()?.abs(),
            },
            2 => Shape::Capsule {
                half_height: positive(self.f32()?)?,
                radius: positive(self.f32()?)?,
            },
            3 => {
                let n = self.len(12)?;
                let points = (0..n).map(|_| self.vec()).collect::<Result<_, _>>()?;
                Shape::ConvexHull { points }
            }
            4 => {
                let n = self.len(12)?;
                let vertices: Vec<Vec3> = (0..n).map(|_| self.vec()).collect::<Result<_, _>>()?;
                let t = self.len(12)?;
                let mut triangles = Vec::with_capacity(t);
                for _ in 0..t {
                    let tri = [self.u32()?, self.u32()?, self.u32()?];
                    if tri.iter().any(|&i| i as usize >= vertices.len()) {
                        return Err("a triangle names a vertex that doesn't exist".into());
                    }
                    triangles.push(tri);
                }
                Shape::TriMesh {
                    vertices,
                    triangles,
                }
            }
            other => return Err(format!("unknown shape {other}")),
        })
    }
}

#[cfg(test)]
mod tests;
