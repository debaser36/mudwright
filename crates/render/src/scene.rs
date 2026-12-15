//! Render's retained scene: objects that persist between frames behind render's own handles
//! (ENG-REN, Render API), and the per-frame inputs collected until the frame is prepared.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Weak};

use mudwright_core::math::{Affine3A, Quat, Vec3, Vec4};
use mudwright_core::{Handle, HandleAllocator};

use crate::frame::FrameInputs;
use crate::material::{Material, MaterialHandle, MaterialKind};
use crate::residency::{TextureHandle, TextureInfo, TextureKind};
use crate::scenery::{BlockState, ClusterHandle, ClusterKind, ClusterState, SceneryKind};
use crate::skin::{Skeleton, TickPoses};
use crate::sky::{SkyParams, TimeOfDay, Weather};
use crate::view::{Camera, Sphere};
use crate::warn::Latch;

/// Kind marker of [`MeshHandle`].
pub enum MeshKind {}
/// Kind marker of [`InstanceHandle`].
pub enum InstanceKind {}
/// Kind marker of [`LightHandle`].
pub enum LightKind {}
/// Kind marker of [`DecalHandle`].
pub enum DecalKind {}
/// Kind marker of [`VolumeHandle`].
pub enum VolumeKind {}

/// A mesh known to render.
pub type MeshHandle = Handle<MeshKind>;
/// A mesh instance in the retained scene.
pub type InstanceHandle = Handle<InstanceKind>;
/// A local light in the retained scene.
pub type LightHandle = Handle<LightKind>;
/// A decal in the retained scene.
pub type DecalHandle = Handle<DecalKind>;
/// An interior volume in the retained scene.
pub type VolumeHandle = Handle<VolumeKind>;

/// What frame preparation needs of a mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshInfo {
    /// The sphere around the mesh's bounds, in mesh space.
    pub bounds: Sphere,
    /// Its levels of detail, the full mesh included; at least 1.
    pub levels: u8,
    /// Its primitives, each drawn on its own; at least 1.
    pub parts: u16,
    /// Texture coordinate units per meter of surface ([`crate::MeshData::uv_density`]), which
    /// wanted levels are estimated from.
    pub uv_density: f32,
}

/// A mesh instance.
#[derive(Clone, Debug, PartialEq)]
pub struct MeshInstance {
    /// The mesh it draws.
    pub mesh: MeshHandle,
    /// Its world transform.
    pub transform: Affine3A,
    /// Its own maximum draw distance in meters, instead of the default (ENG-REN-086).
    pub max_draw_distance: Option<f32>,
    /// Whether it casts shadows.
    pub casts_shadows: bool,
    /// Whether it is skinned, which counts it against [`crate::MAX_SKINNED`].
    pub skinned: bool,
    /// For a worn mesh, the instance of the character that wears it, whose poses it uses
    /// (ENG-REN-028). Its bones are matched to the wearer's by name (ENG-REN-047).
    pub wears: Option<InstanceHandle>,
    /// The primitives of its mesh that no pass draws, by index (ENG-REN-076).
    pub hidden: Arc<[u16]>,
    /// The material of each primitive, by index; primitives past the list's end use its last.
    /// An empty list or a removed material draws the placeholder material.
    pub materials: Arc<[MaterialHandle]>,
}

/// The shape of a local light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LightShape {
    /// Shines in every direction.
    Point,
    /// Shines in a cone around `direction`; the angles are half-angles in radians.
    Spot {
        /// The cone's axis.
        direction: Vec3,
        /// Where the falloff starts.
        inner: f32,
        /// Where the light ends.
        outer: f32,
    },
}

/// A point or spot light.
#[derive(Clone, Debug, PartialEq)]
pub struct LocalLight {
    /// The position in world space.
    pub position: Vec3,
    /// Point or spot.
    pub shape: LightShape,
    /// The linear color.
    pub color: Vec3,
    /// The intensity in candela.
    pub intensity: f32,
    /// The range in meters.
    pub range: f32,
    /// Whether it casts shadows.
    pub casts_shadows: bool,
    /// The area it belongs to, named in overflow warnings (ENG-REN-044).
    pub area: Arc<str>,
}

