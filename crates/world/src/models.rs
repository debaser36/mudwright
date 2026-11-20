//! The world layer's models (ENG-WORLD, Run-time spawns; ENG-REN, Asset kinds): an entity
//! with a [`ModelAsset`] has its mesh requested, and once the mesh and its dependencies are
//! ready, the mesh, its materials, and their textures become render objects and the entity
//! gets its [`Model`]. A failed mesh, material, or texture is made from its kind's
//! placeholder (ENG-REN-033). The simulation never waits for this: the entity exists from the
//! tick that spawns it (ENG-WORLD-044), and one whose mesh is already loaded gets its model in
//! the step it spawns.
//!
//! [`Models`] holds the owning handles of what entities draw, so a mesh stays loaded while an
//! entity uses it and is released, with its render objects, once none does.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use mudwright_assets::{AssetId, AssetRef, AssetState, Assets, OwningHandle, Priority};
use mudwright_ecs::{Entity, With, Without, World, WorldTransform};
use mudwright_render::{
    Gpu, Material, MaterialHandle, MaterialTextures, MeshData, MeshHandle, Passes, Scene,
    TextureData, TextureHandle, TextureSlot,
};

use crate::extract::Model;
use crate::stream::{Persistent, Streaming};

/// The mesh an entity draws, from its defining entry: an item's `mesh`, a character's `body`.
/// Transient; the world layer gives it when the entity spawns.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelAsset(pub AssetRef);

/// The priority an entity's mesh is requested at: a run-time spawn should show soon.
pub const MODEL_PRIORITY: Priority = Priority::Urgent;

/// The most entities with a model checked per step for having left, despawned, or lost their
/// world presence, whose meshes are then released.
pub const USER_CHECKS: usize = 256;

/// GPU work for the render passes, in the order it was made.
#[derive(Debug)]
enum GpuWork {
    Mesh(MeshHandle, Arc<MeshData>),
    Texture(TextureHandle, Arc<TextureData>),
    RemoveMesh(MeshHandle),
    RemoveTexture(TextureHandle),
}

/// The render objects every failed asset shares, and glTF's default material.
#[derive(Clone, Copy, Debug)]
struct Placeholders {
    mesh: MeshHandle,
    texture: TextureHandle,
    material: MaterialHandle,
    default_material: MaterialHandle,
}

/// A mesh's render objects, once made.
struct MadeMesh {
    /// Its scene mesh; the placeholder's for a failed mesh, which it doesn't own.
    mesh: MeshHandle,
    own: bool,
    /// The material of each primitive.
    materials: Arc<[MaterialHandle]>,
    /// The material assets it holds a use of.
    uses: Vec<AssetId>,
}

struct MeshSlot {
    _handle: OwningHandle,
    made: Option<MadeMesh>,
    users: usize,
}

struct MaterialSlot {
    _handle: OwningHandle,
    /// Its scene material; `None` for a failed material, which draws the placeholder's.
    material: Option<MaterialHandle>,
    /// The texture assets it holds a use of.
    uses: Vec<AssetId>,
    users: usize,
}

struct TexSlot {
    _handle: OwningHandle,
    /// Its scene texture; `None` for a failed texture, which draws the placeholder's.
    texture: Option<TextureHandle>,
    users: usize,
}

/// The world layer's models: what entities draw, kept in step with the asset loader and
/// render's [`Scene`], a world resource.
#[derive(Default)]
pub struct Models {
    meshes: HashMap<AssetId, MeshSlot>,
    materials: HashMap<AssetId, MaterialSlot>,
    textures: HashMap<AssetId, TexSlot>,
    /// Meshes requested and not made yet.
    loading: Vec<AssetId>,
    /// Entities whose mesh isn't made yet, and those with a model, with their mesh.
    waiting: Vec<(Entity, AssetId)>,
    attached: Vec<(Entity, AssetId)>,
    /// Carried entities, which draw nothing until dropped.
    held: Vec<Entity>,
    /// Every entity in one of the lists above.
    known: HashSet<Entity>,
    cursor: usize,
    held_cursor: usize,
    placeholders: Option<Placeholders>,
    gpu: Vec<GpuWork>,
}

