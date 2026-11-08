//! The world layer (ENG-WORLD): regions and areas, the place and region content kinds,
//! persistent entity IDs, and streaming.
#![forbid(clippy::unwrap_used, clippy::expect_used)]

pub mod bounds;
pub mod ids;
pub mod place;

pub use bounds::{Aabb, BOUND};
pub use ids::{PLACED_BIT, placed_id};
pub use place::{
    BoundsSource, DEFAULT_LOAD_DISTANCE, DEFAULT_VIEW_DISTANCE, IdFn, NoBounds, PLACE_KIND,
    REGION_KIND, area_bounds, place_kind, region_kind, register_world_kinds,
    register_world_kinds_with, view_distance,
};