/// A decal: a box that projects along its local -Z axis onto the surfaces it intersects that
/// face its +Z axis, and what it changes there (ENG-REN, Decals). `size` is the box's full
/// extent along each local axis. Its factors are its whole look until render uploads textures;
/// then they multiply its texture in the decal atlas, as glTF's factors do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Decal {
    /// The box's center.
    pub position: Vec3,
    /// The box's orientation.
    pub rotation: Quat,
    /// The box's full size.
    pub size: Vec3,
    /// The linear base color it gives the surface, and in `w` its opacity, which blends its
    /// base color, roughness, and normal over the surface's.
    pub base_color: Vec4,
    /// The perceptual roughness it gives the surface.
    pub roughness: f32,
    /// The normal it gives the surface, in tangent space with the box's X and Y axes as tangent
    /// and bitangent: +Z leaves the surface's normal as it is.
    pub normal: Vec3,
}

impl Default for Decal {
    /// A white, fully opaque, rough, flat 1 m box at the origin.
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            size: Vec3::ONE,
            base_color: Vec4::ONE,
            roughness: 1.0,
            normal: Vec3::Z,
        }
    }
}

/// An interior volume (ENG-REN, Lighting); `size` is its box's full extent.
#[derive(Clone, Debug, PartialEq)]
pub struct InteriorVolume {
    /// The box's center.
    pub position: Vec3,
    /// The box's orientation.
    pub rotation: Quat,
    /// The box's full size.
    pub size: Vec3,
    /// The linear ambient color.
    pub ambient_color: Vec3,
    /// The ambient intensity: with the color, the ambient irradiance in lux.
    pub ambient_intensity: f32,
    /// The exposure bias in stops.
    pub exposure_bias: f32,
    /// Whether the directional light is off inside.
    pub directional_off: bool,
    /// The ID of the place entry that lists it; of two equal boxes, the first by code point wins.
    pub entry: Arc<str>,
    /// Its position in that entry's list; within one entry, the lower wins among equal boxes.
    pub index: u32,
}

impl InteriorVolume {
    /// Whether a point lies inside its box.
    pub fn contains(&self, point: Vec3) -> bool {
        let local = self.rotation.inverse() * (point - self.position);
        local.abs().cmple(self.size * 0.5).all()
    }
}

/// The sphere around a box of this center and full size.
pub(crate) fn box_sphere(center: Vec3, size: Vec3) -> Sphere {
    Sphere {
        center,
        radius: size.length() * 0.5,
    }
}

/// Retained objects of one kind, behind generational handles.
pub(crate) struct Slots<K, T> {
    alloc: HandleAllocator<K>,
    items: Vec<Option<T>>,
}

impl<K, T> Slots<K, T> {
    pub(crate) fn new() -> Self {
        Self {
            alloc: HandleAllocator::new(),
            items: Vec::new(),
        }
    }

    pub(crate) fn insert(&mut self, item: T) -> Handle<K> {
        let h = self.alloc.allocate();
        let i = h.index() as usize;
        if self.items.len() <= i {
            self.items.resize_with(i + 1, || None);
        }
        self.items[i] = Some(item);
        h
    }

    pub(crate) fn get(&self, h: Handle<K>) -> Option<&T> {
        if !self.alloc.is_live(h) {
            return None;
        }
        self.items.get(h.index() as usize)?.as_ref()
    }

    pub(crate) fn get_mut(&mut self, h: Handle<K>) -> Option<&mut T> {
        if !self.alloc.is_live(h) {
            return None;
        }
        self.items.get_mut(h.index() as usize)?.as_mut()
    }

