//! glTF 2.0 import for the mesh asset kind (ENG-REN, Asset kinds; ENG-ASSET, Asset identity).
//!
//! Reads `.gltf` files with embedded or external buffers and `.glb` files: the default
//! scene's nodes, their meshes' triangle primitives with positions, normals, the first
//! texture coordinates, and bone influences, one skin, authored levels of detail, and
//! `KHR_lights_punctual` lights. A node scale that isn't uniform is baked into the vertices
//! of the node's mesh (ENG-ASSET-056). The file's materials and embedded images cook to
//! sub-assets ([`materials`]).

mod materials;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mudwright_assets::{CookedPart, LogicalPath};
use mudwright_core::math::{Affine3A, Mat3, Mat4, Vec2, Vec3};
use mudwright_gltf::{
    Gltf, Value, array, collision_prefix, floats, index, load_buffers, lod_suffix, name, parse,
};

use super::{
    Bone, Level, MAX_BONES, MAX_INFLUENCES, MeshData, MeshLight, MeshNode, Primitive, Socket,
    Vertex,
};
use crate::scene::LightShape;

/// The reach at which a light without a range in its source ends: its range is the distance
/// where its intensity over the squared distance falls to this (ENG-REN, Lighting).
pub const LIGHT_CUTOFF: f32 = 0.1;

/// A scale whose components differ by more than this share of the largest isn't uniform.
const UNIFORM_TOLERANCE: f32 = 1e-5;

/// What importing a glTF file gives.
#[derive(Debug, Default)]
pub struct Imported {
    /// The mesh.
    pub mesh: MeshData,
    /// Per primitive of the mesh, whether its source has vertex colors, whose red channel is
    /// in its vertices' sway weights.
    pub colored: Vec<bool>,
    /// The material sub-assets and the embedded images' texture sub-assets.
    pub sub_assets: Vec<CookedPart>,
    /// The external buffer files it read, relative to the content root.
    pub other_files: Vec<PathBuf>,
    /// Warnings about the source.
    pub warnings: Vec<String>,
}

/// Imports a glTF or GLB file; `file` is its path relative to the content root, and `read`
/// reads other files by such a path.
pub fn import(
    bytes: &[u8],
    file: &Path,
    read: &dyn Fn(&Path) -> Option<Vec<u8>>,
) -> Result<Imported, String> {
    let (doc, bin) = parse(bytes)?;
    let mut out = Imported::default();
    let (buffers, other_files) = load_buffers(&doc, bin, file, read)?;
    out.other_files = other_files;
    let g = Gltf::new(&doc, buffers);
    let logical = LogicalPath::of_source(file)
        .map_err(|e| format!("the file has no valid logical path: {e}"))?;
    let materials = materials::cook(&g, file, &logical, &mut out.warnings)?;
    let mut importer = Importer::new(&g, &mut out.warnings)?;
    importer.materials = materials.refs;
    out.colored = importer.run(&mut out.mesh)?;
    out.sub_assets = materials.sub_assets;
    Ok(out)
}

struct Importer<'a, 'w> {
    g: &'a Gltf<'a>,
    warnings: &'w mut Vec<String>,
    /// Each glTF node's parent.
    parents: Vec<Option<usize>>,
    /// Each glTF node's world transform in the file.
    world: Vec<Mat4>,
    /// For a node holding a coarser level: the node of the finest level and the level.
    coarser: BTreeMap<usize, (usize, usize)>,
    /// For a node holding the finest level: the nodes of its coarser levels, in order.
    levels: BTreeMap<usize, Vec<usize>>,
    /// The skin the mesh uses, and its joints' new bone indices.
    skin: Option<(usize, BTreeMap<usize, u16>)>,
    /// Per primitive added, whether its source has vertex colors.
    colored: Vec<bool>,
    /// Per glTF material, its sub-asset.
    materials: Vec<mudwright_assets::AssetRef>,
}

impl<'a, 'w> Importer<'a, 'w> {
    fn new(g: &'a Gltf<'a>, warnings: &'w mut Vec<String>) -> Result<Self, String> {
        let parents = g.parents()?;
        let world = g.world(&parents)?;
        let mut importer = Self {
            g,
            warnings,
            parents,
            world,
            coarser: BTreeMap::new(),
            levels: BTreeMap::new(),
            skin: None,
            colored: Vec::new(),
            materials: Vec::new(),
        };
        importer.find_levels()?;
        Ok(importer)
    }

