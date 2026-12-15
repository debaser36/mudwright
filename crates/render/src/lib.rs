//! The render crate (ENG-REN): the retained scene that render-extract feeds, the per-frame
//! inputs, and the CPU side of each frame: culling, maximum draw distances, levels of detail,
//! the per-frame limits of ENG-REN's Render API, the texture residency policy, the sun's and
//! moon's paths, the graphics settings, the present thread, the GPU device with its memory
//! count and frames in flight, the mesh asset kind with its glTF import, the material asset kind, the frame targets
//! with post-processing, scenery blocks with their clusters, the assignment of lights,
//! decals, and interior volumes to the view's clusters, the interior volumes' blend at a
//! point, exposure adaptation, the skinning pass with worn meshes, the sky pass, custom
//! material shaders, the texture asset kind with its block-compressing cook and its streaming of
//! detail parts, the 2D pass
//! with its draw lists and 2D images, save thumbnails, per-pass GPU times, and the terrain draw.
//! It registers importers, so `unwrap` and `expect` are denied outside tests (ENG-ARCH-043).

#![forbid(clippy::unwrap_used, clippy::expect_used)]

pub mod bloom;
pub mod cluster;
pub mod custom;
pub mod draw2d;
pub mod exposure;
pub mod frame;
pub mod gpu;
pub mod interior;
pub mod lod;
mod maps;
pub mod material;
pub mod mesh;
pub mod opaque;
pub mod passes;
pub mod prepare;
pub mod present;
pub mod residency;
pub mod scene;
pub mod scenery;
pub mod settings;
pub mod shadow;
pub mod skin;
pub mod sky;
mod smaa;
pub mod ssao;
pub mod stream;
pub mod taa;
pub mod terrain;
pub mod texture;
pub mod thumbnail;
pub mod timing;
pub mod view;
pub mod wants;
mod warn;

#[cfg(test)]
mod testing;
#[cfg(any(test, feature = "testkit"))]
pub mod testkit;