    pub(crate) fn remove(&mut self, h: Handle<K>) -> Option<T> {
        if !self.alloc.free(h) {
            return None;
        }
        self.items.get_mut(h.index() as usize)?.take()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (Handle<K>, &T)> {
        self.items.iter().enumerate().filter_map(|(i, t)| {
            let t = t.as_ref()?;
            Some((self.alloc.live_at(u32::try_from(i).ok()?)?, t))
        })
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = (Handle<K>, &mut T)> {
        let alloc = &self.alloc;
        self.items.iter_mut().enumerate().filter_map(move |(i, t)| {
            let t = t.as_mut()?;
            Some((alloc.live_at(u32::try_from(i).ok()?)?, t))
        })
    }
}

/// A mesh instance with the state render keeps for it.
pub(crate) struct InstanceState {
    pub(crate) desc: MeshInstance,
    /// The level of detail it was last drawn at (ENG-REN-015).
    pub(crate) lod: u8,
    /// The scenery cluster it belongs to; none for an instance added on its own.
    pub(crate) cluster: Option<ClusterHandle>,
    /// Its tick poses, for a skinned instance that isn't worn.
    pub(crate) poses: Option<TickPoses>,
    /// A worn mesh's bones matched to its wearer's.
    pub(crate) binding: Binding,
}

impl InstanceState {
    pub(crate) fn new(desc: MeshInstance, cluster: Option<ClusterHandle>) -> Self {
        Self {
            desc,
            lod: 0,
            cluster,
            poses: None,
            binding: Binding::Unchecked,
        }
    }
}

/// A worn mesh's binding to its wearer's skeleton (ENG-REN-047).
#[derive(Clone, Debug, Default)]
pub(crate) enum Binding {
    /// Not matched since the instance, its wearer, or a skeleton last changed.
    #[default]
    Unchecked,
    /// For each of the worn mesh's bones, the wearer's bone of its name.
    Bound(Arc<[u16]>),
    /// A bone is missing from the wearer's skeleton: the error was logged, and it isn't drawn.
    Missing,
}

/// A decal with its run-time state.
pub(crate) struct DecalState {
    pub(crate) decal: Decal,
    /// For a run-time decal: its spawn order and fade.
    pub(crate) spawned: Option<Spawned>,
}

/// A run-time decal's fade (ENG-REN-036).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Spawned {
    /// Its spawn order: the earliest has the lowest.
    pub(crate) order: u64,
    /// The simulated seconds it fades out over.
    pub(crate) fade_out: f32,
    /// The simulated seconds since the frame after its spawn.
    pub(crate) age: f32,
    /// Spawned since the last frame was prepared, so that frame's time doesn't age it.
    pub(crate) new: bool,
}

impl DecalState {
    /// How much of the decal's opacity is left: 1 for a placed decal, and for a run-time decal
    /// falling linearly from 1 when spawned to 0 at its fade-out time.
    pub(crate) fn fade(&self) -> f32 {
        self.spawned.map_or(1.0, |s| {
            if s.fade_out > 0.0 {
                (1.0 - s.age / s.fade_out).clamp(0.0, 1.0)
            } else {
                0.0
            }
        })
    }
}

/// The overflow latches of the per-frame limits.
#[derive(Default)]
pub(crate) struct Latches {
    pub(crate) particles: Latch,
    pub(crate) ribbons: Latch,
    pub(crate) previews: Latch,
    pub(crate) preview_instances: Latch,
    pub(crate) preview_size: Latch,
    pub(crate) skinned: Latch,
    pub(crate) decals: Latch,
    pub(crate) volumes: Latch,
}

/// Render's retained scene and the frame's inputs. Render-extract creates, updates, and
/// removes objects; [`Scene::prepare`] turns them into what the frame's passes draw.
pub struct Scene {
    pub(crate) meshes: Slots<MeshKind, MeshInfo>,
    pub(crate) instances: Slots<InstanceKind, InstanceState>,
    pub(crate) lights: Slots<LightKind, LocalLight>,
    pub(crate) decals: Slots<DecalKind, DecalState>,
    pub(crate) volumes: Slots<VolumeKind, InteriorVolume>,
    pub(crate) clusters: Slots<ClusterKind, ClusterState>,
    pub(crate) scenery: Slots<SceneryKind, BlockState>,
    pub(crate) skeletons: HashMap<MeshHandle, Skeleton>,
    /// Preview worn meshes' bones matched to their wearers', by worn and wearing mesh: `None`
    /// when a bone is missing, which was logged (ENG-REN-047).
    pub(crate) preview_bindings: HashMap<(MeshHandle, MeshHandle), Option<Arc<[u16]>>>,
    pub(crate) materials: Slots<MaterialKind, Material>,
    pub(crate) textures: Slots<TextureKind, TextureInfo>,
    pub(crate) next_spawn: u64,
    /// The main view's camera.
    pub camera: Camera,
    /// The region's view distance in meters (ENG-WORLD, Beyond the loaded areas).
    pub view_distance: f32,
    /// The region's sky parameters.
    pub sky: SkyParams,
    /// The in-game time the sky follows.
    pub time: TimeOfDay,
    /// The weather parameters.
    pub weather: Weather,
    /// The frame's interpolation factor (ENG-LOOP, Accumulator), which blends skinned
    /// instances' tick poses (ENG-REN-059).
    pub interpolation: f32,
    /// The game's exposure bias in stops, added to the interior volumes' (ENG-REN, Exposure).
    pub exposure_bias: f32,
    /// The real time in seconds since the previous frame, which exposure adapts over.
    pub frame_seconds: f32,
    /// The simulated time in seconds since the previous frame, which run-time decals fade
    /// over: zero in frames of states that run no ticks.
    pub simulated_seconds: f32,
    /// The region's terrain, which every pass draws once render has uploaded it (see
    /// [`crate::terrain`]).
    pub terrain: Option<Arc<mudwright_terrain::Terrain>>,
    /// The terrain replacing [`Self::terrain`] in a hot reload (ENG-TER, Hot reload): render
    /// uploads it while the scene's terrain stays drawn, and draws it from the frame whose
    /// scene names it as its terrain, which the world layer does once
    /// [`Scene::terrain_uploaded`] holds for it.
    pub next_terrain: Option<Arc<mudwright_terrain::Terrain>>,
    /// The terrain uploads' cap per frame, in bytes (ENG-TER, Uploads), which the main loop sets
    /// from its state: [`crate::TERRAIN_UPLOAD_CAP_LOADING`] in Loading and Hold, where a new
    /// scene starts, and [`crate::TERRAIN_UPLOAD_CAP_OTHER`] in the other states.
    pub terrain_upload_cap: u64,
    /// The terrain whose GPU data render has completed, as the renderer reports after each
    /// frame from [`crate::Passes::uploaded_terrain`].
    pub uploaded_terrain: Weak<mudwright_terrain::Terrain>,
    /// The replacing terrain whose GPU data render has completed, as the renderer reports after
    /// each frame from [`crate::Passes::uploaded_next_terrain`].
    pub uploaded_next_terrain: Weak<mudwright_terrain::Terrain>,
    /// Whether a renderer draws this scene, which the renderer sets: then the world layer
    /// counts the terrain loaded only once [`Scene::terrain_uploaded`] holds for it (ENG-TER,
    /// Uploads).
    pub rendered: bool,
    /// The textures the terrain's layers and its color map shade with.
    pub terrain_textures: crate::terrain::TerrainTextures,
    /// What the terrain's opaque shading shows: its lit surface, or a debug view.
    pub terrain_view: crate::terrain::TerrainView,
    /// The meshes the terrain's ground cover draws with: entry k is kind k's, the kinds
    /// numbered layer by layer as `mudwright_terrain::cover::kinds` numbers them. A kind
    /// without a mesh, or whose mesh isn't uploaded, draws nothing.
    pub terrain_cover: Vec<Option<crate::terrain::CoverMesh>>,
    /// Terrain strokes previewed on [`Self::terrain`] until a re-cook replaces it (ENG-EDIT,
    /// Terrain sculpt and paint), in order: render writes each one's heights into the drawn
    /// terrain's GPU data once. Clearing the list goes with a new terrain.
    #[cfg(feature = "editor")]
    pub terrain_patches: Vec<Arc<mudwright_terrain::HeightPatch>>,
    /// Whether the engine is in Edit (ENG-LOOP), where a reflection probe is captured again
    /// when anything in its volume changes (ENG-REN-058).
    pub edit_mode: bool,
    /// The simulated seconds vegetation has swayed for, wrapped at [`crate::WIND_PERIOD`].
    pub(crate) wind_seconds: f64,
    pub(crate) frame: FrameInputs,
    pub(crate) latches: Latches,
    /// Areas already warned about for too many lights in view (ENG-REN-044).
    pub(crate) light_areas_warned: Vec<Arc<str>>,
    /// The local lights that cast shadows last frame (ENG-REN-005).
    pub(crate) shadowed: Vec<LightHandle>,
    /// The instances the last prepared frame drew in any view, sorted.
    pub(crate) drawn: Vec<InstanceHandle>,
    /// The share of the visible objects that estimated wanted levels last.
    pub(crate) want_turn: usize,
    /// The wanted levels estimated and not taken yet: the finest level and nearest distance
    /// per texture.
    pub(crate) wants: BTreeMap<TextureHandle, (u8, f32)>,
}

impl Default for Scene {
    fn default() -> Self {
        Self::new()
    }
}

impl Scene {
    /// An empty scene with a default camera and an unlimited view distance.
    pub fn new() -> Self {
        Self {
            meshes: Slots::new(),
            instances: Slots::new(),
            lights: Slots::new(),
            decals: Slots::new(),
            volumes: Slots::new(),
            clusters: Slots::new(),
            scenery: Slots::new(),
            skeletons: HashMap::new(),
            preview_bindings: HashMap::new(),
            materials: Slots::new(),
            textures: Slots::new(),
            next_spawn: 0,
            camera: Camera::default(),
            view_distance: f32::INFINITY,
            sky: SkyParams::default(),
            time: TimeOfDay::default(),
            weather: Weather::default(),
            interpolation: 0.0,
            exposure_bias: 0.0,
            frame_seconds: 0.0,
            simulated_seconds: 0.0,
            terrain: None,
            next_terrain: None,
            terrain_upload_cap: crate::TERRAIN_UPLOAD_CAP_LOADING,
            uploaded_terrain: Weak::new(),
            uploaded_next_terrain: Weak::new(),
            rendered: false,
            terrain_textures: crate::terrain::TerrainTextures::default(),
            terrain_view: crate::terrain::TerrainView::default(),
            terrain_cover: Vec::new(),
            #[cfg(feature = "editor")]
            terrain_patches: Vec::new(),
            edit_mode: false,
            wind_seconds: 0.0,
            frame: FrameInputs::default(),
            latches: Latches::default(),
            light_areas_warned: Vec::new(),
            shadowed: Vec::new(),
            drawn: Vec::new(),
            want_turn: 0,
            wants: BTreeMap::new(),
        }
    }