impl Models {
    /// No models yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Step 2's model work, after the asset loader's results and spawning: requests the
    /// meshes of new entities, makes the meshes that became ready, attaches models, and
    /// releases meshes no entity uses any more. A carried entity has no world presence
    /// (ENG-ENT, Inventories and carrying), so it draws nothing until it is dropped. Does
    /// nothing in a world without a [`Scene`].
    pub fn step(&mut self, world: &mut World, assets: &mut Assets, streaming: &Streaming) {
        if !world.contains_resource::<Scene>() {
            return;
        }
        self.check_users(world, streaming);
        let new: Vec<(Entity, AssetRef)> = world
            .query::<(Entity, &ModelAsset, With<WorldTransform>, Without<Model>)>()
            .filter(|(e, ..)| !self.known.contains(e))
            .map(|(e, m, ..)| (e, m.0.clone()))
            .collect();
        for (e, asset) in new {
            self.known.insert(e);
            if carried(world, streaming, e) {
                self.held.push(e);
                continue;
            }
            let id = asset.id();
            let slot = self.meshes.entry(id).or_insert_with(|| {
                self.loading.push(id);
                MeshSlot {
                    _handle: assets.request(&asset, MODEL_PRIORITY),
                    made: None,
                    users: 0,
                }
            });
            slot.users += 1;
            self.waiting.push((e, id));
        }
        let ready: Vec<AssetId> = self
            .loading
            .iter()
            .copied()
            .filter(|&id| assets.state(id) != AssetState::Loading)
            .collect();
        if !ready.is_empty() {
            self.loading.retain(|id| !ready.contains(id));
            let mut scene = world.resource_mut::<Scene>();
            for id in ready {
                self.make_mesh(&mut scene, assets, id);
            }
        }
        // Attach the models whose meshes are made.
        let mut i = 0;
        while i < self.waiting.len() {
            let (e, id) = self.waiting[i];
            if !uses(world, streaming, e, id) {
                self.waiting.swap_remove(i);
                self.known.remove(&e);
                self.release_mesh(world, id);
                continue;
            }
            let Some(made) = self.meshes.get(&id).and_then(|s| s.made.as_ref()) else {
                i += 1;
                continue;
            };
            let model = Model {
                materials: made.materials.clone(),
                ..Model::new(made.mesh)
            };
            world.insert(e, model);
            self.waiting.swap_remove(i);
            self.attached.push((e, id));
        }
    }

    /// Hands the meshes and textures made since the last call to the render passes, and
    /// removes those released.
    pub fn upload(&mut self, gpu: &mut Gpu, passes: &mut Passes) {
        for work in self.gpu.drain(..) {
            match work {
                GpuWork::Mesh(h, data) => passes.upload_mesh(gpu, h, &data),
                GpuWork::Texture(h, data) => passes.upload_texture(gpu, h, &data),
                GpuWork::RemoveMesh(h) => passes.remove_mesh(gpu, h),
                GpuWork::RemoveTexture(h) => passes.remove_texture(gpu, h),
            }
        }
    }

    /// The GPU work waiting for [`Self::upload`].
    pub fn pending_uploads(&self) -> usize {
        self.gpu.len()
    }

    /// The number of meshes held for entities.
    pub fn mesh_count(&self) -> usize {
        self.meshes.len()
    }

    /// The placeholder mesh, once one was needed.
    pub fn placeholder_mesh(&self) -> Option<MeshHandle> {
        self.placeholders.map(|p| p.mesh)
    }

