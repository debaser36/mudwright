//! The mesh asset kind: its cooked form, its cook function, and its load function (ENG-REN,
//! Asset kinds, Render API). Meshes are imported from glTF 2.0 ([`gltf`]).
//!
//! A source file cooks to one mesh, its file-level asset, which holds every node of the file's
//! scene with its transform, the primitives of the nodes' meshes with their levels of detail,
//! the bounds, the texel density, the file's punctual lights, and the skeleton of a skinned
//! mesh, and names the material asset of each primitive. Everything is in the base part. A
//! source without levels of detail gets generated ones (ENG-REN-013). The file's materials,
//! and its embedded images, cook to sub-assets of the material and texture kinds.

use std::sync::Arc;

use mudwright_assets::{AssetKind, AssetRef, CookFn, CookOutput, CookedPart, LoadFn};
use mudwright_core::math::{Affine3A, Mat4, Quat, Vec2, Vec3};

use crate::scene::{LightShape, LocalLight, MeshInfo};
use crate::view::Sphere;

pub mod gltf;
mod simplify;

pub use simplify::{LEVEL_SHARES, MAX_LEVEL_STEP, MIN_LEVEL_TRIANGLES, MIN_SOURCE_TRIANGLES};

/// The asset kind's name.
pub const MESH_KIND: &str = "mesh";
/// The cook function's version: bumped when the cooked form or the import changes.
pub const MESH_COOK_VERSION: u32 = 6;
/// The most bones a skeleton has (ENG-REN-056).
pub const MAX_BONES: usize = 256;
/// The most bones that influence a vertex (ENG-REN-048).
pub const MAX_INFLUENCES: usize = 4;
/// The edge length of the placeholder cube in meters (ENG-REN, Asset kinds).
pub const PLACEHOLDER_SIDE: f32 = 0.5;
/// The mesh import setting that flags a mesh as vegetation, which sways in the wind
/// (ENG-REN, Materials).
pub const VEGETATION_SETTING: &str = "vegetation";

/// One vertex of a level of detail, in its node's space.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vertex {
    /// The position.
    pub position: Vec3,
    /// The unit normal.
    pub normal: Vec3,
    /// The first texture coordinate set.
    pub uv: Vec2,
    /// The bones that influence it, as indices into the skeleton; unused slots are 0.
    pub joints: [u16; MAX_INFLUENCES],
    /// Their weights, strongest first, summing to 1 in a skinned mesh; unused slots are 0.
    pub weights: [f32; MAX_INFLUENCES],
    /// How far it sways in the wind, in `[0, 1]`: 0 for a mesh that isn't vegetation
    /// (ENG-REN, Materials).
    pub sway: f32,
}

/// One level of detail of a primitive: an indexed triangle list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Level {
    /// The vertices.
    pub vertices: Vec<Vertex>,
    /// Three indices per triangle.
    pub indices: Vec<u32>,
}

impl Level {
    /// The number of triangles.
    pub fn triangles(&self) -> usize {
        self.indices.len() / 3
    }
}

/// A node of the mesh's hierarchy, with a transform that has only uniform scale.
#[derive(Clone, Debug, PartialEq)]
pub struct MeshNode {
    /// The node's name in the source, empty if it had none.
    pub name: String,
    /// The parent node's index; parents come before their children.
    pub parent: Option<u32>,
    /// The translation relative to the parent.
    pub translation: Vec3,
    /// The rotation relative to the parent.
    pub rotation: Quat,
    /// The uniform scale relative to the parent.
    pub scale: f32,
}

impl MeshNode {
    /// The transform relative to the parent.
    pub fn local(&self) -> Affine3A {
        Affine3A::from_scale_rotation_translation(
            Vec3::splat(self.scale),
            self.rotation,
            self.translation,
        )
    }
}

/// A primitive: one draw of one material, the unit that hidden parts name (ENG-REN-076).
#[derive(Clone, Debug, PartialEq)]
pub struct Primitive {
    /// The name hidden parts use: its glTF mesh's name, with `_<n>` after it for the n-th
    /// primitive past the first.
    pub name: String,
    /// The node that places it.
    pub node: u32,
    /// Whether its vertices carry bone influences.
    pub skinned: bool,
    /// Its material, as an index into [`MeshData::materials`]; `None` for glTF's default
    /// material.
    pub material: Option<u32>,
    /// Its levels of detail, finest first; at least one.
    pub levels: Vec<Level>,
}

