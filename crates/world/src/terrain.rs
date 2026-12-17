//! The terrain asset kind, which the world layer registers with the terrain crate's cook and
//! load functions, and the active region's terrain, which loads whole with the region and
//! stays until it unloads (ENG-WORLD, Terrain; ENG-TER, Cooked form and memory; ADR-0010).
//!
//! Once the terrain is loaded, its physics height field is built on workers (see `build`) and
//! inserted as the terrain's body, while render uploads it from the scene; the terrain counts
//! as loaded only once physics holds its field, with physics, and render's upload is complete,
//! with a renderer drawing the scene (ENG-TER, Uploads). The old region's body leaves physics
//! before a new terrain's build starts.
//!
//! In development builds, a hot reload replaces a loaded terrain in place (ENG-TER, Hot
//! reload): the version in use stays collidable and drawn while the new one's field is built
//! by the same jobs and render uploads it as the scene's next terrain; then step 2 swaps both
//! in one frame, and lifts each character that stood on the old ground and is below the new
//! one onto it (ENG-PHYS, Overlap and push-out). A release job frees the old field and the new
//! version's grid on a worker.
//!
//! The terrain kind's meter counts the asset, then what it keeps once physics and render hold
//! their copies of its grid, and the height field from its matrix's allocation until physics
//! lets go of its body (ENG-TER, Cooked form and memory).

use std::any::Any;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use mudwright_assets::{
    AssetId, AssetKind, AssetRef, AssetState, Assets, Charge, CookOutput, CookedPart, KindId,
    KindMemory, LogicalPath, OwningHandle, Priority,
};
use mudwright_core::{JobClass, WorkerPool};
use mudwright_ecs::World;
use mudwright_physics::{BodyId, Layer, TerrainField};
use mudwright_render::{DEFAULT_MAX_SIZE, Image, Scene, TEXTURE_KIND, TextureUsage};
use mudwright_terrain::{Grid, Inputs, LayerMap, Terrain};

use crate::physics::Physics;

mod build;

pub(crate) use build::HeightBuild;
pub use build::{TerrainJob, TerrainJobKind};

/// The terrain asset kind's name.
pub const TERRAIN_KIND: &str = "terrain";

/// The terrain source's file extension.
pub const TERRAIN_EXTENSION: &str = "terrain";

/// The name of the color map, the terrain's texture sub-asset (ENG-TER-035).
pub const COLOR_MAP_NAME: &str = "color_map";

/// The terrain asset kind, to register with the assets crate: a terrain source and its images
/// cook to one terrain asset with a base part only, which depends on its color map, a
/// sub-asset of render's texture kind, so the color map loads with it (ENG-TER, Cooked form
/// and memory). It has no placeholder, since ground without collision would drop the player
/// through the world (ENG-TER, Failures).
pub fn terrain_kind() -> AssetKind {
    AssetKind {
        name: TERRAIN_KIND.to_owned(),
        extensions: vec![TERRAIN_EXTENSION.to_owned()],
        // Covers the color map too: bumped with render's texture cook version, and when the
        // rules for the layer textures it bakes from change.
        cook_version: 3,
        settings: Default::default(),
        cook: Box::new(|input, read| {
            let file = input.file.to_string_lossy().replace('\\', "/");
            let read_file = |path: &str| read(Path::new(path));
            // The cooker reports a ground cover mesh that doesn't exist through the terrain's
            // references; its triangle count isn't known to a cook of another kind.
            let inputs = Inputs {
                read: &read_file,
                triangles: &|_| None,
            };
            let mut cooked =
                mudwright_terrain::cook(&file, input.bytes, &inputs).map_err(|errors| {
                    errors
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("; ")
                })?;
            let logical = LogicalPath::of_source(input.file)
                .map_err(|e| format!("{file}: the file has no valid logical path: {e}"))?;
            let color_map = format!("{logical}#{COLOR_MAP_NAME}");
            let mut references = cooked
                .references
                .iter()
                .chain([&color_map])
                .map(|r| AssetRef::parse(r).map_err(|e| format!("{file}: `{r}`: {e}")))
                .collect::<Result<Vec<_>, _>>()?;
            references.sort();
            cooked.terrain.color_map = Some(color_map);
            let map = cooked.color_map;
            let image = Image {
                width: map.width,
                height: map.height,
                texels: map.texels,
            };
            // Color with its roughness in alpha, in sRGB BC7 (ENG-TER, Drawing and level of
            // detail): alpha stays linear in an sRGB format.
            let (parts, texture_warnings) =
                mudwright_render::image_texture_parts(image, TextureUsage::Color, DEFAULT_MAX_SIZE);
            let mut warnings = cooked.warnings;
            warnings.extend(
                texture_warnings
                    .into_iter()
                    .map(|w| format!("the color map: {w}")),
            );
            Ok(CookOutput {
                assets: vec![
                    CookedPart {
                        sub_asset: None,
                        parts: vec![cooked.terrain.to_bytes()],
                        references,
                        kind: None,
                    },
                    CookedPart {
                        sub_asset: Some(COLOR_MAP_NAME.to_owned()),
                        parts,
                        references: Vec::new(),
                        kind: Some(TEXTURE_KIND.to_owned()),
                    },
                ],
                other_files: cooked.images.iter().map(PathBuf::from).collect(),
                warnings,
            })
        }),
        load: Some(Arc::new(|_, bytes| {
            Terrain::from_blocks(bytes).map(|t| Arc::new(t) as Arc<dyn Any + Send + Sync>)
        })),
        placeholder: false,
        adds_to: None,
    }
}