    /// Checks a bounded number of entities with models for still drawing them, and of
    /// carried ones for having been dropped. One that no longer draws its mesh loses its
    /// model and releases the mesh; a dropped one is taken up again as new.
    fn check_users(&mut self, world: &mut World, streaming: &Streaming) {
        for _ in 0..self.attached.len().min(USER_CHECKS) {
            if self.cursor >= self.attached.len() {
                self.cursor = 0;
            }
            let (e, id) = self.attached[self.cursor];
            if uses(world, streaming, e, id) {
                self.cursor += 1;
                continue;
            }
            self.attached.swap_remove(self.cursor);
            if world.is_alive(e) {
                world.remove::<Model>(e);
            }
            if world.get::<ModelAsset>(e).is_some_and(|m| m.0.id() == id)
                && carried(world, streaming, e)
            {
                self.held.push(e);
            } else {
                self.known.remove(&e);
            }
            self.release_mesh(world, id);
        }
        for _ in 0..self.held.len().min(USER_CHECKS) {
            if self.held_cursor >= self.held.len() {
                self.held_cursor = 0;
            }
            let e = self.held[self.held_cursor];
            if world.has::<ModelAsset>(e) && carried(world, streaming, e) {
                self.held_cursor += 1;
                continue;
            }
            self.held.swap_remove(self.held_cursor);
            self.known.remove(&e);
        }
    }

    fn placeholders(&mut self, scene: &mut Scene) -> Placeholders {
        if let Some(p) = self.placeholders {
            return p;
        }
        let mesh_data = Arc::new(MeshData::placeholder());
        let mesh = scene.add_mesh(mesh_data.info());
        self.gpu.push(GpuWork::Mesh(mesh, mesh_data));
        let texture_data = Arc::new(TextureData::placeholder());
        let texture = scene.add_texture(texture_data.info());
        self.gpu.push(GpuWork::Texture(texture, texture_data));
        // The standard material with the checkerboard texture (ENG-REN, Asset kinds).
        let material = scene.add_material(Material {
            metallic: 0.0,
            textures: MaterialTextures {
                base_color: Some(texture),
                ..MaterialTextures::default()
            },
            ..Material::default()
        });
        let default_material = scene.add_material(Material::default());
        let p = Placeholders {
            mesh,
            texture,
            material,
            default_material,
        };
        self.placeholders = Some(p);
        p
    }

    fn make_mesh(&mut self, scene: &mut Scene, assets: &mut Assets, id: AssetId) {
        let p = self.placeholders(scene);
        let data = assets.value(id).and_then(|v| v.downcast::<MeshData>().ok());
        let made = match data {
            // A failed mesh is the placeholder cube with the checkerboard material.
            None => MadeMesh {
                mesh: p.mesh,
                own: false,
                materials: Arc::from([p.material]),
                uses: Vec::new(),
            },
            Some(data) => {
                let mesh = scene.add_mesh(data.info());
                let mut handles = Vec::with_capacity(data.materials.len());
                let mut used = Vec::with_capacity(data.materials.len());
                for r in &data.materials {
                    used.push(r.id());
                    handles.push(self.use_material(scene, assets, r, p));
                }
                let materials = data
                    .primitives
                    .iter()
                    .map(|prim| {
                        prim.material
                            .and_then(|m| handles.get(m as usize).copied())
                            .unwrap_or(p.default_material)
                    })
                    .collect();
                self.gpu.push(GpuWork::Mesh(mesh, data));
                MadeMesh {
                    mesh,
                    own: true,
                    materials,
                    uses: used,
                }
            }
        };
        if let Some(slot) = self.meshes.get_mut(&id) {
            slot.made = Some(made);
        }
    }