/// A light the source defines, placed with every instance of the mesh (ENG-REN-050).
#[derive(Clone, Debug, PartialEq)]
pub struct MeshLight {
    /// The node it sits on.
    pub node: u32,
    /// Point or spot; a spot's direction is in mesh space.
    pub shape: LightShape,
    /// The linear color.
    pub color: Vec3,
    /// The intensity in candela.
    pub intensity: f32,
    /// The range in meters.
    pub range: f32,
}

/// A bone of a skeleton, with its bind pose.
#[derive(Clone, Debug, PartialEq)]
pub struct Bone {
    /// The bone's name, which worn meshes match bones by (ENG-REN-047).
    pub name: String,
    /// The parent bone's index; parents come before their children.
    pub parent: Option<u16>,
    /// The bind pose's translation relative to the parent.
    pub translation: Vec3,
    /// The bind pose's rotation relative to the parent.
    pub rotation: Quat,
    /// The bind pose's scale relative to the parent.
    pub scale: Vec3,
    /// The inverse bind matrix.
    pub inverse_bind: Mat4,
}

/// A socket of a skinned mesh (ENG-ANIM, Worn items): a named point on a bone, from a glTF
/// node named `socket_<name>` below it.
#[derive(Clone, Debug, PartialEq)]
pub struct Socket {
    /// The name, without the `socket_` prefix.
    pub name: String,
    /// The bone it sits on.
    pub bone: String,
    /// Its translation relative to the bone.
    pub translation: Vec3,
    /// Its rotation relative to the bone.
    pub rotation: Quat,
}

/// A cooked mesh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeshData {
    /// The nodes, parents first.
    pub nodes: Vec<MeshNode>,
    /// The primitives.
    pub primitives: Vec<Primitive>,
    /// The lights.
    pub lights: Vec<MeshLight>,
    /// The bones of a skinned mesh, parents first; empty for a static mesh.
    pub bones: Vec<Bone>,
    /// The sockets on its bones.
    pub sockets: Vec<Socket>,
    /// The material assets its primitives use, which are its dependencies (ENG-ASSET,
    /// Background loading).
    pub materials: Vec<AssetRef>,
    /// The corner of the finest levels' bounds with the smallest coordinates, in mesh space.
    pub bounds_min: Vec3,
    /// The corner with the largest coordinates.
    pub bounds_max: Vec3,
    /// Texture coordinate units per meter of surface, over the finest levels: multiplied by a
    /// texture's width, the texel density that ENG-REN's wanted level uses.
    pub uv_density: f32,
}

impl MeshData {
    /// What frame preparation needs of the mesh.
    pub fn info(&self) -> MeshInfo {
        let center = (self.bounds_min + self.bounds_max) * 0.5;
        let levels = self.primitives.iter().map(|p| p.levels.len()).max();
        MeshInfo {
            bounds: Sphere {
                center,
                radius: (self.bounds_max - center).length(),
            },
            levels: u8::try_from(levels.unwrap_or(1).max(1)).unwrap_or(u8::MAX),
            parts: u16::try_from(self.primitives.len().max(1)).unwrap_or(u16::MAX),
            uv_density: self.uv_density,
        }
    }

    /// The transform of a node relative to the mesh.
    pub fn node_transform(&self, node: u32) -> Affine3A {
        let mut transform = Affine3A::IDENTITY;
        let mut at = Some(node);
        while let Some(i) = at {
            let Some(n) = self.nodes.get(i as usize) else {
                break;
            };
            transform = n.local() * transform;
            at = n.parent;
        }
        transform
    }

    /// The mesh's lights as placed by an instance with this world transform, for the retained
    /// scene (ENG-REN-050). Imported lights don't cast shadows.
    pub fn placed_lights(&self, transform: Affine3A, area: &Arc<str>) -> Vec<LocalLight> {
        self.lights
            .iter()
            .map(|l| LocalLight {
                position: transform
                    .transform_point3(self.node_transform(l.node).translation.into()),
                shape: match l.shape {
                    LightShape::Point => LightShape::Point,
                    LightShape::Spot {
                        direction,
                        inner,
                        outer,
                    } => LightShape::Spot {
                        direction: transform
                            .transform_vector3(direction)
                            .normalize_or(direction),
                        inner,
                        outer,
                    },
                },
                color: l.color,
                intensity: l.intensity,
                range: l.range,
                casts_shadows: false,
                area: Arc::clone(area),
            })
            .collect()
    }