    /// Groups the nodes named `<base>_lod<n>` with the node of the finest level, named
    /// `<base>_lod0` or `<base>`, under the same parent (ENG-REN-014).
    fn find_levels(&mut self) -> Result<(), String> {
        let nodes = array(self.g.doc, "nodes");
        let mut found: BTreeMap<(Option<usize>, String), BTreeMap<usize, usize>> = BTreeMap::new();
        for (i, n) in nodes.iter().enumerate() {
            if let Some((base, level)) = lod_suffix(name(n)) {
                let key = (self.parents[i], base.to_ascii_lowercase());
                if found.entry(key).or_default().insert(level, i).is_some() {
                    return Err(format!("two nodes hold level {level} of `{base}`"));
                }
            }
        }
        for ((parent, base), mut by_level) in found {
            if let std::collections::btree_map::Entry::Vacant(level0) = by_level.entry(0) {
                let plain = nodes.iter().enumerate().position(|(i, n)| {
                    self.parents[i] == parent && name(n).eq_ignore_ascii_case(&base)
                });
                match plain {
                    Some(i) => {
                        level0.insert(i);
                    }
                    None => return Err(format!("levels of detail of `{base}` have no level 0")),
                }
            }
            let finest = by_level[&0];
            let mut chain = Vec::new();
            for (want, (&level, &node)) in by_level.iter().enumerate() {
                if level != want {
                    return Err(format!(
                        "`{base}` has level of detail {level} but no {want}"
                    ));
                }
                if level > 0 {
                    self.coarser.insert(node, (finest, level));
                    chain.push(node);
                }
            }
            if !chain.is_empty() {
                self.levels.insert(finest, chain);
            }
        }
        Ok(())
    }

    /// Imports the mesh and returns, per primitive, whether its source has vertex colors.
    fn run(mut self, mesh: &mut MeshData) -> Result<Vec<bool>, String> {
        let nodes = array(self.g.doc, "nodes");
        let roots = self.g.roots(&self.parents)?;
        self.find_skin(&roots)?;
        // Depth first, parents before children; a coarser level's subtree joins its level 0.
        let mut stack: Vec<(usize, Option<u32>, Vec3)> =
            roots.iter().rev().map(|&n| (n, None, Vec3::ONE)).collect();
        while let Some((gi, parent, parent_bake)) = stack.pop() {
            let node = &nodes[gi];
            // Collision nodes, and what hangs below them, are never drawn (ENG-PHYS-040).
            if self.coarser.contains_key(&gi) || collision_prefix(name(node)).is_some() {
                continue;
            }
            let (scale, rotation, translation) = self.g.local(gi).to_scale_rotation_translation();
            let largest = scale.abs().max_element();
            let uniform = (scale - Vec3::splat(scale.x)).abs().max_element()
                <= UNIFORM_TOLERANCE * largest.max(f32::MIN_POSITIVE);
            let (node_scale, bake) = if uniform {
                (scale.x, Vec3::ONE)
            } else {
                self.warnings.push(format!(
                    "node `{}` has a scale that isn't uniform, ({}, {}, {}); it is baked into its \
                     mesh's vertices and the node's scale is 1",
                    name(node),
                    scale.x,
                    scale.y,
                    scale.z
                ));
                (1.0, scale)
            };
            let out = u32::try_from(mesh.nodes.len()).map_err(|_| "too many nodes")?;
            mesh.nodes.push(MeshNode {
                name: name(node).to_owned(),
                parent,
                translation: translation * parent_bake,
                rotation,
                scale: node_scale,
            });
            self.add_primitives(mesh, gi, out, bake)?;
            self.add_light(mesh, gi, out)?;
            for c in array(node, "children").iter().rev() {
                if let Some(c) = c.as_u64() {
                    stack.push((c as usize, Some(out), bake));
                }
            }
        }
        self.bones(mesh)?;
        super::simplify::generate_levels(mesh, self.warnings);
        bounds_and_density(mesh);
        Ok(self.colored)
    }

