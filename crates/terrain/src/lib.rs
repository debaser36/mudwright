//! Terrain (ENG-TER): the source format, its cook, the cooked height grid and color map, the
//! levels of detail it is drawn with, and ground cover's scatter. The crate holds the
//! plain-data types and functions over bytes; the world layer registers the asset kind with
//! them, and render and physics build their own data from the cooked terrain (ADR-0010).

#![forbid(clippy::unwrap_used, clippy::expect_used)]

pub mod color_map;
pub mod cook;
pub mod cooked;
pub mod cover;
pub mod lod;
pub mod quadtree;
#[cfg(feature = "editor")]
pub mod sculpt;
pub mod source;

#[cfg(any(test, feature = "testkit"))]
pub mod testkit;
#[cfg(test)]
mod tests;

pub use color_map::{COLOR_MAP_TEXEL, ColorMap, LayerLook, MAX_LAYER_SIDE, bake, color_map_side};
pub use cook::{Cooked, Inputs, cook, image_file};
pub use cooked::{FORMAT_VERSION, Grid, GridSlot, LayerMap, Terrain, WeightPoint, valid_side};
pub use cover::{CoverInstance, CoverKind, MAX_INSTANCES, Scatter, scatter};
pub use lod::{BLEND_FRACTION, Block, FINEST_RANGE_CELLS, Lod, LodView, MESH_QUADS, mesh_indices};
pub use quadtree::{Quadtree, block_cells, root_level};
#[cfg(feature = "editor")]
pub use sculpt::{Brush, Falloff, HeightPatch, HolePatch, Sculpt, WeightPatch, sculpt};
pub use source::{
    Cover, Layer, TerrainError, TerrainSource, WeightResolution, is_logical_path, parse_source,
};
