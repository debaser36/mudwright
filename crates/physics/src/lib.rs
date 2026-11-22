//! The physics crate (ENG-PHYS): one physics world for the active region, with bodies and
//! colliders, collision layers, queries, and the character controller. It builds on rapier3d,
//! and no rapier or parry type appears in its public API (ADR-0019). It doesn't depend on the
//! ECS; the world layer connects it to components (ENG-PHYS, Physics crate and the world
//! layer).

mod character;
mod layers;
mod shape;
mod world;

pub use character::{
    CharacterDesc, CharacterSettings, CharacterState, Ground, Landing, MAX_PUSH_OUT_SPEED,
    MovementIntent, MovementMode,
};
pub use layers::{Layer, LayerError, LayerMask, Layers, MAX_LAYERS};
pub use shape::{HeightField, Pose, QueryShape, Shape, ShapeError};
pub use world::{
    BodyDesc, BodyId, BodyKind, BodyMarker, DEFAULT_MASS, GRAVITY, Hit, Owner, PhysicsWorld,
    QueryFilter,
};