    /// Finds the one skin the scene's mesh nodes use and orders its joints parents first.
    fn find_skin(&mut self, roots: &[usize]) -> Result<(), String> {
        let nodes = array(self.g.doc, "nodes");
        let mut used = None;
        let mut stack = roots.to_vec();
        while let Some(n) = stack.pop() {
            let node = &nodes[n];
            if let (Some(s), Some(_)) = (index(node, "skin"), index(node, "mesh")) {
                match used {
                    Some(u) if u != s => {
                        return Err("its meshes use more than one skin".into());
                    }
                    _ => used = Some(s),
                }
            }
            stack.extend(
                array(node, "children")
                    .iter()
                    .filter_map(|c| c.as_u64().map(|c| c as usize)),
            );
        }
        let Some(s) = used else {
            return Ok(());
        };
        let skin = array(self.g.doc, "skins")
            .get(s)
            .ok_or_else(|| format!("skin {s} doesn't exist"))?;
        let joints = skin_joints(skin, nodes.len());
        if joints.len() > MAX_BONES {
            return Err(format!(
                "skeleton `{}` has {} bones, more than the {MAX_BONES} a skeleton may have",
                name(skin),
                joints.len()
            ));
        }
        let depth = |mut n: usize| {
            let mut d = 0;
            while let Some(p) = self.parents[n] {
                d += 1;
                n = p;
            }
            d
        };
        let mut order: Vec<usize> = (0..joints.len()).collect();
        order.sort_by_key(|&k| depth(joints[k]));
        let map = order
            .iter()
            .enumerate()
            .map(|(new, &old)| (old, new as u16))
            .collect();
        self.skin = Some((s, map));
        Ok(())
    }

    fn bones(&mut self, mesh: &mut MeshData) -> Result<(), String> {
        let Some((s, map)) = &self.skin else {
            return Ok(());
        };
        let skin = &array(self.g.doc, "skins")[*s];
        let joints = skin_joints(skin, self.parents.len());
        let inverse = match index(skin, "inverseBindMatrices") {
            Some(a) => self.g.accessor(a)?.0,
            None => Vec::new(),
        };
        let mut bones = vec![None; joints.len()];
        for (old, &node) in joints.iter().enumerate() {
            let mut parent = self.parents[node];
            while let Some(p) = parent.filter(|p| !joints.contains(p)) {
                parent = self.parents[p];
            }
            let parent = parent
                .and_then(|p| joints.iter().position(|&j| j == p))
                .map(|p| map[&p]);
            let inverse_bind = inverse
                .get(old * 16..old * 16 + 16)
                .map_or(Mat4::IDENTITY, |m| {
                    Mat4::from_cols_array(&std::array::from_fn(|i| m[i] as f32))
                });
            let (scale, rotation, translation) = self.g.local(node).to_scale_rotation_translation();
            bones[usize::from(map[&old])] = Some(Bone {
                name: name(&array(self.g.doc, "nodes")[node]).to_owned(),
                parent,
                translation,
                rotation,
                scale,
                inverse_bind,
            });
        }
        mesh.bones = bones.into_iter().flatten().collect();
        self.sockets(mesh, &joints);
        Ok(())
    }

    /// The sockets: each node named `socket_<name>` with a joint above it, placed relative to
    /// the nearest one (ENG-ANIM, Worn items).
    fn sockets(&mut self, mesh: &mut MeshData, joints: &[usize]) {
        let mut joint = vec![false; self.parents.len()];
        joints.iter().for_each(|&j| joint[j] = true);
        for (i, node) in array(self.g.doc, "nodes").iter().enumerate() {
            let Some(socket) = name(node).strip_prefix("socket_") else {
                continue;
            };
            let mut at = self.parents[i];
            while let Some(p) = at.filter(|&p| !joint[p]) {
                at = self.parents[p];
            }
            let Some(joint) = at else {
                self.warnings.push(format!(
                    "socket node `{}` isn't below a bone of the skeleton; it is ignored",
                    name(node)
                ));
                continue;
            };
            let offset = self.world[joint].inverse() * self.world[i];
            let (_, rotation, translation) = offset.to_scale_rotation_translation();
            mesh.sockets.push(Socket {
                name: socket.to_owned(),
                bone: name(&array(self.g.doc, "nodes")[joint]).to_owned(),
                translation,
                rotation,
            });
        }
    }