    /// Whether render has completed the GPU data of `terrain`, and it is the scene's terrain or
    /// the one replacing it.
    pub fn terrain_uploaded(&self, terrain: &Arc<mudwright_terrain::Terrain>) -> bool {
        let is = |t: &Option<Arc<mudwright_terrain::Terrain>>, done: &Weak<_>| {
            t.as_ref().is_some_and(|t| Arc::ptr_eq(t, terrain))
                && std::ptr::eq(done.as_ptr(), Arc::as_ptr(terrain))
        };
        is(&self.terrain, &self.uploaded_terrain)
            || is(&self.next_terrain, &self.uploaded_next_terrain)
    }

    /// Registers a mesh.
    pub fn add_mesh(&mut self, info: MeshInfo) -> MeshHandle {
        self.meshes.insert(info)
    }

    /// Updates a hot-reloaded mesh in place (ENG-REN-062): its handle and every instance of it
    /// stay valid, and draw the new version once [`crate::Passes::upload_mesh`] has its data.
    /// False for a stale handle.
    pub fn update_mesh(&mut self, h: MeshHandle, info: MeshInfo) -> bool {
        self.meshes.get_mut(h).map(|m| *m = info).is_some()
    }

    /// Removes a mesh: its instances are drawn no more from the next frame prepared. Its GPU
    /// data goes with [`crate::Passes::remove_mesh`]. False for a stale handle.
    pub fn remove_mesh(&mut self, h: MeshHandle) -> bool {
        self.skeletons.remove(&h);
        self.preview_bindings.clear();
        self.meshes.remove(h).is_some()
    }

