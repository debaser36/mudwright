//! The component registry: every component type under a stable name (ENG-CORE, Component
//! registry).

use std::any::{TypeId, type_name};
use std::collections::HashMap;

/// The position of a registered component type in the registry, and of its storage in the
/// world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ComponentId(pub(crate) usize);

/// What the registry knows about one component type.
#[derive(Debug, Clone)]
pub struct ComponentInfo {
    name: &'static str,
    type_name: &'static str,
}

impl ComponentInfo {
    /// The registered name.
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// The Rust type's name, for diagnostics.
    pub fn type_name(&self) -> &'static str {
        self.type_name
    }
}

/// Every registered component type, by registered name and by Rust type. Changes only during
/// startup.
#[derive(Debug, Default)]
pub struct Registry {
    components: Vec<ComponentInfo>,
    by_type: HashMap<TypeId, ComponentId>,
    by_name: HashMap<&'static str, ComponentId>,
    startup_ended: bool,
}

impl Registry {
    /// Adds `T` under `name`.
    ///
    /// # Panics
    ///
    /// After startup has ended (ENG-CORE-022), for a name already in use (ENG-CORE-021), and
    /// for a type already registered.
    pub(crate) fn add<T: 'static>(&mut self, name: &'static str) -> ComponentId {
        let ty = type_name::<T>();
        if self.startup_ended {
            panic!("component `{ty}` registered as `{name}` after startup has ended");
        }
        if let Some(&id) = self.by_name.get(name) {
            let other = self.components[id.0].type_name;
            panic!("component name `{name}` registered for both `{other}` and `{ty}`");
        }
        if let Some(&id) = self.by_type.get(&TypeId::of::<T>()) {
            let other = self.components[id.0].name;
            panic!("component `{ty}` registered under both `{other}` and `{name}`");
        }
        let id = ComponentId(self.components.len());
        self.components.push(ComponentInfo {
            name,
            type_name: ty,
        });
        self.by_type.insert(TypeId::of::<T>(), id);
        self.by_name.insert(name, id);
        id
    }

    pub(crate) fn end_startup(&mut self) {
        self.startup_ended = true;
    }

    /// Whether startup has ended, after which the registry never changes.
    pub fn startup_ended(&self) -> bool {
        self.startup_ended
    }

    /// The ID of `T`, if it is registered.
    pub fn id_of<T: 'static>(&self) -> Option<ComponentId> {
        self.by_type.get(&TypeId::of::<T>()).copied()
    }

    /// The ID of `T`.
    ///
    /// # Panics
    ///
    /// If `T` isn't registered (ENG-CORE-004).
    pub(crate) fn expect<T: 'static>(&self) -> ComponentId {
        match self.id_of::<T>() {
            Some(id) => id,
            None => panic!("component `{}` is not registered", type_name::<T>()),
        }
    }

    /// The ID registered under `name`.
    pub fn id_named(&self, name: &str) -> Option<ComponentId> {
        self.by_name.get(name).copied()
    }

    /// The component registered under `id`.
    pub fn info(&self, id: ComponentId) -> &ComponentInfo {
        &self.components[id.0]
    }

    /// Every registered component, in registration order.
    pub fn components(&self) -> impl Iterator<Item = (ComponentId, &ComponentInfo)> {
        self.components
            .iter()
            .enumerate()
            .map(|(i, c)| (ComponentId(i), c))
    }

    /// The registered name of `T`, or its Rust type name if it isn't registered.
    pub fn name_of<T: 'static>(&self) -> &'static str {
        self.id_of::<T>()
            .map_or_else(type_name::<T>, |id| self.components[id.0].name)
    }
}