/// The last generation given to a terrain request, unique within the process: physics
/// outlives a session's streaming, so a body left from an earlier one is told apart too.
static GENERATIONS: AtomicU64 = AtomicU64::new(0);

/// Where the active region's terrain stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerrainStage {
    /// Requested, not loaded yet.
    Loading,
    /// Loaded, while physics' height field is built from it and render uploads it.
    Building,
    /// Loaded, with physics its height field in physics, and with a renderer its GPU data
    /// complete; it stays until the region unloads (ENG-WORLD-013).
    Loaded,
    /// Failed to load, which is a load failure (ENG-WORLD-033).
    Failed,
}

/// The active region's terrain: its owning handle keeps it loaded.
struct Held {
    id: AssetId,
    handle: Option<OwningHandle>,
    stage: TerrainStage,
    /// The height field physics holds, shared with physics' body: a hot reload reads the old
    /// ground from it once the terrain's grid is released.
    field: Option<TerrainField>,
    /// Which request this is, so a body or build of an earlier one is told apart.
    generation: u64,
    /// The version physics and render use, once loaded.
    terrain: Option<Arc<Terrain>>,
    /// A hot reload's new version, while its field is built and render uploads it.
    incoming: Option<Incoming>,
}

/// The new version of a hot-reloaded terrain, and its height field once built.
struct Incoming {
    terrain: Arc<Terrain>,
    field: Option<(TerrainField, LayerMap, Charge)>,
}

/// What render draws of the held terrain: its generation, the version in use, and a hot
/// reload's new version, which render uploads meanwhile.
pub(crate) type ShownTerrain = (u64, Arc<Terrain>, Option<Arc<Terrain>>);

/// The terrain slot of streaming: requested by the first load-set update of a region,
/// released when the region unloads.
#[derive(Default)]
pub(crate) struct RegionTerrain {
    held: Option<Held>,
    /// Set from the region's unloading until another region becomes active, so no update in
    /// between requests the old region's terrain again.
    released: bool,
    /// The height field build of the held terrain, with its generation.
    build: Option<(u64, HeightBuild)>,
    /// The jobs of the last build started, then the release job of its swap.
    log: Vec<TerrainJob>,
    /// Release jobs applied since the last step, for the log.
    freed: Arc<Mutex<Vec<TerrainJob>>>,
    /// The latest terrain stroke previewed on the version in use, until a re-cook that
    /// includes it replaces the preview (ENG-EDIT, Terrain sculpt and paint).
    #[cfg(feature = "editor")]
    preview: Option<Preview>,
}