    /// The primitives of a node's mesh, with the coarser levels' primitives as their levels.
    fn add_primitives(
        &mut self,
        mesh: &mut MeshData,
        gi: usize,
        out: u32,
        bake: Vec3,
    ) -> Result<(), String> {
        let node = &array(self.g.doc, "nodes")[gi];
        let Some(m) = index(node, "mesh") else {
            return Ok(());
        };
        let skinned = index(node, "skin").is_some();
        let to_node = |lod: usize| -> Mat4 {
            Mat4::from_scale(bake) * self.world[gi].inverse() * self.world[lod]
        };
        let mut chain = vec![(gi, m)];
        for &lod in self.levels.get(&gi).map_or(&[][..], Vec::as_slice) {
            let lm = index(&array(self.g.doc, "nodes")[lod], "mesh").ok_or_else(|| {
                format!(
                    "node `{}` holds a level of detail but no mesh",
                    name(&array(self.g.doc, "nodes")[lod])
                )
            })?;
            chain.push((lod, lm));
        }
        let meshes = array(self.g.doc, "meshes");
        let prims = |m: usize| -> Result<Vec<&Value>, String> {
            let mesh = meshes
                .get(m)
                .ok_or_else(|| format!("mesh {m} doesn't exist"))?;
            Ok(array(mesh, "primitives")
                .iter()
                .filter(|p| p.get("mode").and_then(Value::as_u64).unwrap_or(4) == 4)
                .collect())
        };
        let base = prims(m)?;
        let skipped = array(&meshes[m], "primitives").len() - base.len();
        if skipped > 0 {
            self.warnings.push(format!(
                "mesh `{}` has {skipped} primitives that aren't triangle lists; they are left out",
                name(&meshes[m])
            ));
        }
        let per_level = chain
            .iter()
            .map(|&(lod, lm)| Ok((lod, prims(lm)?)))
            .collect::<Result<Vec<_>, String>>()?;
        for (k, prim) in base.iter().enumerate() {
            let mut levels = Vec::new();
            for (lod, lp) in &per_level {
                let lod = *lod;
                let p = lp.get(k).ok_or_else(|| {
                    format!(
                        "node `{}` has fewer primitives than its level 0",
                        name(&array(self.g.doc, "nodes")[lod])
                    )
                })?;
                // A skinned mesh's vertices are in its skeleton's bind space, not its node's.
                let transform = if skinned {
                    Mat4::IDENTITY
                } else {
                    to_node(lod)
                };
                levels.push(self.level(p, transform, skinned)?);
            }
            let mesh_name = match name(&meshes[m]) {
                "" => name(node),
                n => n,
            };
            self.colored.push(
                prim.get("attributes")
                    .and_then(|a| a.get("COLOR_0"))
                    .is_some(),
            );
            let material = match index(prim, "material") {
                None => None,
                Some(i) => {
                    let r = self.materials.get(i).ok_or_else(|| {
                        format!(
                            "mesh `{}` uses material {i}, which doesn't exist",
                            name(&meshes[m])
                        )
                    })?;
                    let at = match mesh.materials.iter().position(|x| x == r) {
                        Some(at) => at,
                        None => {
                            mesh.materials.push(r.clone());
                            mesh.materials.len() - 1
                        }
                    };
                    Some(u32::try_from(at).map_err(|_| "too many materials")?)
                }
            };
            mesh.primitives.push(Primitive {
                name: if k == 0 {
                    mesh_name.to_owned()
                } else {
                    format!("{mesh_name}_{k}")
                },
                node: out,
                skinned: skinned
                    && prim
                        .get("attributes")
                        .and_then(|a| a.get("JOINTS_0"))
                        .is_some(),
                material,
                levels,
            });
        }
        Ok(())
    }

