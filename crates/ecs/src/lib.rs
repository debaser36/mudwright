//! The ECS: entities, the component registry, resources, queries, systems and phases, events,
//! and the command buffer (ENG-CORE, ECS; the contract in ENG-ARCH, Data model; ADR-0002,
//! ADR-0035).

mod borrow;
pub mod commands;
pub mod events;
pub mod hierarchy;
pub mod query;
pub mod registry;
pub mod removal;
pub mod schedule;
pub mod serial;
mod storage;
#[cfg(test)]
mod testutil;
pub mod world;

pub use borrow::{ExclusiveGuard, SharedGuard};
pub use commands::{CommandBuffer, Commands};
pub use events::{EVENT_LIMIT, Events};
pub use hierarchy::{
    Children, Parent, PreviousTransform, Teleported, Transform, WorldTransform,
    add_transform_propagation,
};
pub use query::{Changed, Query, QueryData, With, Without};
pub use registry::{ComponentId, ComponentInfo, Registry};
pub use removal::{REMOVAL_LIMIT, Removals};
pub use schedule::{
    Context, Phase, PhaseEdge, PhaseHook, Schedule, ScheduleBuilder, StartHook, SystemConfig,
    TRANSFORM_PROPAGATION, TRANSFORM_PROPAGATION_LATE,
};
pub use storage::{Mut, Ref};
pub use world::{Res, ResMut, Seen, World};

/// The handle kind of entity IDs.
pub enum EntityKind {}

/// A runtime entity ID: a generational core handle (ENG-CORE, Entities).
pub type Entity = mudwright_core::Handle<EntityKind>;