/// A terrain stroke's preview: the heights or the holes it changed.
#[cfg(feature = "editor")]
#[derive(Debug, Clone)]
enum Preview {
    Heights(Arc<mudwright_terrain::HeightPatch>),
    Holes(Arc<mudwright_terrain::HolePatch>),
    Weights(Arc<mudwright_terrain::WeightPatch>),
}

#[cfg(feature = "editor")]
impl Preview {
    /// Whether the terrain's grid holds the stroke, as a re-cook that includes it does.
    fn matches(&self, terrain: &Terrain) -> bool {
        match self {
            Self::Heights(p) => p.matches(terrain),
            Self::Holes(p) => p.matches(terrain),
            Self::Weights(p) => p.matches(terrain),
        }
    }

    /// The patch render writes into the drawn terrain.
    fn patch(&self) -> mudwright_render::TerrainPatch {
        use mudwright_render::TerrainPatch;
        match self {
            Self::Heights(p) => TerrainPatch::Heights(Arc::clone(p)),
            Self::Holes(p) => TerrainPatch::Holes(Arc::clone(p)),
            Self::Weights(p) => TerrainPatch::Weights(Arc::clone(p)),
        }
    }
}

/// What a hot reload's swap replaced, freed on a worker by a release job: given back to the OS,
/// a maximum-size terrain's few hundred megabytes take tens of milliseconds where pages are
/// small, which no frame step can spare (ENG-TER-034). The meter's count goes last, so the
/// count never falls below what is still allocated.
struct Replaced {
    field: Option<TerrainField>,
    grid: Option<Arc<Grid>>,
    terrain: Option<Arc<Terrain>>,
    charge: Option<Charge>,
}

impl Replaced {
    fn free(self) {
        let Self {
            field,
            grid,
            terrain,
            charge,
        } = self;
        drop(field);
        drop(grid);
        drop(terrain);
        drop(charge);
    }
}

impl RegionTerrain {
    /// Requests `path`, the active region's terrain, unless it is already held. Returns the
    /// load failure of a path that names no asset.
    pub(crate) fn request(
        &mut self,
        region: &str,
        path: Option<&str>,
        assets: &mut Assets,
    ) -> Option<String> {
        let path = path?;
        if self.held.is_some() || self.released {
            return None;
        }
        let generation = GENERATIONS.fetch_add(1, Ordering::Relaxed) + 1;
        match AssetRef::parse(path) {
            Ok(r) => {
                let handle = assets.request(&r, Priority::Background);
                self.held = Some(Held {
                    id: r.id(),
                    handle: Some(handle),
                    stage: TerrainStage::Loading,
                    field: None,
                    generation,
                    terrain: None,
                    incoming: None,
                });
                None
            }
            Err(e) => {
                self.held = Some(Held {
                    id: AssetId::of(path),
                    handle: None,
                    stage: TerrainStage::Failed,
                    field: None,
                    generation,
                    terrain: None,
                    incoming: None,
                });
                Some(failure(region, path, &e.to_string()))
            }
        }
    }

    /// Raises the terrain to urgent, as entering Hold does.
    pub(crate) fn raise(&self, assets: &mut Assets) {
        if let Some(h) = self.held.as_ref().filter(|h| h.handle.is_some()) {
            assets.raise(h.id, Priority::Urgent);
        }
    }

    /// Step 2's check: a terrain whose load finished is loaded or failed; with physics
    /// (`collides`) or a renderer (`rendered`), a loaded one waits for its height field and its
    /// upload. Returns the load failure, once.
    pub(crate) fn step(
        &mut self,
        region: &str,
        path: Option<&str>,
        assets: &Assets,
        (collides, rendered): (bool, bool),
    ) -> Option<String> {
        let h = self
            .held
            .as_mut()
            .filter(|h| h.stage == TerrainStage::Loading)?;
        match assets.state(h.id) {
            AssetState::Loading => None,
            AssetState::Failed(e) => {
                h.stage = TerrainStage::Failed;
                Some(failure(region, path.unwrap_or_default(), &e))
            }
            AssetState::Ready => {
                h.terrain = assets.value(h.id).and_then(|v| v.downcast().ok());
                if h.terrain.as_ref().is_some_and(|t| t.grid().is_none()) {
                    // Another region holds the same asset and handed its grid over already.
                    h.stage = TerrainStage::Failed;
                    let error =
                        "another region holds it, which handed its grid to physics and render";
                    return Some(failure(region, path.unwrap_or_default(), error));
                }
                h.stage = if collides || rendered {
                    TerrainStage::Building
                } else {
                    TerrainStage::Loaded
                };
                None
            }
        }
    }