    fn level(&self, prim: &Value, transform: Mat4, skinned: bool) -> Result<Level, String> {
        let attrs = prim
            .get("attributes")
            .ok_or("a primitive has no attributes")?;
        let attr = |key: &str| index(attrs, key);
        let (pos, _) = self
            .g
            .accessor(attr("POSITION").ok_or("a primitive has no positions")?)?;
        let count = pos.len() / 3;
        // Every attribute has an element per vertex, as many as the positions.
        let short = |values: &[f64], comps: usize, key: &str| {
            if values.len() < count * comps {
                Err(format!(
                    "a primitive's {key} has fewer elements than positions"
                ))
            } else {
                Ok(())
            }
        };
        let normal_m = Mat3::from_mat4(transform).inverse().transpose();
        let mut vertices: Vec<Vertex> = (0..count)
            .map(|v| Vertex {
                position: transform.transform_point3(Vec3::new(
                    pos[v * 3] as f32,
                    pos[v * 3 + 1] as f32,
                    pos[v * 3 + 2] as f32,
                )),
                ..Vertex::default()
            })
            .collect();
        let indices: Vec<u32> = match index(prim, "indices") {
            Some(a) => self.g.accessor(a)?.0.iter().map(|&i| i as u32).collect(),
            None => (0..count as u32).collect(),
        };
        if !indices.len().is_multiple_of(3) || indices.iter().any(|&i| i as usize >= count) {
            return Err("a primitive's indices don't form triangles of its vertices".into());
        }
        let mut indices = indices;
        if transform.determinant() < 0.0 {
            // A mirroring scale turns the triangles over; flipping restores their winding.
            for t in indices.as_chunks_mut::<3>().0 {
                t.swap(1, 2);
            }
        }
        if let Some(a) = attr("NORMAL") {
            let (n, _) = self.g.accessor(a)?;
            short(&n, 3, "NORMAL")?;
            for (v, out) in vertices.iter_mut().enumerate() {
                let raw = Vec3::new(n[v * 3] as f32, n[v * 3 + 1] as f32, n[v * 3 + 2] as f32);
                out.normal = (normal_m * raw).normalize_or_zero();
            }
        } else {
            for t in indices.as_chunks::<3>().0 {
                let [a, b, c] = t.map(|i| vertices[i as usize].position);
                let face = (b - a).cross(c - a);
                for &i in t {
                    vertices[i as usize].normal += face;
                }
            }
            for v in &mut vertices {
                v.normal = v.normal.normalize_or_zero();
            }
        }
        if let Some(a) = attr("TEXCOORD_0") {
            let (uv, _) = self.g.accessor(a)?;
            short(&uv, 2, "TEXCOORD_0")?;
            for (v, out) in vertices.iter_mut().enumerate() {
                out.uv = Vec2::new(uv[v * 2] as f32, uv[v * 2 + 1] as f32);
            }
        }
        if let Some(a) = attr("COLOR_0") {
            let (c, comps) = self.g.accessor(a)?;
            let comps = comps.max(1);
            short(&c, comps, "COLOR_0")?;
            for (v, out) in vertices.iter_mut().enumerate() {
                out.sway = (c[v * comps] as f32).clamp(0.0, 1.0);
            }
        }
        if skinned {
            self.influences(attrs, &mut vertices)?;
        }
        Ok(Level { vertices, indices })
    }

    /// Reads every joint and weight set, keeps each vertex's 4 strongest influences, and
    /// renormalizes their weights (ENG-REN-048).
    fn influences(&self, attrs: &Value, vertices: &mut [Vertex]) -> Result<(), String> {
        let Some((_, map)) = &self.skin else {
            return Ok(());
        };
        let mut all: Vec<Vec<(u16, f32)>> = vec![Vec::new(); vertices.len()];
        for set in 0.. {
            let (Some(j), Some(w)) = (
                index(attrs, &format!("JOINTS_{set}")),
                index(attrs, &format!("WEIGHTS_{set}")),
            ) else {
                break;
            };
            let (joints, jc) = self.g.accessor(j)?;
            let (weights, wc) = self.g.accessor(w)?;
            if joints.len() < all.len() * jc || weights.len() < all.len() * wc {
                return Err(format!(
                    "a primitive's JOINTS_{set} or WEIGHTS_{set} has fewer elements than positions"
                ));
            }
            for (v, list) in all.iter_mut().enumerate() {
                for c in 0..jc.min(wc) {
                    let (joint, weight) = (joints[v * jc + c] as usize, weights[v * wc + c] as f32);
                    if weight > 0.0 {
                        let bone = map.get(&joint).ok_or_else(|| {
                            format!("a vertex names joint {joint}, which its skin lacks")
                        })?;
                        list.push((*bone, weight));
                    }
                }
            }
        }
        for (v, mut list) in vertices.iter_mut().zip(all) {
            list.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            list.truncate(MAX_INFLUENCES);
            let sum: f32 = list.iter().map(|x| x.1).sum();
            if sum <= 0.0 {
                // No influence: the vertex follows the root bone.
                v.weights[0] = 1.0;
                continue;
            }
            for (k, (bone, weight)) in list.into_iter().enumerate() {
                v.joints[k] = bone;
                v.weights[k] = weight / sum;
            }
        }
        Ok(())
    }