    /// Makes the mesh vegetation: a primitive whose source has vertex colors keeps their red
    /// channel as its sway weights, and the others get their height above the mesh's origin
    /// as a share of the mesh's top, so a trunk standing on the origin stays still at its base.
    /// `colored` tells, per primitive, whether its source has vertex colors. Needs the bounds.
    pub fn make_vegetation(&mut self, colored: &[bool]) {
        let top = self.bounds_max.y;
        for (i, p) in self.primitives.iter_mut().enumerate() {
            if colored.get(i).copied().unwrap_or(false) {
                continue;
            }
            let mut transform = Affine3A::IDENTITY;
            let mut at = (!p.skinned).then_some(p.node);
            while let Some(n) = at.and_then(|n| self.nodes.get(n as usize)) {
                transform = n.local() * transform;
                at = n.parent;
            }
            for v in p.levels.iter_mut().flat_map(|l| &mut l.vertices) {
                let height = transform.transform_point3(v.position).y;
                v.sway = if top > 0.0 {
                    (height / top).clamp(0.0, 1.0)
                } else {
                    0.0
                };
            }
        }
    }

    /// Makes every vertex stay still in the wind.
    pub fn clear_sway(&mut self) {
        for p in &mut self.primitives {
            for v in p.levels.iter_mut().flat_map(|l| &mut l.vertices) {
                v.sway = 0.0;
            }
        }
    }