    /// Step 2's physics work, after [`Self::step`]: takes a body of a terrain no longer held
    /// out of physics, then builds the held terrain's height field on `pool`, counted against
    /// `memory`, the terrain kind's meter, and inserts it as the terrain's body in the world
    /// collision layer. Returns the load failure of a field that can't be built.
    pub(crate) fn collide<C: 'static>(
        &mut self,
        region: &str,
        path: Option<&str>,
        world: &mut World,
        memory: &KindMemory,
        pool: &mut WorkerPool<C>,
    ) -> Option<String> {
        let mut physics = world.try_resource_mut::<Physics>()?;
        let current = self.held.as_ref().map(|h| h.generation);
        if let Some((generation, body)) = physics.terrain
            && Some(generation) != current
        {
            physics.world.remove_body(body);
            physics.terrain = None;
            physics.terrain_memory = None;
            physics.terrain_surfaces = Arc::from([]);
        }
        // What to build: the held terrain's field, then a hot reload's new version's.
        let h = self.held.as_mut();
        let target = h.and_then(|h| match h.stage {
            TerrainStage::Building if h.field.is_none() => h.terrain.clone(),
            TerrainStage::Loaded => h
                .incoming
                .as_ref()
                .filter(|i| i.field.is_none())
                .map(|i| Arc::clone(&i.terrain)),
            _ => None,
        });
        if self.build.as_ref().is_some_and(|(g, b)| {
            Some(*g) != current || target.as_ref().is_none_or(|t| !Arc::ptr_eq(b.terrain(), t))
        }) && let Some((_, build)) = self.build.take()
        {
            build.cancel(pool);
        }
        let target = target?;
        let h = self.held.as_mut()?;
        if self.build.is_none() {
            self.log.clear();
            self.build = Some((h.generation, HeightBuild::start(target, memory, pool)));
        }
        let (_, build) = self.build.as_mut()?;
        let built = build.poll(pool, &mut self.log)?;
        self.build = None;
        if let Some(incoming) = h.incoming.as_mut().filter(|_| h.field.is_some()) {
            match built {
                Ok(field) => incoming.field = Some(field),
                Err(e) => {
                    h.incoming = None;
                    log::error!(
                        "the reloaded terrain `{}` of the region `{region}` has no height field: {e}; the previous version stays",
                        path.unwrap_or_default()
                    );
                }
            }
            return None;
        }
        let inserted = built.and_then(|(field, layers, charge)| {
            physics
                .world
                .add_terrain(field.clone(), Arc::new(layers), Layer::WORLD)
                .map(|body| (body, field, charge))
        });
        match inserted {
            Ok((body, field, charge)) => {
                physics.terrain = Some((h.generation, body));
                physics.terrain_memory = Some(charge);
                if let Some(terrain) = &h.terrain {
                    physics.terrain_surfaces = crate::surface_sound::layer_surfaces(terrain);
                }
                h.field = Some(field);
                None
            }
            Err(e) => {
                h.stage = TerrainStage::Failed;
                Some(failure(
                    region,
                    path.unwrap_or_default(),
                    &format!("its height field can't be built: {e}"),
                ))
            }
        }
    }

    /// Step 2's last terrain work, after [`Self::collide`]: a terrain being built becomes
    /// loaded once physics holds its field, with physics, and render has uploaded it, with a
    /// renderer drawing the scene. Then both hold their copies of its grid, which the asset
    /// releases (ENG-TER, Cooked form and memory), and the asset counts what it keeps.
    pub(crate) fn finish(&mut self, world: &World, assets: &mut Assets) {
        let Some(h) = self
            .held
            .as_mut()
            .filter(|h| h.stage == TerrainStage::Building)
        else {
            return;
        };
        let collided = h.field.is_some() || !world.contains_resource::<Physics>();
        if collided && uploaded(world, h.terrain.as_ref()) {
            h.stage = TerrainStage::Loaded;
            if let Some(t) = &h.terrain {
                t.release_grid();
                assets.set_value_memory(h.id, t.memory());
            }
        }
    }

    /// Step 2's first terrain work in development builds: a hot reload of the held terrain
    /// becomes its incoming version, whose field [`Self::collide`] builds once the terrain is
    /// loaded. A newer reload replaces one in progress.
    pub(crate) fn take_reload(&mut self, assets: &mut Assets) {
        let reloaded = assets.take_reloaded(&[KindId::of(TERRAIN_KIND)]);
        let Some(h) = self
            .held
            .as_mut()
            .filter(|h| reloaded.contains(&h.id))
            .filter(|h| matches!(h.stage, TerrainStage::Building | TerrainStage::Loaded))
        else {
            return;
        };
        if let Some(terrain) = assets
            .value(h.id)
            .and_then(|v| v.downcast::<Terrain>().ok())
        {
            // A re-cook replaces a stroke's preview only if it includes the latest stroke;
            // the stroke's own reload follows (ENG-EDIT, Terrain sculpt and paint).
            #[cfg(feature = "editor")]
            if self.preview.as_ref().is_some_and(|p| !p.matches(&terrain)) {
                return;
            }
            h.incoming = Some(Incoming {
                terrain,
                field: None,
            });
        }
    }

    /// Step 2's hot-reload swap, after [`Self::collide`]: once the incoming version's field is
    /// built, with physics, and render's upload of it is complete, with a renderer drawing the
    /// scene, it replaces the version in use in physics and, through the models, in the scene,
    /// in the same frame, and its grid is released as the first version's was. Each character
    /// that stood on the old ground and is below the new one is lifted onto it. What the swap
    /// replaced is freed by a release job on `pool`, a long one at the lowest level, since no
    /// load waits for it.
    pub(crate) fn swap<C: 'static>(
        &mut self,
        world: &mut World,
        assets: &mut Assets,
        pool: &mut WorkerPool<C>,
    ) {
        self.log.extend(
            self.freed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .drain(..),
        );
        let Some(h) = self
            .held
            .as_mut()
            .filter(|h| h.stage == TerrainStage::Loaded)
        else {
            return;
        };
        let physics = world.contains_resource::<Physics>();
        let ready = h
            .incoming
            .as_ref()
            .is_some_and(|i| (i.field.is_some() || !physics) && uploaded(world, Some(&i.terrain)));
        if !ready {
            return;
        }
        let Some(incoming) = h.incoming.take() else {
            return;
        };
        #[cfg(feature = "editor")]
        if self.preview.take().is_some()
            && let Some(mut scene) = world.try_resource_mut::<Scene>()
        {
            // The scene's terrain becomes the new version in this frame, through the models.
            scene.terrain_patches.clear();
        }
        let mut replaced = Replaced {
            field: None,
            grid: incoming.terrain.take_grid(),
            terrain: h.terrain.replace(Arc::clone(&incoming.terrain)),
            charge: None,
        };
        assets.set_value_memory(h.id, incoming.terrain.memory());
        if let (Some(mut p), Some((field, layers, charge))) =
            (world.try_resource_mut::<Physics>(), incoming.field)
        {
            let lifts: Vec<(BodyId, f32)> = h
                .field
                .as_ref()
                .map(|old| buried(&p, old, &field))
                .unwrap_or_default();
            match p
                .world
                .add_terrain(field.clone(), Arc::new(layers), Layer::WORLD)
            {
                Ok(body) => {
                    if let Some((_, previous)) = p.terrain.replace((h.generation, body)) {
                        p.world.remove_body(previous);
                    }
                    p.terrain_surfaces = crate::surface_sound::layer_surfaces(&incoming.terrain);
                    // The old body's collider is gone with it, so the slot holds the last
                    // share of the old field.
                    replaced.charge = p.terrain_memory.replace(charge);
                    replaced.field = h.field.replace(field);
                    for (character, height) in lifts {
                        p.world.lift_character(character, height);
                    }
                }
                Err(e) => {
                    log::error!(
                        "the reloaded terrain's height field can't be inserted: {e}; the previous one stays"
                    );
                    replaced.field = Some(field);
                    replaced.charge = Some(charge);
                }
            }
        }
        let freed = Arc::clone(&self.freed);
        pool.submit_long(
            JobClass::Lowest,
            move || {
                let start = Instant::now();
                replaced.free();
                start.elapsed()
            },
            move |time, _: &mut C| {
                freed
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(TerrainJob {
                        kind: TerrainJobKind::Release,
                        time,
                    });
            },
        );
    }

    /// Releases the terrain, as the region's unloading does.
    pub(crate) fn release(&mut self) {
        self.held = None;
        self.released = true;
        #[cfg(feature = "editor")]
        {
            self.preview = None;
        }
    }

    /// Clears the slot for a region that becomes active.
    pub(crate) fn reset(&mut self) {
        self.held = None;
        self.released = false;
        #[cfg(feature = "editor")]
        {
            self.preview = None;
        }
    }

    /// Previews a terrain stroke, the heights `patch` changed, on the loaded terrain at once:
    /// physics' height field takes them, lifting each character now inside the ground onto
    /// it, and the scene, which render draws them from (ENG-EDIT, Terrain sculpt and paint).
    /// The preview stays until a re-cook that includes the stroke replaces the version in
    /// use; a hot reload's new version without it is dropped. False if no terrain is loaded.
    #[cfg(feature = "editor")]
    pub(crate) fn preview(
        &mut self,
        world: &mut World,
        patch: mudwright_terrain::HeightPatch,
    ) -> bool {
        let Some(h) = self
            .held
            .as_mut()
            .filter(|h| h.stage == TerrainStage::Loaded)
        else {
            return false;
        };
        let Some(terrain) = h.terrain.clone() else {
            return false;
        };
        let patch = Arc::new(patch);
        if let Some(old) = h.field.take() {
            let field = old.patched(&terrain, &patch);
            if let Some(mut p) = world.try_resource_mut::<Physics>()
                && let Some((_, body)) = p.terrain
            {
                let lifts = buried(&p, &old, &field);
                let corner = |sx: u32, sz: u32| terrain.sample_position(sx, sz);
                let [x0, z0] = corner(patch.x, patch.z);
                let [x1, z1] = corner(patch.x + patch.width, patch.z + patch.depth);
                p.world
                    .set_terrain_field(body, field.clone(), [x0, z0, x1, z1]);
                for (character, height) in lifts {
                    p.world.lift_character(character, height);
                }
            }
            h.field = Some(field);
        }
        self.show(world, Preview::Heights(patch));
        true
    }

    /// Previews a hole stroke, the cells `patch` made holes or ground, on the loaded terrain
    /// in collision and drawing at once, as [`Self::preview`] does with heights. False if no
    /// terrain is loaded.
    #[cfg(feature = "editor")]
    pub(crate) fn preview_holes(
        &mut self,
        world: &mut World,
        patch: mudwright_terrain::HolePatch,
    ) -> bool {
        let Some(h) = self
            .held
            .as_mut()
            .filter(|h| h.stage == TerrainStage::Loaded)
        else {
            return false;
        };
        let Some(terrain) = h.terrain.clone() else {
            return false;
        };
        let patch = Arc::new(patch);
        if let Some(old) = h.field.take() {
            let field = old.holed(&patch);
            if let Some(mut p) = world.try_resource_mut::<Physics>()
                && let Some((_, body)) = p.terrain
            {
                let corner = |sx: u32, sz: u32| terrain.sample_position(sx, sz);
                let [x0, z0] = corner(patch.x, patch.z);
                let [x1, z1] = corner(patch.x + patch.width, patch.z + patch.depth);
                p.world
                    .set_terrain_field(body, field.clone(), [x0, z0, x1, z1]);
            }
            h.field = Some(field);
        }
        self.show(world, Preview::Holes(patch));
        true
    }

    /// Previews a paint stroke, the weight points `patch` changed, on the loaded terrain in
    /// drawing at once, as [`Self::preview`] does with heights. False if no terrain is loaded.
    #[cfg(feature = "editor")]
    pub(crate) fn preview_weights(
        &mut self,
        world: &mut World,
        patch: mudwright_terrain::WeightPatch,
    ) -> bool {
        let loaded = self
            .held
            .as_ref()
            .is_some_and(|h| h.stage == TerrainStage::Loaded && h.terrain.is_some());
        if loaded {
            self.show(world, Preview::Weights(Arc::new(patch)));
        }
        loaded
    }

    /// Hands a stroke's preview to the scene, which render draws it from, and keeps it until a
    /// re-cook that includes it replaces the version in use; a hot reload's new version
    /// without it is dropped.
    #[cfg(feature = "editor")]
    fn show(&mut self, world: &mut World, preview: Preview) {
        if let Some(mut scene) = world.try_resource_mut::<Scene>() {
            scene.terrain_patches.push(preview.patch());
        }
        if let Some(h) = self.held.as_mut()
            && h.incoming
                .as_ref()
                .is_some_and(|i| !preview.matches(&i.terrain))
        {
            h.incoming = None;
        }
        self.preview = Some(preview);
    }

    /// The version of the held terrain in use, once loaded.
    #[cfg(feature = "editor")]
    pub(crate) fn in_use(&self) -> Option<Arc<Terrain>> {
        let h = self.held.as_ref()?;
        (h.stage == TerrainStage::Loaded).then(|| h.terrain.clone())?
    }

    /// The held terrain's asset and stage.
    pub(crate) fn held(&self) -> Option<(AssetId, TerrainStage)> {
        self.held.as_ref().map(|h| (h.id, h.stage))
    }

    /// What render draws of the held terrain, once its asset is loaded.
    pub(crate) fn ready(&self) -> Option<ShownTerrain> {
        let h = self
            .held
            .as_ref()
            .filter(|h| matches!(h.stage, TerrainStage::Building | TerrainStage::Loaded))?;
        let incoming = h.incoming.as_ref().map(|i| Arc::clone(&i.terrain));
        Some((h.generation, Arc::clone(h.terrain.as_ref()?), incoming))
    }

    /// The height field physics holds of the held terrain, once it is built.
    pub(crate) fn field(&self) -> Option<&TerrainField> {
        self.held.as_ref()?.field.as_ref()
    }

    /// The jobs of the last height field build started, in the order they finished.
    pub(crate) fn jobs(&self) -> &[TerrainJob] {
        &self.log
    }
}

