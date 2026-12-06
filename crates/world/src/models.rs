//! The world layer's models (ENG-WORLD, Run-time spawns; ENG-REN, Asset kinds): an entity
//! with a [`ModelAsset`] has its mesh requested, and once the mesh and its dependencies are
//! ready, the mesh, its materials, and their textures become render objects and the entity
//! gets its [`Model`]. A failed mesh, material, or texture is made from its kind's
//! placeholder (ENG-REN-033). The simulation never waits for this: the entity exists from the
//! tick that spawns it (ENG-WORLD-044), and one whose mesh is already loaded gets its model in
//! the step it spawns.
//!
//! [`Models`] holds the owning handles of what entities draw, so a mesh stays loaded while an
//! entity uses it and is released, with its render objects, once none does. A texture,
//! material, or mesh that hot reload swaps goes to render under its handle, so the entities
//! that draw it keep their instances; one retried after a failure replaces its placeholder.
//!
//! Each texture it makes goes to the GPU with its base part, and render's texture stream
//! adds the detail levels its visible users want (ENG-REN, Texture residency and VRAM), so
//! what loads, and with it Loading and Hold, never waits for detail parts (ENG-ASSET-029).
//!
//! It hands render the region's terrain once its asset is loaded, with its layers' textures
//! and its ground cover meshes, which are the terrain's dependencies and so loaded with it; a
//! failed one shows its kind's placeholder, the checkerboard or the checkered cube (ENG-TER,
//! Failures). The terrain leaves the scene, and its textures and meshes are released, when the
//! region's terrain is released.
//!
//! A skinned mesh, one with bones, gives render's scene its skeleton, and each entity that
//! draws it a skinned [`Model`] and the skeleton as its [`AnimatedSkeleton`], which its
//! animator poses (ENG-ANIM, Skeletons and clips). Every entity whose model is attached learns
//! its mesh's [`MeshShape`], which the worn system places equipped items by (ENG-ANIM, Worn
//! items).
//!
//! The meshes of the activity props a live NPC's routine names load while it is live, and
//! [`PropModels`] gives render-extract their models once made (ENG-ANIM, Activities).
//!
//! It also hands each area's scenery to render as one scenery block (ENG-WORLD, Spawning),
//! from the step the area's load group is ready until the area has unloaded. The meshes come
//! from the group, so the block is added in the step the area starts spawning. A reloaded
//! place entry's scenery replaces the block once its meshes are made, so the old block stays
//! drawn while a new mesh loads (ENG-WORLD-032).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use mudwright_assets::{AssetId, AssetRef, AssetState, Assets, KindId, OwningHandle, Priority};
use mudwright_ecs::{Entity, With, Without, World, WorldTransform};
use mudwright_render::{
    CoverMesh, Gpu, GpuUploads, MATERIAL_KIND, MESH_KIND, Material, MaterialHandle,
    MaterialTextures, MeshData, MeshHandle, Passes, Scene, SceneryBlock, SceneryHandle,
    SceneryObject, Skeleton, Sphere, TEXTURE_KIND, TerrainLayerTextures, TerrainTextures,
    TextureData, TextureHandle, TextureSlot, TextureStream, split_clusters,
};
use mudwright_terrain::Terrain;
use mudwright_terrain::source::{MAX_COVER_KINDS, MAX_LAYERS};

use crate::animation::{ActivityProps, AnimatedSkeleton};
use crate::extract::{Model, PropModels, affine};
use crate::npc::RoutineState;
use crate::stream::{Persistent, SceneryItem, Streaming};

/// The mesh an entity draws, from its defining entry: an item's `mesh`, a character's `body`.
/// Transient; the world layer gives it when the entity spawns.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelAsset(pub AssetRef);

/// Whether an entity's mesh, once loaded, is skinned. It stays when the entity's model goes,
/// so an equipped rigid item in a slot without the socket it needs isn't attached again to
/// learn it. Transient.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MeshShape {
    /// The mesh asset.
    pub(crate) mesh: AssetId,
    /// Whether it is skinned.
    pub(crate) skinned: bool,
}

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
    /// The sphere around the placeholder mesh's bounds.
    mesh_bounds: Sphere,
    texture: TextureHandle,
    material: MaterialHandle,
    default_material: MaterialHandle,
}

/// A mesh's render objects, once made.
struct MadeMesh {
    /// Its scene mesh; the placeholder's for a failed mesh, which it doesn't own.
    mesh: MeshHandle,
    own: bool,
    /// The sphere around its bounds, in mesh space.
    bounds: Sphere,
    /// The material of each primitive.
    materials: Arc<[MaterialHandle]>,
    /// The material assets it holds a use of.
    uses: Vec<AssetId>,
    /// Its skeleton, if it is skinned.
    skeleton: Option<Skeleton>,
}