    /// The cooked bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer(Vec::new());
        w.len(self.nodes.len());
        for n in &self.nodes {
            w.str(&n.name);
            w.u32(n.parent.unwrap_or(u32::MAX));
            w.vec3(n.translation);
            w.quat(n.rotation);
            w.f32(n.scale);
        }
        w.len(self.primitives.len());
        for p in &self.primitives {
            w.str(&p.name);
            w.u32(p.node);
            w.u32(u32::from(p.skinned));
            w.u32(p.material.unwrap_or(u32::MAX));
            w.len(p.levels.len());
            for level in &p.levels {
                w.len(level.vertices.len());
                for v in &level.vertices {
                    w.vec3(v.position);
                    w.vec3(v.normal);
                    w.f32(v.uv.x);
                    w.f32(v.uv.y);
                    for j in v.joints {
                        w.u32(u32::from(j));
                    }
                    for x in v.weights {
                        w.f32(x);
                    }
                    w.f32(v.sway);
                }
                w.len(level.indices.len());
                for &i in &level.indices {
                    w.u32(i);
                }
            }
        }
        w.len(self.lights.len());
        for l in &self.lights {
            w.u32(l.node);
            match l.shape {
                LightShape::Point => w.u32(0),
                LightShape::Spot {
                    direction,
                    inner,
                    outer,
                } => {
                    w.u32(1);
                    w.vec3(direction);
                    w.f32(inner);
                    w.f32(outer);
                }
            }
            w.vec3(l.color);
            w.f32(l.intensity);
            w.f32(l.range);
        }
        w.len(self.bones.len());
        for b in &self.bones {
            w.str(&b.name);
            w.u32(b.parent.map_or(u32::MAX, u32::from));
            w.vec3(b.translation);
            w.quat(b.rotation);
            w.vec3(b.scale);
            for x in b.inverse_bind.to_cols_array() {
                w.f32(x);
            }
        }
        w.len(self.sockets.len());
        for s in &self.sockets {
            w.str(&s.name);
            w.str(&s.bone);
            w.vec3(s.translation);
            w.quat(s.rotation);
        }
        w.len(self.materials.len());
        for m in &self.materials {
            w.str(&m.to_string());
        }
        w.vec3(self.bounds_min);
        w.vec3(self.bounds_max);
        w.f32(self.uv_density);
        w.0
    }

    /// The mesh kind's placeholder: a cube of [`PLACEHOLDER_SIDE`] around the origin, one
    /// primitive with texture coordinates spanning each face, which the checkerboard texture
    /// turns into a checkered cube (ENG-REN, Asset kinds).
    pub fn placeholder() -> Self {
        let h = PLACEHOLDER_SIDE / 2.0;
        let mut level = Level::default();
        for n in [
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::NEG_Z,
        ] {
            // u × v = n, so the corners below wind counterclockwise seen from outside.
            let u = if n.x == 0.0 { Vec3::X } else { Vec3::Y };
            let v = n.cross(u);
            let first = level.vertices.len() as u32;
            for (a, b) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                level.vertices.push(Vertex {
                    position: (n + u * a + v * b) * h,
                    normal: n,
                    uv: Vec2::new((a + 1.0) / 2.0, (b + 1.0) / 2.0),
                    ..Vertex::default()
                });
            }
            level.indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
        }
        Self {
            nodes: vec![MeshNode {
                name: String::new(),
                parent: None,
                translation: Vec3::ZERO,
                rotation: Quat::IDENTITY,
                scale: 1.0,
            }],
            primitives: vec![Primitive {
                name: "placeholder".into(),
                node: 0,
                skinned: false,
                material: None,
                levels: vec![level],
            }],
            lights: Vec::new(),
            bones: Vec::new(),
            sockets: Vec::new(),
            materials: Vec::new(),
            bounds_min: Vec3::splat(-h),
            bounds_max: Vec3::splat(h),
            uv_density: 1.0 / PLACEHOLDER_SIDE,
        }
    }

    /// Reads cooked bytes back.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        let mut r = Reader { bytes, at: 0 };
        let mut mesh = Self::default();
        for _ in 0..r.len()? {
            mesh.nodes.push(MeshNode {
                name: r.str()?,
                parent: r.index()?,
                translation: r.vec3()?,
                rotation: r.quat()?,
                scale: r.f32()?,
            });
        }
        for _ in 0..r.len()? {
            let name = r.str()?;
            let node = r.u32()?;
            let skinned = r.u32()? != 0;
            let material = r.index()?;
            let mut levels = Vec::new();
            for _ in 0..r.len()? {
                let mut level = Level::default();
                for _ in 0..r.len()? {
                    let position = r.vec3()?;
                    let normal = r.vec3()?;
                    let uv = Vec2::new(r.f32()?, r.f32()?);
                    let mut joints = [0; MAX_INFLUENCES];
                    for j in &mut joints {
                        *j = u16::try_from(r.u32()?).map_err(|_| "bad joint index")?;
                    }
                    let mut weights = [0.0; MAX_INFLUENCES];
                    for x in &mut weights {
                        *x = r.f32()?;
                    }
                    level.vertices.push(Vertex {
                        position,
                        normal,
                        uv,
                        joints,
                        weights,
                        sway: r.f32()?,
                    });
                }
                for _ in 0..r.len()? {
                    level.indices.push(r.u32()?);
                }
                levels.push(level);
            }
            mesh.primitives.push(Primitive {
                name,
                node,
                skinned,
                material,
                levels,
            });
        }
        for _ in 0..r.len()? {
            let node = r.u32()?;
            let shape = match r.u32()? {
                0 => LightShape::Point,
                1 => LightShape::Spot {
                    direction: r.vec3()?,
                    inner: r.f32()?,
                    outer: r.f32()?,
                },
                other => return Err(format!("unknown light shape {other}")),
            };
            mesh.lights.push(MeshLight {
                node,
                shape,
                color: r.vec3()?,
                intensity: r.f32()?,
                range: r.f32()?,
            });
        }
        for _ in 0..r.len()? {
            let name = r.str()?;
            let parent = r
                .index()?
                .map(u16::try_from)
                .transpose()
                .map_err(|_| "bad bone parent")?;
            let translation = r.vec3()?;
            let rotation = r.quat()?;
            let scale = r.vec3()?;
            let mut cols = [0.0; 16];
            for x in &mut cols {
                *x = r.f32()?;
            }
            mesh.bones.push(Bone {
                name,
                parent,
                translation,
                rotation,
                scale,
                inverse_bind: Mat4::from_cols_array(&cols),
            });
        }
        for _ in 0..r.len()? {
            mesh.sockets.push(Socket {
                name: r.str()?,
                bone: r.str()?,
                translation: r.vec3()?,
                rotation: r.quat()?,
            });
        }
        for _ in 0..r.len()? {
            let text = r.str()?;
            mesh.materials
                .push(AssetRef::parse(&text).map_err(|e| format!("bad material `{text}`: {e}"))?);
        }
        if let Some(bad) = mesh
            .primitives
            .iter()
            .filter_map(|p| p.material)
            .find(|&m| m as usize >= mesh.materials.len())
        {
            return Err(format!(
                "a primitive names material {bad}, which doesn't exist"
            ));
        }
        mesh.bounds_min = r.vec3()?;
        mesh.bounds_max = r.vec3()?;
        mesh.uv_density = r.f32()?;
        if r.at != bytes.len() {
            return Err("trailing bytes after the mesh".into());
        }
        Ok(mesh)
    }
}

