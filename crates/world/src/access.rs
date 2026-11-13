//! Entity access (ENG-ENT, Entities that aren't loaded): query functions and effects read
//! and change a component of any persistent entity, live, stored, or pristine, without
//! waiting for I/O.
//!
//! Stored and pristine state lives in [`Streaming`], outside the ECS world, so the world
//! layer lends it to the world as a resource while logic runs ([`lend`]).

use std::collections::BTreeSet;

use mudwright_content::{EntityName, RunValue};
use mudwright_core::serial::Value;
use mudwright_ecs::World;

use crate::area::AreaTable;
use crate::effects::EffectCx;
use crate::stream::{Resolved, Streaming};

/// Lends the streaming state to the world as a resource while `f` runs, so query functions
/// and effects reach entities that aren't live, then takes it back.
pub fn lend<R>(world: &mut World, streaming: &mut Streaming, f: impl FnOnce(&mut World) -> R) -> R {
    let placeholder = Streaming::new(AreaTable::default(), BTreeSet::new());
    world.insert_resource(std::mem::replace(streaming, placeholder));
    let r = f(world);
    if let Some(back) = world.remove_resource::<Streaming>() {
        *streaming = back;
    }
    r
}

/// The persistent ID of an entity content names, if the streaming state is lent.
pub fn entity_of(world: &World, name: &EntityName) -> Option<u64> {
    let s = world.try_resource::<Streaming>()?;
    match name {
        EntityName::Player => s.player_id(),
        EntityName::Unique { id, .. } => s.definitions().unique_entity(id).or_else(|| {
            (s.definitions().player() == Some(id.as_str()))
                .then(|| s.player_id())
                .flatten()
        }),
        EntityName::Placed { place, name } => Some(crate::ids::placed_id(place, name)),
    }
}

/// The persistent ID an entity value holds.
pub fn id_of(v: &RunValue) -> Option<u64> {
    match v {
        RunValue::Entity(id) => Some(*id),
        _ => None,
    }
}

/// Reports an ID that resolved to "unknown": a placed one as a content error, a spawned
/// one as a damaged save (ENG-ARCH-031).
fn report_unknown(id: u64) {
    if crate::state::is_placed(id) {
        log::error!("content error: the placed entity {id:#x} isn't in the placed-ID index");
    } else {
        log::error!("save error: the spawned entity {id:#x} was never issued");
    }
}

/// Whether an entity exists: it resolves to loaded or not loaded.
pub fn exists(world: &World, id: u64) -> bool {
    let Some(s) = world.try_resource::<Streaming>() else {
        return false;
    };
    match s.resolve(id) {
        Resolved::Live(_) | Resolved::NotLoaded => true,
        Resolved::Gone => false,
        Resolved::Unknown => {
            report_unknown(id);
            false
        }
    }
}

/// A component of any persistent entity, by registered name: from the ECS if it is live,
/// otherwise its stored value or content's. `None` if the entity is absent or lacks it.
pub fn read(world: &World, id: u64, name: &str) -> Option<Value> {
    let s = world.try_resource::<Streaming>()?;
    match s.resolve(id) {
        Resolved::Live(e) => world
            .serialize_entity(e)
            .into_iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v),
        // An unloaded routine NPC's position is its derived one (ENG-SIM-025).
        Resolved::NotLoaded if name == "transform" => crate::npc::derived_transform(world, &s, id)
            .map(|t| mudwright_core::serial::Serial::to_value(&t))
            .or_else(|| s.stored_component(id, name)),
        Resolved::NotLoaded => s.stored_component(id, name),
        Resolved::Gone => None,
        Resolved::Unknown => {
            report_unknown(id);
            None
        }
    }
}

/// A component of any persistent entity, typed.
pub fn read_as<T: mudwright_core::serial::Serial>(world: &World, id: u64, name: &str) -> Option<T> {
    read(world, id, name).and_then(|v| T::from_value(&v))
}

/// Sets a component of any persistent entity, by registered name, from an effect: through
/// the phase's commands if it is live, otherwise in its stored state, so a pristine entity
/// becomes stored. On an absent entity, or a pristine one whose definition isn't in memory
/// (ENG-ENT-045), it does nothing and logs a warning. Returns whether it changed anything.
pub fn write(cx: &mut EffectCx<'_, '_>, id: u64, name: &str, value: Value) -> bool {
    let Some(mut s) = cx.world.try_resource_mut::<Streaming>() else {
        log::warn!("`{name}` of {id:#x} wasn't changed: no world is loaded");
        return false;
    };
    match s.resolve(id) {
        Resolved::Live(e) => {
            drop(s);
            cx.commands.insert_serialized(e, name, value);
            true
        }
        Resolved::NotLoaded => match s.set_stored_component(id, name, value) {
            Ok(()) => true,
            Err(e) => {
                log::warn!("`{name}` wasn't changed: {e}");
                false
            }
        },
        Resolved::Gone => {
            log::warn!("`{name}` wasn't changed: the entity {id:#x} is gone");
            false
        }
        Resolved::Unknown => {
            report_unknown(id);
            log::warn!("`{name}` wasn't changed: the entity {id:#x} is unknown");
            false
        }
    }
}

/// Removes a component of any persistent entity, by registered name, from an effect:
/// through the phase's commands if it is live, otherwise in its stored state. On an absent
/// entity it does nothing and logs a warning.
pub fn remove(cx: &mut EffectCx<'_, '_>, id: u64, name: &str) -> bool {
    let Some(mut s) = cx.world.try_resource_mut::<Streaming>() else {
        return false;
    };
    match s.resolve(id) {
        Resolved::Live(e) => {
            drop(s);
            cx.commands.remove_named(e, name);
            true
        }
        Resolved::NotLoaded => {
            s.remove_stored_component(id, name);
            true
        }
        Resolved::Gone => {
            log::warn!("`{name}` wasn't removed: the entity {id:#x} is gone");
            false
        }
        Resolved::Unknown => {
            report_unknown(id);
            log::warn!("`{name}` wasn't removed: the entity {id:#x} is unknown");
            false
        }
    }
}

/// Registers the query functions of entity access that ENG-ENT's content interface lists:
/// `exists(entity)`.
pub fn register_access_logic(
    logic: &mut mudwright_content::LogicRegistry,
    fns: &mut crate::effects::LogicFns,
) {
    use mudwright_content::Type;
    logic.query("exists", vec![Type::Entity], Type::Bool);
    fns.queries
        .push(std::rc::Rc::new(|world: &World, args: &[RunValue]| {
            RunValue::Bool(
                args.first()
                    .and_then(id_of)
                    .is_some_and(|id| exists(world, id)),
            )
        }));
}

#[cfg(test)]
mod tests;