    fn use_material(
        &mut self,
        scene: &mut Scene,
        assets: &mut Assets,
        r: &AssetRef,
        p: Placeholders,
    ) -> MaterialHandle {
        let id = r.id();
        if let Some(slot) = self.materials.get_mut(&id) {
            slot.users += 1;
            return slot.material.unwrap_or(p.material);
        }
        // Loaded with the mesh, as its dependency: this request reads nothing.
        let handle = assets.request(r, MODEL_PRIORITY);
        let asset = assets
            .value(id)
            .and_then(|v| v.downcast::<mudwright_render::MaterialAsset>().ok());
        let (material, uses) = match asset {
            None => (None, Vec::new()),
            Some(asset) => {
                let mut uses = Vec::new();
                let mut handles = HashMap::new();
                for slot in TextureSlot::ALL {
                    if let Some(t) = asset.texture(slot) {
                        uses.push(t.id());
                        let h = self.use_texture(scene, assets, t, p);
                        handles.insert(t.id(), h);
                    }
                }
                let resolved =
                    asset.resolve(|t| handles.get(&t.id()).copied().unwrap_or(p.texture));
                (Some(scene.add_material(resolved)), uses)
            }
        };
        self.materials.insert(
            id,
            MaterialSlot {
                _handle: handle,
                material,
                uses,
                users: 1,
            },
        );
        material.unwrap_or(p.material)
    }

    fn use_texture(
        &mut self,
        scene: &mut Scene,
        assets: &mut Assets,
        r: &AssetRef,
        p: Placeholders,
    ) -> TextureHandle {
        let id = r.id();
        if let Some(slot) = self.textures.get_mut(&id) {
            slot.users += 1;
            return slot.texture.unwrap_or(p.texture);
        }
        let handle = assets.request(r, MODEL_PRIORITY);
        let texture = assets
            .value(id)
            .and_then(|v| v.downcast::<TextureData>().ok())
            .map(|data| {
                let h = scene.add_texture(data.info());
                self.gpu.push(GpuWork::Texture(h, data));
                h
            });
        self.textures.insert(
            id,
            TexSlot {
                _handle: handle,
                texture,
                users: 1,
            },
        );
        texture.unwrap_or(p.texture)
    }

    /// Drops one use of a mesh; the last frees its render objects and owning handle.
    fn release_mesh(&mut self, world: &World, id: AssetId) {
        let Some(slot) = self.meshes.get_mut(&id) else {
            return;
        };
        slot.users -= 1;
        if slot.users > 0 {
            return;
        }
        let Some(slot) = self.meshes.remove(&id) else {
            return;
        };
        self.loading.retain(|l| *l != id);
        let Some(made) = slot.made else {
            return;
        };
        let mut scene = world.resource_mut::<Scene>();
        if made.own {
            scene.remove_mesh(made.mesh);
            self.gpu.push(GpuWork::RemoveMesh(made.mesh));
        }
        for m in made.uses {
            let Some(ms) = self.materials.get_mut(&m) else {
                continue;
            };
            ms.users -= 1;
            if ms.users > 0 {
                continue;
            }
            let Some(ms) = self.materials.remove(&m) else {
                continue;
            };
            if let Some(h) = ms.material {
                scene.remove_material(h);
            }
            for t in ms.uses {
                let Some(ts) = self.textures.get_mut(&t) else {
                    continue;
                };
                ts.users -= 1;
                if ts.users > 0 {
                    continue;
                }
                if let Some(h) = self.textures.remove(&t).and_then(|ts| ts.texture) {
                    scene.remove_texture(h);
                    self.gpu.push(GpuWork::RemoveTexture(h));
                }
            }
        }
    }
}

/// Whether an entity still draws a mesh: alive, in the world, not carried, and with that
/// mesh.
fn uses(world: &World, streaming: &Streaming, e: Entity, id: AssetId) -> bool {
    world.is_alive(e)
        && world.has::<WorldTransform>(e)
        && world.get::<ModelAsset>(e).is_some_and(|m| m.0.id() == id)
        && !carried(world, streaming, e)
}

/// Whether a persistent entity is carried.
fn carried(world: &World, streaming: &Streaming, e: Entity) -> bool {
    world
        .get::<Persistent>(e)
        .is_some_and(|p| streaming.carrier_of(p.0).is_some())
}

#[cfg(test)]
mod tests;
