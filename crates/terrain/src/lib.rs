//! Terrain (ENG-TER): the source format, its cook, and the cooked height grid. The crate holds
//! the plain-data types and functions over bytes; the world layer registers the asset kind
//! with them, and render and physics build their own data from the cooked terrain
//! (ADR-0010).

#![forbid(clippy::unwrap_used, clippy::expect_used)]

pub mod cook;
pub mod cooked;
pub mod source;

#[cfg(any(test, feature = "testkit"))]
pub mod testkit;
#[cfg(test)]
mod tests;

pub use cook::{Cooked, Inputs, cook, image_file};
pub use cooked::{FORMAT_VERSION, LayerMap, Terrain, WeightPoint, valid_side};
pub use source::{
    Cover, Layer, TerrainError, TerrainSource, WeightResolution, is_logical_path, parse_source,
};
