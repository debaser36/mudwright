//! The terrain asset kind, which the world layer registers with the terrain crate's cook and
//! load functions, and the active region's terrain, which loads whole with the region and
//! stays until it unloads (ENG-WORLD, Terrain; ENG-TER, Cooked form and memory; ADR-0010).
//!
//! Once the terrain is loaded, its physics height field is built on workers (see `build`) and
//! inserted as the terrain's body, while render uploads it from the scene; the terrain counts
//! as loaded only once physics holds its field, with physics, and render's upload is complete,
//! with a renderer drawing the scene (ENG-TER, Uploads). The old region's body leaves physics
//! before a new terrain's build starts.

use std::any::Any;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use mudwright_assets::{
    AssetId, AssetKind, AssetRef, AssetState, Assets, CookOutput, CookedPart, OwningHandle,
    Priority,
};
use mudwright_core::WorkerPool;
use mudwright_ecs::World;
use mudwright_physics::Layer;
use mudwright_render::Scene;
use mudwright_terrain::{Inputs, Terrain};

use crate::physics::Physics;

mod build;

pub(crate) use build::HeightBuild;
pub use build::{TerrainJob, TerrainJobKind};

/// The terrain asset kind's name.
pub const TERRAIN_KIND: &str = "terrain";

/// The terrain source's file extension.
pub const TERRAIN_EXTENSION: &str = "terrain";

/// The terrain asset kind, to register with the assets crate: a terrain source and its images
/// cook to one terrain asset with a base part only, and it has no placeholder, since ground
/// without collision would drop the player through the world (ENG-TER, Failures).
pub fn terrain_kind() -> AssetKind {
    AssetKind {
        name: TERRAIN_KIND.to_owned(),
        extensions: vec![TERRAIN_EXTENSION.to_owned()],
        cook_version: 1,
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
            let cooked =
                mudwright_terrain::cook(&file, input.bytes, &inputs).map_err(|errors| {
                    errors
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("; ")
                })?;
            let references = cooked
                .references
                .iter()
                .map(|r| AssetRef::parse(r).map_err(|e| format!("{file}: `{r}`: {e}")))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(CookOutput {
                assets: vec![CookedPart {
                    sub_asset: None,
                    parts: vec![cooked.terrain.to_bytes()],
                    references,
                    kind: None,
                }],
                other_files: cooked.images.iter().map(PathBuf::from).collect(),
                warnings: Vec::new(),
            })
        }),
        load: Some(Arc::new(|_, bytes| {
            Terrain::from_bytes(&bytes).map(|t| Arc::new(t) as Arc<dyn Any + Send + Sync>)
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
    /// Whether physics holds its height field.
    collided: bool,
    /// Which request this is, so a body or build of an earlier one is told apart.
    generation: u64,
}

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
    /// The jobs of the last build started.
    log: Vec<TerrainJob>,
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
                    collided: false,
                    generation,
                });
                None
            }
            Err(e) => {
                self.held = Some(Held {
                    id: AssetId::of(path),
                    handle: None,
                    stage: TerrainStage::Failed,
                    collided: false,
                    generation,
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
    /// out of physics, then builds the held terrain's height field on `pool` and inserts it as
    /// the terrain's body in the world collision layer. Returns the load failure of a field
    /// that can't be built.
    pub(crate) fn collide<C: 'static>(
        &mut self,
        region: &str,
        path: Option<&str>,
        world: &mut World,
        assets: &Assets,
        pool: &mut WorkerPool<C>,
    ) -> Option<String> {
        let mut physics = world.try_resource_mut::<Physics>()?;
        let current = self.held.as_ref().map(|h| h.generation);
        if let Some((generation, body)) = physics.terrain
            && Some(generation) != current
        {
            physics.world.remove_body(body);
            physics.terrain = None;
        }
        if self
            .build
            .as_ref()
            .is_some_and(|(g, _)| Some(*g) != current)
            && let Some((_, build)) = self.build.take()
        {
            build.cancel(pool);
        }
        let h = self
            .held
            .as_mut()
            .filter(|h| h.stage == TerrainStage::Building && !h.collided)?;
        if self.build.is_none() {
            let terrain = assets.value(h.id)?.downcast::<Terrain>().ok()?;
            self.log.clear();
            self.build = Some((h.generation, HeightBuild::start(terrain, pool)));
        }
        let (_, build) = self.build.as_mut()?;
        let built = build.poll(pool, &mut self.log)?;
        self.build = None;
        let inserted = built.and_then(|(field, layers)| {
            physics
                .world
                .add_terrain(field, Arc::new(layers), Layer::WORLD)
        });
        match inserted {
            Ok(body) => {
                physics.terrain = Some((h.generation, body));
                h.collided = true;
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
    /// renderer drawing the scene.
    pub(crate) fn finish(&mut self, world: &World, assets: &Assets) {
        let Some(h) = self
            .held
            .as_mut()
            .filter(|h| h.stage == TerrainStage::Building)
        else {
            return;
        };
        let collided = h.collided || !world.contains_resource::<Physics>();
        let uploaded = || {
            let scene = world.try_resource::<Scene>();
            let terrain = assets
                .value(h.id)
                .and_then(|v| v.downcast::<Terrain>().ok());
            match (scene, terrain) {
                (Some(scene), Some(t)) => !scene.rendered || scene.terrain_uploaded(&t),
                (scene, _) => scene.is_none_or(|s| !s.rendered),
            }
        };
        if collided && uploaded() {
            h.stage = TerrainStage::Loaded;
        }
    }

    /// Releases the terrain, as the region's unloading does.
    pub(crate) fn release(&mut self) {
        self.held = None;
        self.released = true;
    }

    /// Clears the slot for a region that becomes active.
    pub(crate) fn reset(&mut self) {
        self.held = None;
        self.released = false;
    }

    /// The held terrain's asset and stage.
    pub(crate) fn held(&self) -> Option<(AssetId, TerrainStage)> {
        self.held.as_ref().map(|h| (h.id, h.stage))
    }

    /// The held terrain, by generation and asset, once its asset is loaded: what render
    /// draws.
    pub(crate) fn ready(&self) -> Option<(u64, AssetId)> {
        self.held
            .as_ref()
            .filter(|h| matches!(h.stage, TerrainStage::Building | TerrainStage::Loaded))
            .map(|h| (h.generation, h.id))
    }

    /// The jobs of the last height field build started, in the order they finished.
    pub(crate) fn jobs(&self) -> &[TerrainJob] {
        &self.log
    }
}

fn failure(region: &str, path: &str, error: &str) -> String {
    let message = format!("the terrain `{path}` of the region `{region}` failed to load: {error}");
    log::error!("{message}");
    message
}

#[cfg(test)]
mod tests;