struct MeshSlot {
    _handle: OwningHandle,
    /// The asset's name, which its skeleton's errors name.
    name: Arc<str>,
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

/// A version of an area's scenery: the items, and the meshes it holds a use of.
struct Version {
    items: Arc<[SceneryItem]>,
    meshes: Vec<AssetId>,
}

/// An area's scenery in render's scene: the block shown, and a newer version waiting for its
/// meshes.
#[derive(Default)]
struct AreaScenery {
    shown: Option<(Version, SceneryHandle)>,
    next: Option<Version>,
}

/// The region's terrain in render's scene: the held terrain's generation, and the textures and
/// ground cover meshes it holds a use of.
struct ShownTerrain {
    generation: u64,
    /// The version the scene draws.
    terrain: Arc<Terrain>,
    textures: Vec<AssetId>,
    /// Each kind of ground cover's mesh, the kinds numbered layer by layer.
    meshes: Vec<Option<AssetId>>,
}

/// Whether two optional terrains are the same one.
fn option_ptr_eq(a: Option<&Arc<Terrain>>, b: Option<&Arc<Terrain>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (a, b) => a.is_none() && b.is_none(),
    }
}

/// Render's texture stream, with no VRAM budget until one is set.
struct Stream(TextureStream);

impl Default for Stream {
    fn default() -> Self {
        Self(TextureStream::new(u64::MAX))
    }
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
    /// The scenery of each area whose scenery is present.
    scenery: BTreeMap<String, AreaScenery>,
    /// The detail levels of the textures made.
    stream: Stream,
    /// Reloaded assets waiting for their dependencies to load.
    reloads: Vec<AssetId>,
    /// The terrain the scene draws.
    terrain: Option<ShownTerrain>,
    /// The meshes activity props draw, by asset path, each with one use while a prop names
    /// it; `None` for a path that isn't valid.
    props: BTreeMap<Arc<str>, Option<AssetId>>,
}

