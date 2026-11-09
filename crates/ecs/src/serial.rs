//! Serializable components and resources: registered under a stable name with their
//! serialization functions, which saves and snapshots use (ENG-CORE, Component registry;
//! ADR-0011).

use mudwright_core::serial::{FieldType, Serial, Value};

use crate::storage::Storage;
use crate::{Entity, World};

/// A serializable component's functions.
#[derive(Clone)]
pub(crate) struct SerialFns {
    pub(crate) field_type: FieldType,
    get: fn(&World, Entity) -> Option<Value>,
    set: fn(&mut World, Entity, &Value) -> bool,
    remove: fn(&mut World, Entity),
    default: fn() -> Value,
}

/// A serializable resource's functions.
#[derive(Clone)]
pub(crate) struct ResourceFns {
    field_type: FieldType,
    get: fn(&World) -> Option<Value>,
    set: fn(&mut World, &Value) -> bool,
}

fn get_component<T: Serial + 'static>(w: &World, e: Entity) -> Option<Value> {
    w.get::<T>(e).map(|c| c.to_value())
}

fn set_component<T: Serial + 'static>(w: &mut World, e: Entity, v: &Value) -> bool {
    match T::from_value(v) {
        Some(c) => {
            w.insert(e, c);
            true
        }
        None => false,
    }
}

fn remove_component<T: 'static>(w: &mut World, e: Entity) {
    w.remove::<T>(e);
}

fn get_resource<R: Serial + 'static>(w: &World) -> Option<Value> {
    w.try_resource::<R>().map(|r| r.to_value())
}

fn set_resource<R: Serial + 'static>(w: &mut World, v: &Value) -> bool {
    match R::from_value(v) {
        Some(r) => {
            w.insert_resource(r);
            true
        }
        None => false,
    }
}

impl World {
    /// Registers `T` as a serializable component under `name`, with its serialization
    /// functions, which [`Serial`] generates from its field types (ENG-CORE-005).
    ///
    /// # Panics
    ///
    /// As [`World::register_transient`] does.
    pub fn register_serial<T: Serial + 'static>(&mut self, name: &'static str) {
        self.registry.add::<T>(name);
        self.storages.push(Box::new(Storage::<T>::new(name)));
        self.serial.push(Some(SerialFns {
            field_type: T::field_type(),
            get: get_component::<T>,
            set: set_component::<T>,
            remove: remove_component::<T>,
            default: T::default_value,
        }));
    }

    /// Registers a resource that belongs to world state under `name`, and inserts it; saves
    /// refer to it by that name (ENG-CORE-002).
    ///
    /// # Panics
    ///
    /// For a name already registered.
    pub fn register_serial_resource<R: Serial + 'static>(&mut self, name: &'static str, value: R) {
        assert!(
            !self.serial_resources.contains_key(name),
            "world-state resource `{name}` registered twice"
        );
        self.serial_resources.insert(
            name,
            ResourceFns {
                field_type: R::field_type(),
                get: get_resource::<R>,
                set: set_resource::<R>,
            },
        );
        self.insert_resource(value);
    }

    /// Every serializable component's registered name and field type, in name order: what a
    /// save's schema table lists.
    pub fn serial_components(&self) -> Vec<(&'static str, FieldType)> {
        let mut out: Vec<(&'static str, FieldType)> = self
            .registry
            .components()
            .filter_map(|(id, info)| {
                self.serial
                    .get(id.0)
                    .and_then(Option::as_ref)
                    .map(|f| (info.name(), f.field_type.clone()))
            })
            .collect();
        out.sort_by_key(|(n, _)| *n);
        out
    }

    /// Every world-state resource's registered name and field type, in name order.
    pub fn serial_resources(&self) -> Vec<(&'static str, FieldType)> {
        self.serial_resources
            .iter()
            .map(|(n, f)| (*n, f.field_type.clone()))
            .collect()
    }

    /// An entity's serializable components under their registered names, in name order;
    /// transient components are left out (ENG-CORE-005).
    pub fn serialize_entity(&self, entity: Entity) -> Vec<(&'static str, Value)> {
        let mut out: Vec<(&'static str, Value)> = self
            .registry
            .components()
            .filter_map(|(id, info)| {
                let f = self.serial.get(id.0)?.as_ref()?;
                (f.get)(self, entity).map(|v| (info.name(), v))
            })
            .collect();
        out.sort_by_key(|(n, _)| *n);
        out
    }

    /// Sets an entity's component from its value, by registered name. Returns an error for a
    /// name that isn't a serializable component, or a value that doesn't fit its type.
    pub fn deserialize_component(
        &mut self,
        entity: Entity,
        name: &str,
        value: &Value,
    ) -> Result<(), String> {
        let id = self
            .registry
            .id_named(name)
            .ok_or_else(|| format!("no component is registered as `{name}`"))?;
        let f = self
            .serial
            .get(id.0)
            .and_then(Option::as_ref)
            .cloned()
            .ok_or_else(|| format!("the component `{name}` isn't serializable"))?;
        if (f.set)(self, entity, value) {
            Ok(())
        } else {
            Err(format!("the value of `{name}` doesn't fit its type"))
        }
    }

    /// The value of a serializable component type's default, by registered name, which
    /// fills fields a save lacks where content gives none (ENG-SAVE, Versioning and
    /// migration).
    pub fn serial_default(&self, name: &str) -> Option<Value> {
        let id = self.registry.id_named(name)?;
        self.serial.get(id.0)?.as_ref().map(|f| (f.default)())
    }

    /// Removes an entity's serializable component by registered name, as a save's list of
    /// lost components does (ENG-SAVE-031).
    pub fn remove_component_named(&mut self, entity: Entity, name: &str) {
        if let Some(id) = self.registry.id_named(name)
            && let Some(f) = self.serial.get(id.0).and_then(Option::as_ref).cloned()
        {
            (f.remove)(self, entity);
        }
    }

    /// Every world-state resource's value under its registered name, in name order.
    pub fn serialize_resources(&self) -> Vec<(&'static str, Value)> {
        self.serial_resources
            .iter()
            .filter_map(|(n, f)| (f.get)(self).map(|v| (*n, v)))
            .collect()
    }

    /// Sets a world-state resource from its value, by registered name.
    pub fn deserialize_resource(&mut self, name: &str, value: &Value) -> Result<(), String> {
        let f = self
            .serial_resources
            .get(name)
            .cloned()
            .ok_or_else(|| format!("no world-state resource is registered as `{name}`"))?;
        if (f.set)(self, value) {
            Ok(())
        } else {
            Err(format!("the value of `{name}` doesn't fit its type"))
        }
    }
}

#[cfg(test)]
mod tests;