/// Whether render has `terrain`'s GPU data complete, with a renderer drawing the scene; true
/// without one.
fn uploaded(world: &World, terrain: Option<&Arc<Terrain>>) -> bool {
    let scene = world.try_resource::<Scene>();
    match (scene, terrain) {
        (Some(scene), Some(t)) => !scene.rendered || scene.terrain_uploaded(t),
        (scene, _) => scene.is_none_or(|s| !s.rendered),
    }
}

/// How far a character may stand below the old ground and still count as standing on it.
const ON_GROUND: f32 = 0.1;

/// The characters now inside the ground, with the new ground's height beneath each: those
/// whose feet were on or above the old ground and are below the new one. One in a cave below
/// the ground, or over a hole, is not. Both grounds are read from the height fields, since the
/// grids are released by then.
fn buried(p: &Physics, old: &TerrainField, new: &TerrainField) -> Vec<(BodyId, f32)> {
    p.capsules()
        .filter_map(|(_, body)| {
            let feet = p.world.pose(body)?.position;
            let before = old.height_at(feet.x, feet.z)?;
            let after = new.height_at(feet.x, feet.z)?;
            (feet.y >= before - ON_GROUND && feet.y < after).then_some((body, after))
        })
        .collect()
}

fn failure(region: &str, path: &str, error: &str) -> String {
    let message = format!("the terrain `{path}` of the region `{region}` failed to load: {error}");
    log::error!("{message}");
    message
}

#[cfg(test)]
mod color_map_tests;
#[cfg(test)]
mod reload_tests;
#[cfg(test)]
mod tests;
