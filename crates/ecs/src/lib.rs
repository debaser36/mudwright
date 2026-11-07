//! The ECS: entities, the component registry, resources, and queries (ENG-CORE, ECS; the
//! contract in ENG-ARCH, Data model; ADR-0002, ADR-0035).

mod borrow;
pub mod query;
pub mod registry;
mod storage;
pub mod world;

pub use borrow::{ExclusiveGuard, SharedGuard};
pub use query::{Query, QueryData, With, Without};
pub use registry::{ComponentId, ComponentInfo, Registry};
pub use storage::{Mut, Ref};
pub use world::{Res, ResMut, World};

/// The handle kind of entity IDs.
pub enum EntityKind {}

/// A runtime entity ID: a generational core handle (ENG-CORE, Entities).
pub type Entity = mudwright_core::Handle<EntityKind>;