    /// Registers a texture with its mip levels; materials refer to it by the handle.
    pub fn add_texture(&mut self, info: TextureInfo) -> TextureHandle {
        self.textures.insert(info)
    }

    /// Updates a hot-reloaded texture in place: its handle stays valid, and every material
    /// using it draws the new version once [`crate::Passes::upload_texture`] has its data.
    /// False for a stale handle.
    pub fn update_texture(&mut self, h: TextureHandle, info: TextureInfo) -> bool {
        self.textures.get_mut(h).map(|t| *t = info).is_some()
    }

    /// Removes a texture: materials still using it draw the placeholder in its slot. Its GPU
    /// data goes with [`crate::Passes::remove_texture`]. False for a stale handle.
    pub fn remove_texture(&mut self, h: TextureHandle) -> bool {
        self.textures.remove(h).is_some()
    }

    /// The texture's mip levels, or `None` for a stale handle.
    pub fn texture(&self, h: TextureHandle) -> Option<&TextureInfo> {
        self.textures.get(h)
    }

    /// Sets a skinned mesh's skeleton, which its instances' poses and worn meshes' bones refer
    /// to. False for a stale handle.
    pub fn set_skeleton(&mut self, mesh: MeshHandle, skeleton: Skeleton) -> bool {
        if self.meshes.get(mesh).is_none() {
            return false;
        }
        self.skeletons.insert(mesh, skeleton);
        self.preview_bindings.clear();
        for (_, s) in self.instances.iter_mut() {
            s.binding = Binding::Unchecked;
        }
        true
    }

    /// Adds a mesh instance.
    pub fn add_instance(&mut self, desc: MeshInstance) -> InstanceHandle {
        self.insert_instance(desc, None)
    }