impl Models {
    /// No models yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Step 2's model work, after the asset loader's results and spawning: requests the
    /// meshes of new entities and of new or reloaded scenery, makes the meshes that became
    /// ready, attaches models, shows the scenery whose meshes are made, and releases meshes
    /// no entity or scenery uses any more. A carried entity has no world presence
    /// (ENG-ENT, Inventories and carrying), so it draws nothing until it is dropped. Does
    /// nothing in a world without a [`Scene`]. First, the wanted levels render estimated in the
    /// last frame ([`Scene::estimate_wants`]) go to the texture stream, which requests from
    /// them in [`Self::upload`].
    pub fn step(&mut self, world: &mut World, assets: &mut Assets, streaming: &Streaming) {
        if !world.contains_resource::<Scene>() {
            return;
        }
        self.stream.0.take_wants(&mut world.resource_mut::<Scene>());
        self.swap_reloaded(world, assets);
        self.check_users(world, assets, streaming);
        self.want_scenery(world, assets, streaming);
        let new: Vec<(Entity, AssetRef)> = world
            .query::<(Entity, &ModelAsset, With<WorldTransform>, Without<Model>)>()
            .filter(|(e, ..)| !self.known.contains(e))
            .map(|(e, m, ..)| (e, m.0.clone()))
            .collect();
        self.want_props(world, assets, streaming);
        for (e, asset) in new {
            self.known.insert(e);
            if carried(world, streaming, e) {
                self.held.push(e);
                continue;
            }
            let id = self.use_mesh(assets, &asset);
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
                self.release_mesh(world, assets, id);
                continue;
            }
            let Some(made) = self.meshes.get(&id).and_then(|s| s.made.as_ref()) else {
                i += 1;
                continue;
            };
            let model = Model {
                materials: made.materials.clone(),
                skinned: made.skeleton.is_some(),
                ..Model::new(made.mesh)
            };
            let skeleton = made.skeleton.clone();
            world.insert(e, model);
            world.insert(
                e,
                MeshShape {
                    mesh: id,
                    skinned: skeleton.is_some(),
                },
            );
            if let Some(skeleton) = skeleton {
                world.insert(e, AnimatedSkeleton(skeleton));
            }
            self.waiting.swap_remove(i);
            self.attached.push((e, id));
        }
        self.show_props(world);
        self.show_scenery(world, assets);
        self.show_terrain(world, assets, streaming);
        self.show_cover(world);
    }

    /// Takes a use of each prop mesh of the activities that a live NPC's routine names, so it
    /// is loaded by the time the NPC needs it (ENG-ANIM, Streaming, hot reload, and failures),
    /// and of each prop an NPC holds; releases those neither names any more.
    fn want_props(&mut self, world: &World, assets: &mut Assets, streaming: &Streaming) {
        if world.registry().id_of::<ActivityProps>().is_none() {
            return;
        }
        let defs = streaming.definitions();
        let npcs = &streaming.table().sim.npcs;
        let mut wanted: BTreeSet<&str> = BTreeSet::new();
        for (p, _) in world.query::<(&Persistent, &RoutineState)>() {
            let Some(routine) = npcs.get(&p.0).and_then(|n| defs.routine(&n.character)) else {
                continue;
            };
            let periods = routine.plans.iter().flat_map(|plan| &plan.periods);
            for activity in periods.filter_map(|period| defs.activity(&period.activity)) {
                wanted.extend(activity.props.iter().map(|prop| prop.mesh.as_str()));
            }
        }
        let mut held: Vec<Arc<str>> = Vec::new();
        for p in world.query::<&ActivityProps>() {
            held.extend(p.0.iter().map(|h| Arc::clone(&h.mesh)));
        }
        wanted.extend(held.iter().map(|h| &**h));
        let gone: Vec<Arc<str>> = self
            .props
            .keys()
            .filter(|p| !wanted.contains(&***p))
            .cloned()
            .collect();
        for path in gone {
            if let Some(Some(id)) = self.props.remove(&path) {
                self.release_mesh(world, assets, id);
            }
        }
        for path in wanted {
            if self.props.contains_key(path) {
                continue;
            }
            let id = match AssetRef::parse(path) {
                Ok(r) => Some(self.use_mesh(assets, &r)),
                Err(e) => {
                    log::error!("the prop mesh `{path}` isn't a valid asset path: {e}");
                    None
                }
            };
            self.props.insert(Arc::from(path), id);
        }
    }

    /// Gives render-extract the models of the prop meshes made, as they are now.
    fn show_props(&self, world: &World) {
        let Some(mut shown) = world.try_resource_mut::<PropModels>() else {
            return;
        };
        let models: HashMap<Arc<str>, Model> = self
            .props
            .iter()
            .filter_map(|(path, id)| {
                let made = self.meshes.get(&(*id)?)?.made.as_ref()?;
                let model = Model {
                    materials: made.materials.clone(),
                    ..Model::new(made.mesh)
                };
                Some((Arc::clone(path), model))
            })
            .collect();
        if shown.0 != models {
            shown.0 = models;
        }
    }

    /// Keeps the scene's terrain the held terrain whose asset is loaded: the one shown before
    /// leaves the scene with its textures, and a new one joins it with its layers' textures and
    /// its color map. A hot reload's new version is the scene's next terrain, which render
    /// uploads while the old one stays drawn, until streaming swaps it in (ENG-TER, Hot
    /// reload); textures both versions use stay loaded.
    fn show_terrain(&mut self, world: &mut World, assets: &mut Assets, streaming: &Streaming) {
        let wanted = streaming.terrain_ready();
        let mut scene = world.resource_mut::<Scene>();
        let shown = |s: &ShownTerrain, (g, t, _): &crate::terrain::ShownTerrain| {
            s.generation == *g && Arc::ptr_eq(&s.terrain, t)
        };
        match (&self.terrain, &wanted) {
            (None, None) => return,
            (Some(s), Some(w)) if shown(s, w) => {
                if !option_ptr_eq(scene.next_terrain.as_ref(), w.2.as_ref()) {
                    scene.next_terrain = w.2.clone();
                }
                return;
            }
            _ => {}
        }
        let old = self.terrain.take();
        scene.terrain = None;
        scene.next_terrain = None;
        scene.terrain_textures = TerrainTextures::default();
        if let Some((generation, terrain, next)) = wanted {
            let p = self.placeholders(&mut scene);
            let mut textures = Vec::new();
            let mut layers = Vec::with_capacity(terrain.layers.len());
            for layer in &terrain.layers {
                let mut handles = [p.texture; 3];
                for (h, path) in
                    handles
                        .iter_mut()
                        .zip([&layer.base_color, &layer.normal, &layer.orm])
                {
                    // The cooker checked the paths, so one that doesn't parse can't occur.
                    if let Ok(r) = AssetRef::parse(path) {
                        *h = self.use_texture(&mut scene, assets, &r, p);
                        textures.push(r.id());
                    }
                }
                let [base_color, normal, orm] = handles;
                layers.push(TerrainLayerTextures {
                    base_color,
                    normal,
                    orm,
                });
            }
            // The color map loads with the terrain, as its dependency (ENG-TER-035).
            let color_map = terrain
                .color_map
                .as_deref()
                .and_then(|path| AssetRef::parse(path).ok())
                .map(|r| {
                    textures.push(r.id());
                    self.use_texture(&mut scene, assets, &r, p)
                });
            // Ground cover's meshes load with the terrain, as its dependencies; a failed one
            // is the placeholder cube, as any failed mesh (ENG-TER-020).
            let meshes = terrain
                .layers
                .iter()
                .take(MAX_LAYERS)
                .flat_map(|l| l.cover.iter().take(MAX_COVER_KINDS))
                .map(|c| {
                    let r = AssetRef::parse(&c.mesh).ok()?;
                    Some(self.use_mesh(assets, &r))
                })
                .collect();
            scene.terrain = Some(Arc::clone(&terrain));
            scene.next_terrain = next;
            scene.terrain_textures = TerrainTextures { layers, color_map };
            self.terrain = Some(ShownTerrain {
                generation,
                terrain,
                textures,
                meshes,
            });
        }
        let (textures, meshes) = old.map(|o| (o.textures, o.meshes)).unwrap_or_default();
        for id in textures {
            self.release_texture(&mut scene, assets, id);
        }
        drop(scene);
        for id in meshes.into_iter().flatten() {
            self.release_mesh(world, assets, id);
        }
    }

    /// Keeps the scene's ground cover meshes those of the shown terrain's kinds whose meshes
    /// are made, with their materials, so a reloaded mesh draws its new version.
    fn show_cover(&self, world: &mut World) {
        let cover: Vec<Option<CoverMesh>> = self
            .terrain
            .iter()
            .flat_map(|t| &t.meshes)
            .map(|id| {
                let made = self.meshes.get(&(*id)?)?.made.as_ref()?;
                Some(CoverMesh {
                    mesh: made.mesh,
                    materials: Arc::clone(&made.materials),
                })
            })
            .collect();
        if world.resource::<Scene>().terrain_cover != cover {
            world.resource_mut::<Scene>().terrain_cover = cover;
        }
    }

    /// Swaps in hot-reloaded textures, materials, and meshes under their render handles (ENG-REN,
    /// GPU resource lifetime and hot reload), so every material and instance that uses one
    /// draws its new version from the next frame and no instance is made again. One that had
    /// failed and loads now gets its own render object in place of its placeholder
    /// (ENG-ASSET-048), and the models and scenery that drew the placeholder draw it. A reload
    /// that failed lists nothing, so the drawn version stays (ENG-ASSET-038).
    ///
    /// Textures go first, then the materials that resolve them, then the meshes that list the
    /// materials, as a re-saved glTF file reloads its mesh and its materials together.
    fn swap_reloaded(&mut self, world: &mut World, assets: &mut Assets) {
        let kinds = [TEXTURE_KIND, MATERIAL_KIND, MESH_KIND].map(KindId::of);
        self.reloads.extend(assets.take_reloaded(&kinds));
        if self.reloads.is_empty() {
            return;
        }
        // A retried mesh or material can load before its dependencies; it waits for them.
        let (reloaded, waiting): (Vec<AssetId>, Vec<AssetId>) = std::mem::take(&mut self.reloads)
            .into_iter()
            .partition(|&id| assets.state(id) != AssetState::Loading);
        self.reloads = waiting;
        let mut remade = BTreeSet::new();
        {
            let mut scene = world.resource_mut::<Scene>();
            let p = self.placeholders(&mut scene);
            for &id in &reloaded {
                self.swap_texture(&mut scene, assets, id, p);
            }
            for &id in &reloaded {
                if self.swap_material(&mut scene, assets, id, p) {
                    remade.extend(
                        self.meshes
                            .iter()
                            .filter(|(_, m)| m.made.as_ref().is_some_and(|m| m.uses.contains(&id)))
                            .map(|(&m, _)| m),
                    );
                }
            }
            for &id in &reloaded {
                if self.swap_mesh(&mut scene, assets, id, p) {
                    remade.insert(id);
                }
            }
        }
        for id in remade {
            self.refresh_users(world, assets, id);
        }
    }

    /// Swaps in a reloaded texture: the new version goes to the GPU under its handle. A texture
    /// that had failed gets its own render texture, which the materials that drew the
    /// checkerboard in its place now draw.
    fn swap_texture(
        &mut self,
        scene: &mut Scene,
        assets: &mut Assets,
        id: AssetId,
        p: Placeholders,
    ) {
        let Some(slot) = self.textures.get_mut(&id) else {
            return;
        };
        let Some(data) = assets
            .value(id)
            .and_then(|v| v.downcast::<TextureData>().ok())
        else {
            return;
        };
        // The swap dropped the detail parts; the stream requests them again.
        if let Some(h) = slot.texture {
            scene.update_texture(h, data.info());
            self.stream.0.track(assets, h, id, Arc::clone(&data));
            self.gpu.push(GpuWork::Texture(h, data));
            return;
        }
        let h = scene.add_texture(data.info());
        slot.texture = Some(h);
        self.stream.0.track(assets, h, id, Arc::clone(&data));
        self.gpu.push(GpuWork::Texture(h, data));
        for (&m, ms) in &self.materials {
            let (Some(mh), true) = (ms.material, ms.uses.contains(&id)) else {
                continue;
            };
            let Some(asset) = assets
                .value(m)
                .and_then(|v| v.downcast::<mudwright_render::MaterialAsset>().ok())
            else {
                continue;
            };
            let resolved = asset.resolve(|t| {
                self.textures
                    .get(&t.id())
                    .and_then(|s| s.texture)
                    .unwrap_or(p.texture)
            });
            scene.update_material(mh, resolved);
        }
    }

    /// Swaps in a reloaded material: its new parameters and textures under its handle, taking
    /// uses of its new textures before dropping the old ones. True when a material that had
    /// failed got its own render material, so the meshes that use it must list it.
    fn swap_material(
        &mut self,
        scene: &mut Scene,
        assets: &mut Assets,
        id: AssetId,
        p: Placeholders,
    ) -> bool {
        if !self.materials.contains_key(&id) {
            return false;
        }
        let Some(asset) = assets
            .value(id)
            .and_then(|v| v.downcast::<mudwright_render::MaterialAsset>().ok())
        else {
            return false;
        };
        let (resolved, uses) = self.resolve_material(scene, assets, &asset, p);
        let Some(slot) = self.materials.get_mut(&id) else {
            return false;
        };
        let old = std::mem::replace(&mut slot.uses, uses);
        let made = match slot.material {
            Some(h) => {
                scene.update_material(h, resolved);
                false
            }
            None => {
                slot.material = Some(scene.add_material(resolved));
                true
            }
        };
        for t in old {
            self.release_texture(scene, assets, t);
        }
        made
    }

    /// Swaps in a reloaded mesh: its new geometry under its handle, with the materials its
    /// new version lists, taking uses of them before dropping the old ones. A mesh that had
    /// failed gets its own render mesh in place of the placeholder cube. True when it was
    /// swapped, so its users must draw its materials and handle.
    fn swap_mesh(
        &mut self,
        scene: &mut Scene,
        assets: &mut Assets,
        id: AssetId,
        p: Placeholders,
    ) -> bool {
        if !self.meshes.get(&id).is_some_and(|s| s.made.is_some()) {
            return false;
        }
        let Some(data) = assets.value(id).and_then(|v| v.downcast::<MeshData>().ok()) else {
            return false;
        };
        let (materials, uses) = self.mesh_materials(scene, assets, &data, p);
        let info = data.info();
        let Some(slot) = self.meshes.get_mut(&id) else {
            return false;
        };
        let skeleton = skeleton_of(&data, &slot.name);
        let Some(made) = slot.made.as_mut() else {
            return false;
        };
        if made.own {
            scene.update_mesh(made.mesh, info);
        } else {
            made.mesh = scene.add_mesh(info);
            made.own = true;
        }
        if let Some(skeleton) = &skeleton {
            scene.set_skeleton(made.mesh, skeleton.clone());
        }
        made.skeleton = skeleton;
        made.bounds = info.bounds;
        made.materials = materials;
        let old = std::mem::replace(&mut made.uses, uses);
        self.gpu.push(GpuWork::Mesh(made.mesh, data));
        for m in old {
            self.release_material(scene, assets, m);
        }
        true
    }

    /// Hands a swapped mesh's handle and materials to the entities that draw it, whose
    /// instances render-extract updates in place, and rebuilds the scenery blocks that show it.
    fn refresh_users(&mut self, world: &mut World, assets: &Assets, id: AssetId) {
        let Some(made) = self.meshes.get(&id).and_then(|s| s.made.as_ref()) else {
            return;
        };
        for &(e, _) in self.attached.iter().filter(|(_, m)| *m == id) {
            if let Some(mut model) = world.get_mut::<Model>(e) {
                model.mesh = made.mesh;
                model.materials = Arc::clone(&made.materials);
                model.skinned = made.skeleton.is_some();
            }
            world.insert(
                e,
                MeshShape {
                    mesh: id,
                    skinned: made.skeleton.is_some(),
                },
            );
            match &made.skeleton {
                Some(skeleton) => {
                    world.insert(e, AnimatedSkeleton(skeleton.clone()));
                }
                None => {
                    world.remove::<AnimatedSkeleton>(e);
                }
            }
        }
        let areas: Vec<String> = self
            .scenery
            .iter()
            .filter(|(_, s)| {
                s.shown
                    .as_ref()
                    .is_some_and(|(v, _)| v.meshes.contains(&id))
            })
            .map(|(a, _)| a.clone())
            .collect();
        for area in areas {
            let Some((items, old)) = self
                .scenery
                .get(&area)
                .and_then(|s| s.shown.as_ref())
                .map(|(v, h)| (Arc::clone(&v.items), *h))
            else {
                continue;
            };
            let block = self.block(assets, &area, &items);
            let h = {
                let mut scene = world.resource_mut::<Scene>();
                scene.remove_scenery(old);
                scene.add_scenery(block)
            };
            if let Some((_, shown)) = self.scenery.get_mut(&area).and_then(|s| s.shown.as_mut()) {
                *shown = h;
            }
        }
    }

    /// Takes one use of a mesh, requesting it if nothing uses it yet.
    fn use_mesh(&mut self, assets: &mut Assets, asset: &AssetRef) -> AssetId {
        let id = asset.id();
        let slot = self.meshes.entry(id).or_insert_with(|| {
            self.loading.push(id);
            MeshSlot {
                _handle: assets.request(asset, MODEL_PRIORITY),
                name: Arc::from(asset.to_string()),
                made: None,
                users: 0,
            }
        });
        slot.users += 1;
        id
    }

    /// Takes up the scenery of areas whose scenery became present or was reloaded, with a
    /// use of each of its meshes, and removes the blocks of areas whose scenery is gone.
    fn want_scenery(&mut self, world: &World, assets: &mut Assets, streaming: &Streaming) {
        let present: BTreeMap<&str, &Arc<[SceneryItem]>> = streaming.present_scenery().collect();
        let gone: Vec<String> = self
            .scenery
            .keys()
            .filter(|a| !present.contains_key(a.as_str()))
            .cloned()
            .collect();
        for area in gone {
            if let Some(s) = self.scenery.remove(&area) {
                if let Some((v, h)) = s.shown {
                    world.resource_mut::<Scene>().remove_scenery(h);
                    self.release_meshes(world, assets, v.meshes);
                }
                if let Some(v) = s.next {
                    self.release_meshes(world, assets, v.meshes);
                }
            }
        }
        for (area, items) in present {
            let latest = self
                .scenery
                .get(area)
                .and_then(|s| s.next.as_ref().or(s.shown.as_ref().map(|(v, _)| v)));
            if latest.is_some_and(|v| Arc::ptr_eq(&v.items, items)) {
                continue;
            }
            let mut seen = HashSet::new();
            let mut meshes = Vec::new();
            for r in items.iter().filter_map(|i| i.asset.as_ref()) {
                if seen.insert(r.id()) {
                    meshes.push(self.use_mesh(assets, r));
                }
            }
            let version = Version {
                items: Arc::clone(items),
                meshes,
            };
            // A version still waiting for its meshes gives way to the newer one.
            let replaced = self
                .scenery
                .entry(area.to_owned())
                .or_default()
                .next
                .replace(version);
            if let Some(v) = replaced {
                self.release_meshes(world, assets, v.meshes);
            }
        }
    }

    /// Shows each waiting scenery version whose meshes are all made, in place of the block
    /// shown before.
    fn show_scenery(&mut self, world: &World, assets: &mut Assets) {
        let ready: Vec<String> = self
            .scenery
            .iter()
            .filter(|(_, s)| {
                s.next.as_ref().is_some_and(|v| {
                    v.meshes
                        .iter()
                        .all(|id| self.meshes.get(id).is_some_and(|m| m.made.is_some()))
                })
            })
            .map(|(a, _)| a.clone())
            .collect();
        for area in ready {
            let Some((next, old)) = self
                .scenery
                .get_mut(&area)
                .and_then(|s| Some((s.next.take()?, s.shown.take())))
            else {
                continue;
            };
            let block = self.block(assets, &area, &next.items);
            let h = {
                let mut scene = world.resource_mut::<Scene>();
                if let Some((_, h)) = &old {
                    scene.remove_scenery(*h);
                }
                scene.add_scenery(block)
            };
            if let Some((v, _)) = old {
                self.release_meshes(world, assets, v.meshes);
            }
            if let Some(s) = self.scenery.get_mut(&area) {
                s.shown = Some((next, h));
            }
        }
    }

    /// An area's scenery block: each item's made mesh at its transform, in spatial clusters,
    /// the lights the meshes define (ENG-REN-050), and the interior volumes.
    fn block(&self, assets: &Assets, area: &str, items: &[SceneryItem]) -> SceneryBlock {
        let name: Arc<str> = Arc::from(area);
        let mut data: HashMap<AssetId, Option<Arc<MeshData>>> = HashMap::new();
        let mut objects = Vec::with_capacity(items.len());
        let mut spheres = Vec::with_capacity(items.len());
        let mut lights = Vec::new();
        for item in items {
            let Some(r) = &item.asset else {
                continue;
            };
            let Some(made) = self.meshes.get(&r.id()).and_then(|s| s.made.as_ref()) else {
                continue;
            };
            let transform = affine(&item.transform);
            spheres.push(Sphere {
                center: transform.transform_point3(made.bounds.center),
                radius: made.bounds.radius * item.transform.scale,
            });
            let mesh = data.entry(r.id()).or_insert_with(|| {
                assets
                    .value(r.id())
                    .filter(|_| made.own)
                    .and_then(|v| v.downcast::<MeshData>().ok())
            });
            if let Some(mesh) = mesh {
                lights.extend(mesh.placed_lights(transform, &name));
            }
            objects.push(SceneryObject {
                mesh: made.mesh,
                transform,
                max_draw_distance: item.draw_distance,
                materials: Arc::clone(&made.materials),
            });
        }
        let clusters = split_clusters(&spheres)
            .into_iter()
            .map(|c| {
                c.into_iter()
                    .filter_map(|i| objects.get(i as usize).cloned())
                    .collect()
            })
            .collect();
        let volumes = (0u32..)
            .zip(items)
            .filter_map(|(i, item)| Some(item.volume.as_ref()?.interior(&item.transform, &name, i)))
            .collect();
        SceneryBlock {
            clusters,
            lights,
            volumes,
            ..SceneryBlock::default()
        }
    }

    fn release_meshes(&mut self, world: &World, assets: &mut Assets, meshes: Vec<AssetId>) {
        for id in meshes {
            self.release_mesh(world, assets, id);
        }
    }

    /// Hands the meshes and textures made since the last call to the render passes, and
    /// removes those released. Then runs the texture stream at `now`, in seconds, after the
    /// wants [`Self::step`] took from render and any [`Self::want_texture`] calls: it requests
    /// the wanted detail levels, and those that arrived join their textures on the GPU.
    pub fn upload(&mut self, gpu: &mut Gpu, passes: &mut Passes, assets: &mut Assets, now: f64) {
        for work in self.gpu.drain(..) {
            match work {
                GpuWork::Mesh(h, data) => passes.upload_mesh(gpu, h, &data),
                GpuWork::Texture(h, data) => passes.upload_texture(gpu, h, &data),
                GpuWork::RemoveMesh(h) => passes.remove_mesh(gpu, h),
                GpuWork::RemoveTexture(h) => passes.remove_texture(gpu, h),
            }
        }
        self.stream
            .0
            .update(now, assets, &mut GpuUploads { gpu, passes });
        for warning in self.stream.0.take_warnings() {
            log::warn!("{warning}");
        }
    }

    /// A visible object at `distance` meters wants mip level `level` of texture `h` this
    /// frame (ENG-REN, Texture residency and VRAM).
    pub fn want_texture(&mut self, h: TextureHandle, level: u8, distance: f32) {
        self.stream.0.want(h, level, distance);
    }

    /// Sets the texture stream's VRAM budget, as the texture quality setting does.
    pub fn set_vram_budget(&mut self, bytes: u64) {
        self.stream.0.set_vram_budget(bytes);
    }

    /// The GPU work waiting for [`Self::upload`].
    pub fn pending_uploads(&self) -> usize {
        self.gpu.len()
    }

    /// The meshes requested and not made yet.
    #[cfg(test)]
    pub(crate) fn pending_loads(&self) -> usize {
        self.loading.len()
    }

    /// The number of meshes held for entities and scenery.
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
    fn check_users(&mut self, world: &mut World, assets: &mut Assets, streaming: &Streaming) {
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
                if world.get::<Model>(e).is_some_and(|m| m.skinned) {
                    world.remove::<AnimatedSkeleton>(e);
                }
                world.remove::<Model>(e);
            }
            if world.get::<ModelAsset>(e).is_some_and(|m| m.0.id() == id)
                && carried(world, streaming, e)
            {
                self.held.push(e);
            } else {
                self.known.remove(&e);
            }
            self.release_mesh(world, assets, id);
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
        let mesh_bounds = mesh_data.info().bounds;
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
            mesh_bounds,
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
                bounds: p.mesh_bounds,
                materials: Arc::from([p.material]),
                uses: Vec::new(),
                skeleton: None,
            },
            Some(data) => {
                let info = data.info();
                let mesh = scene.add_mesh(info);
                let (materials, used) = self.mesh_materials(scene, assets, &data, p);
                let name = self.meshes.get(&id).map(|s| Arc::clone(&s.name));
                let skeleton = skeleton_of(&data, name.as_deref().unwrap_or_default());
                if let Some(skeleton) = &skeleton {
                    scene.set_skeleton(mesh, skeleton.clone());
                }
                self.gpu.push(GpuWork::Mesh(mesh, data));
                MadeMesh {
                    mesh,
                    own: true,
                    bounds: info.bounds,
                    materials,
                    uses: used,
                    skeleton,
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
                let (resolved, uses) = self.resolve_material(scene, assets, &asset, p);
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

    /// A material's parameters with its textures resolved to render textures, taking a use
    /// of each; the texture assets it took uses of come second.
    fn resolve_material(
        &mut self,
        scene: &mut Scene,
        assets: &mut Assets,
        asset: &mudwright_render::MaterialAsset,
        p: Placeholders,
    ) -> (Material, Vec<AssetId>) {
        let mut uses = Vec::new();
        let mut handles = HashMap::new();
        for slot in TextureSlot::ALL {
            if let Some(t) = asset.texture(slot) {
                uses.push(t.id());
                let h = self.use_texture(scene, assets, t, p);
                handles.insert(t.id(), h);
            }
        }
        let resolved = asset.resolve(|t| handles.get(&t.id()).copied().unwrap_or(p.texture));
        (resolved, uses)
    }

    /// The material of each primitive of a mesh, taking a use of each material it lists; the
    /// material assets it took uses of come second. A primitive without one draws glTF's
    /// default material.
    fn mesh_materials(
        &mut self,
        scene: &mut Scene,
        assets: &mut Assets,
        data: &MeshData,
        p: Placeholders,
    ) -> (Arc<[MaterialHandle]>, Vec<AssetId>) {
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
        (materials, used)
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
                self.stream.0.track(assets, h, id, Arc::clone(&data));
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
    fn release_mesh(&mut self, world: &World, assets: &mut Assets, id: AssetId) {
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
            self.release_material(&mut scene, assets, m);
        }
    }

    /// Drops one use of a material; the last frees its render material and its uses of its
    /// textures.
    fn release_material(&mut self, scene: &mut Scene, assets: &mut Assets, id: AssetId) {
        let Some(ms) = self.materials.get_mut(&id) else {
            return;
        };
        ms.users -= 1;
        if ms.users > 0 {
            return;
        }
        let Some(ms) = self.materials.remove(&id) else {
            return;
        };
        if let Some(h) = ms.material {
            scene.remove_material(h);
        }
        for t in ms.uses {
            self.release_texture(scene, assets, t);
        }
    }

    /// The newest version of a texture queued for the GPU under `h`, which the next upload
    /// sends.
    #[cfg(test)]
    pub(crate) fn queued_texture(&self, h: TextureHandle) -> Option<Arc<TextureData>> {
        self.gpu.iter().rev().find_map(|w| match w {
            GpuWork::Texture(t, data) if *t == h => Some(Arc::clone(data)),
            _ => None,
        })
    }

    /// Drops one use of a texture; the last frees its render texture and its detail levels.
    fn release_texture(&mut self, scene: &mut Scene, assets: &mut Assets, id: AssetId) {
        let Some(ts) = self.textures.get_mut(&id) else {
            return;
        };
        ts.users -= 1;
        if ts.users > 0 {
            return;
        }
        if let Some(h) = self.textures.remove(&id).and_then(|ts| ts.texture) {
            scene.remove_texture(h);
            self.stream.0.untrack(assets, h);
            self.gpu.push(GpuWork::RemoveTexture(h));
        }
    }
}

/// Whether an entity still draws a mesh: alive, in the world, not carried unless attached,
/// and with that mesh.
/// A skinned mesh's skeleton, named by its asset; `None` for a mesh without bones.
fn skeleton_of(data: &MeshData, name: &str) -> Option<Skeleton> {
    (!data.bones.is_empty()).then(|| Skeleton {
        mesh: Arc::from(name),
        bones: data.bones.clone().into(),
        sockets: data.sockets.clone().into(),
    })
}

fn uses(world: &World, streaming: &Streaming, e: Entity, id: AssetId) -> bool {
    world.is_alive(e)
        && world.has::<WorldTransform>(e)
        && world.get::<ModelAsset>(e).is_some_and(|m| m.0.id() == id)
        && !carried(world, streaming, e)
}

/// Whether a persistent entity is carried, and not attached to its carrier in worn form
/// (ENG-ANIM, Worn items).
pub(crate) fn carried(world: &World, streaming: &Streaming, e: Entity) -> bool {
    !world.has::<crate::animation::Attached>(e)
        && world
            .get::<Persistent>(e)
            .is_some_and(|p| streaming.carrier_of(p.0).is_some())
}

#[cfg(test)]
mod tests;
