//! The terrain asset kind, which the world layer registers with the terrain crate's cook and
//! load functions, and the active region's terrain, which loads whole with the region and
//! stays until it unloads (ENG-WORLD, Terrain; ENG-TER, Cooked form and memory; ADR-0010).

use std::any::Any;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mudwright_assets::{
    AssetId, AssetKind, AssetRef, AssetState, Assets, CookOutput, CookedPart, OwningHandle,
    Priority,
};
use mudwright_terrain::{Inputs, Terrain};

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

/// Where the active region's terrain stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerrainStage {
    /// Requested, not loaded yet.
    Loading,
    /// Loaded; it stays until the region unloads (ENG-WORLD-013).
    Loaded,
    /// Failed to load, which is a load failure (ENG-WORLD-033).
    Failed,
}

/// The active region's terrain: its owning handle keeps it loaded.
struct Held {
    id: AssetId,
    handle: Option<OwningHandle>,
    stage: TerrainStage,
}

/// The terrain slot of streaming: requested by the first load-set update of a region,
/// released when the region unloads.
#[derive(Default)]
pub(crate) struct RegionTerrain {
    held: Option<Held>,
    /// Set from the region's unloading until another region becomes active, so no update in
    /// between requests the old region's terrain again.
    released: bool,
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
        match AssetRef::parse(path) {
            Ok(r) => {
                let handle = assets.request(&r, Priority::Background);
                self.held = Some(Held {
                    id: r.id(),
                    handle: Some(handle),
                    stage: TerrainStage::Loading,
                });
                None
            }
            Err(e) => {
                self.held = Some(Held {
                    id: AssetId::of(path),
                    handle: None,
                    stage: TerrainStage::Failed,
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

    /// Step 2's check: a terrain whose load finished is loaded or failed. Returns the load
    /// failure, once.
    pub(crate) fn step(
        &mut self,
        region: &str,
        path: Option<&str>,
        assets: &Assets,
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
                h.stage = TerrainStage::Loaded;
                None
            }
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
}

fn failure(region: &str, path: &str, error: &str) -> String {
    let message = format!("the terrain `{path}` of the region `{region}` failed to load: {error}");
    log::error!("{message}");
    message
}

#[cfg(test)]
mod tests;
