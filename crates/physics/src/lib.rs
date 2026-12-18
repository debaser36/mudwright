//! The physics crate (ENG-PHYS): one physics world for the active region, with bodies and
//! colliders, collision layers, queries, the character controller, water bodies, moving
//! platforms, and loose objects held or put to sleep. It builds on rapier3d, and no rapier or
//! parry type appears in its public API (ADR-0019). It doesn't depend on the ECS; the world
//! layer connects it to components (ENG-PHYS, Physics crate and the world layer). It
//! registers the collision asset kind (ENG-PHYS, Collision shapes). It builds navmesh tiles
//! from the static collision through the navigation crate, the Recast wrapper, whose types
//! stay out of its public API too (ADR-0020, ENG-PHYS-001).

#![forbid(clippy::unwrap_used, clippy::expect_used)]

mod character;
mod collision;
mod layers;
mod loose;
mod nav;
mod platform;
mod shape;
mod terrain;
mod water;
mod world;

pub use character::{
    CharacterDesc, CharacterSettings, CharacterState, Ground, Landing, MAX_PUSH_OUT_SPEED,
    MovementIntent, MovementMode, RESCUE_REACH, STUCK_AFTER,
};
pub use collision::{
    COLLISION_KIND, COLLISION_SUB_ASSET, CollisionAsset, MAX_HULL_VERTICES, SIMPLIFY_ERROR,
    collision_kind,
};
pub use layers::{Layer, LayerError, LayerMask, Layers, MAX_LAYERS};
pub use loose::MAX_AWAKE;
pub use nav::{
    ARRIVAL_DISTANCE, CELL_HEIGHT, CELL_SIZE, DOOR_LOOKAHEAD, DROP_MARGIN, Doorway, Invoker,
    LINK_REACH, LinkCrossing, MAX_TILE_JOBS, NAV_SLICE, NavAgent, NavError, NavLink, NavPath,
    NavState, NavTile, NavTiles, PLANS_PER_TICK, RouteGraph, RouteTileCache, TILE_BORDER,
    TILE_SIZE, TileBuild, TileCoord, TileInput,
};
pub use platform::{BlockedMode, Crushed};
pub use shape::{Contact, HeightField, Pose, QueryShape, Shape, ShapeError};
pub use terrain::{EXPAND_SAMPLES, HeightBlock, HeightMatrix, TerrainField};
pub use water::{FLOAT_HEIGHT, SWIM_DEPTH, WATER_DENSITY, WaterDesc};
pub use world::{
    BodyDesc, BodyId, BodyKind, BodyMarker, DEFAULT_MASS, DEFAULT_PUSH_LIMIT, GRAVITY, Hit, Owner,
    PhysicsWorld, QueryFilter, SweepHit,
};
