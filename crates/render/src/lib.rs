//! The render crate (ENG-REN): the retained scene that render-extract feeds, the per-frame
//! inputs, and the CPU side of each frame: culling, maximum draw distances, levels of detail,
//! the per-frame limits of ENG-REN's Render API, the texture residency policy, and the sun's
//! and moon's paths.

pub mod frame;
pub mod lod;
pub mod prepare;
pub mod residency;
pub mod scene;
pub mod sky;
pub mod view;
mod warn;

pub use frame::{
    MAX_PARTICLES, MAX_PREVIEW_INSTANCES, MAX_PREVIEW_SIZE, MAX_PREVIEW_VIEWS, MAX_RIBBON_POINTS,
    Particle, ParticleBatch, PreviewInstance, PreviewLight, PreviewRefused, PreviewView,
    RibbonBatch, RibbonPoint,
};
pub use lod::{LOD_RETURN, LOD_THRESHOLDS};
pub use prepare::{
    DEFAULT_DRAW_RADII, Draw, DrawStats, GraphicsSettings, MAX_DECALS_IN_VIEW, MAX_LIGHTS_IN_VIEW,
    MAX_SKINNED, MAX_VOLUMES_IN_VIEW, MIN_DEFAULT_DRAW_DISTANCE, Prepared, max_draw_distance,
    reach,
};
pub use residency::{
    Plan, Residency, ResidencyStats, TextureHandle, TextureInfo, vram_budget, wanted_level,
};
pub use scene::{
    Decal, DecalHandle, InstanceHandle, InteriorVolume, LightHandle, LightShape, LocalLight,
    MeshHandle, MeshInfo, MeshInstance, Scene, VolumeHandle,
};
pub use sky::{
    Body, ColorGrading, DirectionalLight, LIGHT_FADE, SkyParams, SkyState, SunSide, TimeOfDay,
    Weather,
};
pub use view::{Camera, Frustum, Sphere};