pub use bloom::{BLOOM_LEVELS, BLOOM_STRENGTH};
pub use cluster::{
    CLUSTER_SLICES, CLUSTER_TILES_X, CLUSTER_TILES_Y, CLUSTERS, ClusterGrid, ClusterId,
    ClusterOverflow, MAX_DECALS_PER_CLUSTER, MAX_LIGHTS_PER_CLUSTER, MAX_VOLUMES_PER_CLUSTER,
};
pub use custom::{CustomMaterialId, MaterialShader, ShaderError};
pub use draw2d::{DrawList2d, Image2dFormat, Image2dHandle, Rect2d, Texture2d, Vertex2d};
pub use exposure::{
    ADAPTATION_LOG2_MAX, ADAPTATION_LOG2_MIN, BRIGHTER_SECONDS, DARKER_SECONDS, EXPOSURE_KEY,
    Exposure, HISTOGRAM_BINS, HISTOGRAM_IGNORED, HISTOGRAM_LOG2_MAX, HISTOGRAM_LOG2_MIN,
    LuminanceHistogram,
};
pub use frame::{
    MAX_PARTICLES, MAX_PREVIEW_INSTANCES, MAX_PREVIEW_SIZE, MAX_PREVIEW_VIEWS, MAX_RIBBON_POINTS,
    Particle, ParticleBatch, PreviewInstance, PreviewLight, PreviewRefused, PreviewView,
    RibbonBatch, RibbonPoint,
};
pub use gpu::{
    FRAMES_IN_FLIGHT, Gpu, GpuError, GpuFailure, GpuMemory, GpuOptions, PipelineCacheState,
};
pub use interior::{INTERIOR_MARGIN, InteriorBlend, blend_at, volume_weight};
pub use lod::{LOD_RETURN, LOD_THRESHOLDS};
pub use material::{
    AlphaMode, CUSTOM_PARAMS, CustomMaterial, MATERIAL_COOK_VERSION, MATERIAL_KIND, Material,
    MaterialAsset, MaterialHandle, MaterialKind, MaterialTextures, TextureSlot, material_kind,
};
pub use mesh::gltf::LIGHT_CUTOFF;
pub use mesh::{
    Bone, LEVEL_SHARES, Level, MAX_BONES, MAX_INFLUENCES, MAX_LEVEL_STEP, MESH_COOK_VERSION,
    MESH_KIND, MIN_LEVEL_TRIANGLES, MIN_SOURCE_TRIANGLES, MeshData, MeshLight, MeshNode,
    PLACEHOLDER_SIDE, Primitive, Socket, VEGETATION_SETTING, Vertex, mesh_kind,
};
pub use opaque::{MOON_ILLUMINANCE, SUN_ILLUMINANCE};
pub use passes::{FrameStats, GRADING_SIZE, Passes};
pub use prepare::{
    DEFAULT_DRAW_RADII, Draw, DrawStats, MAX_DECALS_IN_VIEW, MAX_LIGHTS_IN_VIEW, MAX_SKINNED,
    MAX_VOLUMES_IN_VIEW, MIN_DEFAULT_DRAW_DISTANCE, Prepared, PreviewSkin, SkinnedInstance,
    WIND_PERIOD, max_draw_distance, reach,
};
pub use present::{
    OUTPUT_TEXTURES, OutputFrame, OutputWait, PRESENT_DEADLINE, PresentMode, PresentTarget,
    Presented, Presenter, SurfaceError, SurfaceHandles, SurfaceTarget, present_mode,
};
pub use residency::{
    Plan, Residency, ResidencyStats, TextureHandle, TextureInfo, vram_budget, wanted_level,
};
pub use scene::{
    Decal, DecalHandle, InstanceHandle, InteriorVolume, LightHandle, LightShape, LocalLight,
    MeshHandle, MeshInfo, MeshInstance, Scene, VolumeHandle,
};
pub use scenery::{
    MAX_CLUSTER_OBJECTS, SceneryBlock, SceneryHandle, SceneryObject, split_clusters,
};
pub use settings::{
    AntiAliasing, GraphicsSettings, MAX_RENDER_SCALE, MIN_RENDER_SCALE, OptionError, Options,
    Preset, TextureQuality, VSYNC,
};
pub use shadow::{
    Cascade, MAX_SHADOWED_LIGHTS, SHADOW_DISTANCE, SHADOW_SWAP, ShadowedLight, cascade_slices,
};
pub use skin::{
    BonePose, MissingBone, Skeleton, TickPoses, bind_worn, bone_globals, skin_matrices,
    skin_vertex, slerp_shortest,
};
pub use sky::{
    Body, ColorGrading, DirectionalLight, LIGHT_FADE, SkyParams, SkyState, SunSide, TimeOfDay,
    Weather,
};
pub use ssao::SSAO_RADIUS;
pub use stream::{GpuUploads, TextureStream, TextureUploads};
pub use taa::{JITTER_SAMPLES, jitter_offset};
#[cfg(feature = "editor")]
pub use terrain::TerrainPatch;
pub use terrain::{
    CoverMesh, TERRAIN_UPLOAD_CAP_LOADING, TERRAIN_UPLOAD_CAP_OTHER, TerrainBlocks,
    TerrainLayerTextures, TerrainTextures, TerrainView,
};
pub use texture::{
    DEFAULT_MAX_SIZE, Image, MAX_SIZE_SETTING, MAX_SOURCE_SIDE, PLACEHOLDER_MAGENTA,
    PLACEHOLDER_SQUARE, PLACEHOLDER_TEXELS, TEXTURE_COOK_VERSION, TEXTURE_KIND, TextureData,
    TextureFormat, TextureLevel, TextureUsage, USAGE_SETTING, base_level, cook_texture,
    detail_part, image_texture_parts, level_count, level_side, texture_kind,
};
pub use thumbnail::{
    THUMBNAIL_FORMAT, THUMBNAIL_SIZE, THUMBNAIL_TIMEOUT, ThumbnailRequests, ThumbnailTicket,
};
pub use timing::{GPU_PASSES, GpuPass, GpuTimes, MainPart, RenderTimers, TerrainShare};
pub use view::{Camera, Frustum, Sphere};
pub use wants::TextureWant;