    fn add_light(&mut self, mesh: &mut MeshData, gi: usize, out: u32) -> Result<(), String> {
        let node = &array(self.g.doc, "nodes")[gi];
        let Some(l) = node
            .get("extensions")
            .and_then(|e| e.get("KHR_lights_punctual"))
            .and_then(|e| index(e, "light"))
        else {
            return Ok(());
        };
        let lights = self
            .g
            .doc
            .get("extensions")
            .and_then(|e| e.get("KHR_lights_punctual"))
            .map_or(&[][..], |e| array(e, "lights"));
        let light = lights
            .get(l)
            .ok_or_else(|| format!("light {l} doesn't exist"))?;
        let intensity = light
            .get("intensity")
            .and_then(Value::as_f64)
            .unwrap_or(1.0) as f32;
        let range = light
            .get("range")
            .and_then(Value::as_f64)
            .map_or_else(|| (intensity / LIGHT_CUTOFF).sqrt().max(0.5), |r| r as f32);
        let direction = || {
            let (_, rotation, _) = self.world[gi].to_scale_rotation_translation();
            rotation * Vec3::NEG_Z
        };
        let shape = match light.get("type").and_then(Value::as_str) {
            Some("point") => LightShape::Point,
            Some("spot") => {
                let spot = light.get("spot");
                let angle = |key: &str, default: f64| {
                    spot.and_then(|s| s.get(key))
                        .and_then(Value::as_f64)
                        .unwrap_or(default) as f32
                };
                LightShape::Spot {
                    direction: direction(),
                    inner: angle("innerConeAngle", 0.0),
                    outer: angle("outerConeAngle", std::f64::consts::FRAC_PI_4),
                }
            }
            other => {
                self.warnings.push(format!(
                    "light `{}` on node `{}` is of type {other:?}, which a mesh can't hold; it is \
                     left out",
                    name(light),
                    name(node)
                ));
                return Ok(());
            }
        };
        mesh.lights.push(MeshLight {
            node: out,
            shape,
            color: Vec3::from(floats(light, "color", [1.0; 3])),
            intensity,
            range,
        });
        Ok(())
    }
}

/// The bounds and texel density over the finest levels, in mesh space.
/// A skin's joints that name a node of the document's `nodes`; others are left out.
fn skin_joints(skin: &Value, nodes: usize) -> Vec<usize> {
    array(skin, "joints")
        .iter()
        .filter_map(|j| j.as_u64().and_then(|j| usize::try_from(j).ok()))
        .filter(|&j| j < nodes)
        .collect()
}

fn bounds_and_density(mesh: &mut MeshData) {
    let (mut min, mut max) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
    let (mut uv_area, mut area) = (0.0f64, 0.0f64);
    for p in &mesh.primitives {
        let transform = if p.skinned {
            Affine3A::IDENTITY
        } else {
            mesh.node_transform(p.node)
        };
        let Some(level) = p.levels.first() else {
            continue;
        };
        let at: Vec<Vec3> = level
            .vertices
            .iter()
            .map(|v| transform.transform_point3(v.position))
            .collect();
        for &x in &at {
            min = min.min(x);
            max = max.max(x);
        }
        for t in level.indices.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| i as usize);
            area += f64::from((at[b] - at[a]).cross(at[c] - at[a]).length()) * 0.5;
            let [ua, ub, uc] = [a, b, c].map(|i| level.vertices[i].uv);
            uv_area += f64::from((ub - ua).perp_dot(uc - ua).abs()) * 0.5;
        }
    }
    if min.x <= max.x {
        (mesh.bounds_min, mesh.bounds_max) = (min, max);
    }
    mesh.uv_density = if area > 0.0 {
        (uv_area / area).sqrt() as f32
    } else {
        0.0
    };
}