/// The mesh asset kind, cooking `.gltf` and `.glb` files, for registering with the assets
/// crate. A failed mesh has a placeholder (ENG-REN, Asset kinds).
pub fn mesh_kind() -> AssetKind {
    let cook: CookFn = Box::new(|input, read| {
        let vegetation = match input.settings.get(VEGETATION_SETTING) {
            None => false,
            Some(v) => v
                .as_bool()
                .ok_or("the `vegetation` import setting must be true or false")?,
        };
        let mut imported = gltf::import(input.bytes, input.file, read)?;
        if vegetation {
            imported.mesh.make_vegetation(&imported.colored);
        } else {
            imported.mesh.clear_sway();
        }
        let mut assets = vec![CookedPart {
            sub_asset: None,
            parts: vec![imported.mesh.encode()],
            references: imported.mesh.materials.clone(),
            kind: None,
        }];
        assets.extend(imported.sub_assets);
        Ok(CookOutput {
            assets,
            other_files: imported.other_files,
            warnings: imported.warnings,
        })
    });
    let load: LoadFn = Arc::new(|_, bytes| {
        let bytes = bytes.into_vec();
        let mesh: Arc<dyn std::any::Any + Send + Sync> = Arc::new(MeshData::decode(&bytes)?);
        Ok(mesh)
    });
    AssetKind {
        name: MESH_KIND.to_owned(),
        extensions: vec!["gltf".to_owned(), "glb".to_owned()],
        cook_version: MESH_COOK_VERSION,
        settings: [(
            VEGETATION_SETTING.to_owned(),
            mudwright_assets::Setting::Boolean(false),
        )]
        .into(),
        cook,
        load: Some(load),
        placeholder: true,
        adds_to: None,
    }
}

struct Writer(Vec<u8>);

impl Writer {
    fn u32(&mut self, x: u32) {
        self.0.extend_from_slice(&x.to_le_bytes());
    }
    fn len(&mut self, n: usize) {
        self.u32(u32::try_from(n).unwrap_or(u32::MAX));
    }
    fn f32(&mut self, x: f32) {
        self.0.extend_from_slice(&x.to_le_bytes());
    }
    fn vec3(&mut self, v: Vec3) {
        for x in v.to_array() {
            self.f32(x);
        }
    }
    fn quat(&mut self, q: Quat) {
        for x in q.to_array() {
            self.f32(x);
        }
    }
    fn str(&mut self, s: &str) {
        self.len(s.len());
        self.0.extend_from_slice(s.as_bytes());
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], String> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.bytes.len());
        let end = end.ok_or("the cooked mesh ends early")?;
        let out = &self.bytes[self.at..end];
        self.at = end;
        Ok(out)
    }
    fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn len(&mut self) -> Result<usize, String> {
        let n = self.u32()? as usize;
        // Every counted item takes at least one byte, so a count past the end is corrupt.
        if n > self.bytes.len() - self.at {
            return Err("a count in the cooked mesh runs past its end".into());
        }
        Ok(n)
    }
    fn index(&mut self) -> Result<Option<u32>, String> {
        let i = self.u32()?;
        Ok((i != u32::MAX).then_some(i))
    }
    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_bits(self.u32()?))
    }
    fn vec3(&mut self) -> Result<Vec3, String> {
        Ok(Vec3::new(self.f32()?, self.f32()?, self.f32()?))
    }
    fn quat(&mut self) -> Result<Quat, String> {
        Ok(Quat::from_xyzw(
            self.f32()?,
            self.f32()?,
            self.f32()?,
            self.f32()?,
        ))
    }
    fn str(&mut self) -> Result<String, String> {
        let n = self.len()?;
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| "a name isn't UTF-8".into())
    }
}

#[cfg(test)]
mod tests;