    pub(crate) fn insert_instance(
        &mut self,
        desc: MeshInstance,
        cluster: Option<ClusterHandle>,
    ) -> InstanceHandle {
        self.instances.insert(InstanceState::new(desc, cluster))
    }

    /// Replaces a mesh instance's data, keeping its level of detail and poses. False for a
    /// stale handle and for an instance of a scenery block, which changes only with its block.
    pub fn update_instance(&mut self, h: InstanceHandle, desc: MeshInstance) -> bool {
        let Some(s) = self.instances.get_mut(h).filter(|s| s.cluster.is_none()) else {
            return false;
        };
        let new_mesh = s.desc.mesh != desc.mesh;
        if new_mesh || s.desc.wears != desc.wears {
            s.binding = Binding::Unchecked;
        }
        s.desc = desc;
        if new_mesh {
            // Its worn meshes match their bones against a new skeleton.
            for (_, worn) in self.instances.iter_mut() {
                if worn.desc.wears == Some(h) {
                    worn.binding = Binding::Unchecked;
                }
            }
        }
        true
    }

    /// Sets a skinned instance's tick poses, sent whenever a tick changes them. False for a
    /// stale handle.
    pub fn set_poses(&mut self, h: InstanceHandle, poses: TickPoses) -> bool {
        self.instances
            .get_mut(h)
            .map(|s| s.poses = Some(poses))
            .is_some()
    }

    /// A skinned instance's tick poses, as last set.
    pub fn poses(&self, h: InstanceHandle) -> Option<&TickPoses> {
        self.instances.get(h)?.poses.as_ref()
    }

    /// Whether the last frame prepared drew the instance in any view: the main view, a shadow
    /// map, or a preview view, through a preview instance that shows it, or as the wearer of
    /// a worn mesh drawn (ENG-REN, Render API). Animation reads it (ENG-ANIM, Update rate).
    pub fn was_drawn(&self, h: InstanceHandle) -> bool {
        self.drawn.binary_search(&h).is_ok()
    }

    /// Removes a mesh instance. False for a stale handle and for an instance of a scenery
    /// block, which goes only with its block.
    pub fn remove_instance(&mut self, h: InstanceHandle) -> bool {
        if self.instances.get(h).is_none_or(|s| s.cluster.is_some()) {
            return false;
        }
        self.instances.remove(h).is_some()
    }

    /// A mesh instance's data.
    pub fn instance(&self, h: InstanceHandle) -> Option<&MeshInstance> {
        self.instances.get(h).map(|s| &s.desc)
    }

    /// Adds a local light.
    pub fn add_light(&mut self, light: LocalLight) -> LightHandle {
        self.lights.insert(light)
    }

    /// Removes a local light. False for a stale handle.
    pub fn remove_light(&mut self, h: LightHandle) -> bool {
        self.lights.remove(h).is_some()
    }

    /// Adds a placed decal.
    pub fn add_decal(&mut self, decal: Decal) -> DecalHandle {
        self.decals.insert(DecalState {
            decal,
            spawned: None,
        })
    }

    /// Spawns a run-time decal, drawn from the next frame, that fades out over `fade_out`
    /// seconds of simulated time and is then removed (ENG-REN-036).
    pub fn spawn_decal(&mut self, decal: Decal, fade_out: f32) -> DecalHandle {
        self.next_spawn += 1;
        self.decals.insert(DecalState {
            decal,
            spawned: Some(Spawned {
                order: self.next_spawn,
                fade_out,
                age: 0.0,
                new: true,
            }),
        })
    }

    /// Whether a decal is still in the scene; run-time decals are removed once faded out, and
    /// by the decal limit.
    pub fn has_decal(&self, h: DecalHandle) -> bool {
        self.decals.get(h).is_some()
    }

    /// Removes a decal. False for a stale handle.
    pub fn remove_decal(&mut self, h: DecalHandle) -> bool {
        self.decals.remove(h).is_some()
    }

    /// Adds an interior volume.
    pub fn add_volume(&mut self, volume: InteriorVolume) -> VolumeHandle {
        self.volumes.insert(volume)
    }

    /// Removes an interior volume. False for a stale handle.
    pub fn remove_volume(&mut self, h: VolumeHandle) -> bool {
        self.volumes.remove(h).is_some()
    }

    /// The interior volumes.
    pub fn volumes(&self) -> impl Iterator<Item = &InteriorVolume> {
        self.volumes.iter().map(|(_, v)| v)
    }
}
