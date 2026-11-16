//! The world: entities, component storages, resources, and the change epoch (ENG-CORE, ECS).

use std::any::{Any, TypeId, type_name};
use std::cell::{self, Cell, RefCell};
use std::collections::{HashMap, HashSet};

use mudwright_core::HandleAllocator;

use crate::borrow::{Held, conflict};
use crate::commands::{CommandBuffer, Commands};
use crate::events::{ErasedQueue, EventQueue, Events};
use crate::hierarchy::{self, Children, Parent, Propagation, Transform};
use crate::query::{Query, QueryData};
use crate::registry::{ComponentId, Registry};
use crate::removal::{RemovalLog, Removals};
use crate::storage::{ErasedStorage, Mut, Ref, Storage};
use crate::{Entity, EntityKind};

/// Shared access to a resource.
pub type Res<'w, R> = cell::Ref<'w, R>;
/// Exclusive access to a resource.
pub type ResMut<'w, R> = cell::RefMut<'w, R>;

/// The ECS world. Structural changes take `&mut World`; queries and resource access take
/// `&World` and check their borrows at run time (ADR-0035). It is neither `Send` nor `Sync`
/// (ENG-ARCH-010).
pub struct World {
    entities: RefCell<HandleAllocator<EntityKind>>,
    /// IDs a command buffer reserved for a spawn not yet flushed: allocated, but missing
    /// from the world until the flush (ENG-CORE-025).
    reserved: RefCell<HashSet<Entity>>,
    pub(crate) registry: Registry,
    pub(crate) storages: Vec<Box<dyn ErasedStorage>>,
    resources: HashMap<TypeId, Box<dyn Any>>,
    epoch: u64,
    /// The epoch `Changed` terms of [`World::query`] compare against.
    since: u64,
    /// The removal log of each component type a system declared, by component ID.
    removal_logs: Vec<Option<RefCell<RemovalLog>>>,
    /// The event queue of each registered event type.
    events: HashMap<TypeId, Box<dyn ErasedQueue>>,
    /// The registered event names, with their Rust type names.
    event_names: HashMap<&'static str, &'static str>,
    /// The tick an event sent now counts as sent in; the post-tick upkeep advances it, so an
    /// event sent outside a tick counts as sent in the next one.
    tick: u64,
    /// How many times the world's contents were replaced (ENG-CORE, Change detection).
    replacements: u64,
    /// Transform propagation's change-detection state.
    pub(crate) propagation: Propagation,
    /// The serialization functions of each serializable component, by component ID.
    pub(crate) serial: Vec<Option<crate::serial::SerialFns>>,
    /// The serializable resources of world state, by registered name.
    pub(crate) serial_resources:
        std::collections::BTreeMap<&'static str, crate::serial::ResourceFns>,
    /// The render-extract system running now, if any: it may write transient components
    /// only (ENG-ARCH-044).
    pub(crate) extracting: Cell<Option<&'static str>>,
}

/// What a consumer that isn't a system remembers of the world it last saw, for
/// [`World::query_since`]. The default has seen nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Seen {
    epoch: u64,
    replacements: u64,
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

impl World {
    /// A world in startup, at change epoch 1, with no entities and the engine's hierarchy
    /// components registered (ENG-CORE, Component registry).
    pub fn new() -> Self {
        let mut world = Self {
            entities: RefCell::new(HandleAllocator::new()),
            reserved: RefCell::new(HashSet::new()),
            registry: Registry::default(),
            storages: Vec::new(),
            resources: HashMap::new(),
            epoch: 1,
            since: 0,
            removal_logs: Vec::new(),
            events: HashMap::new(),
            event_names: HashMap::new(),
            tick: 0,
            replacements: 0,
            propagation: Propagation::default(),
            serial: Vec::new(),
            serial_resources: std::collections::BTreeMap::new(),
            extracting: Cell::new(None),
        };
        world.propagation = hierarchy::register(&mut world);
        world
    }

    // --- registry ---

    /// Registers `T` as a transient component under `name`, and creates its storage. Saves
    /// and snapshots skip it, and content can't set it.
    ///
    /// # Panics
    ///
    /// As [`Registry`] registration does: after startup, or on a name or type registered
    /// twice.
    pub fn register_transient<T: 'static>(&mut self, name: &'static str) {
        self.registry.add::<T>(name);
        self.storages.push(Box::new(Storage::<T>::new(name)));
        self.serial.push(None);
    }

    /// Ends startup; from now on registering a type panics (ENG-CORE-022).
    pub fn end_startup(&mut self) {
        self.registry.end_startup();
    }

    /// Records changes through a command buffer and flushes it at once, for work outside
    /// the phases, such as a UI command applied while no tick runs.
    pub fn with_commands<R>(&mut self, f: impl FnOnce(&World, &mut Commands<'_>) -> R) -> R {
        let mut buffer = CommandBuffer::new();
        let out = {
            let mut commands = Commands::new(&mut buffer, self);
            f(self, &mut commands)
        };
        buffer.flush(self);
        out
    }

    /// The component registry.
    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// Panics if a render-extract system writes a serializable component: render-extract
    /// runs once per frame, so such a change would depend on the frame rate (ENG-ARCH-044).
    pub(crate) fn forbid_extract_write<T: 'static>(&self) {
        if let Some(system) = self.extracting.get() {
            let id = self.registry.expect::<T>();
            if self.serial.get(id.0).is_some_and(Option::is_some) {
                panic!(
                    "the render-extract system `{system}` writes the component `{}`, which isn't transient; render-extract changes no simulation state",
                    self.registry.info(id).name()
                );
            }
        }
    }

    pub(crate) fn storage<T: 'static>(&self) -> &Storage<T> {
        let id = self.registry.expect::<T>();
        downcast(self.storages[id.0].as_any())
    }

    pub(crate) fn storage_mut<T: 'static>(&mut self) -> &mut Storage<T> {
        let id = self.registry.expect::<T>();
        downcast_mut(self.storages[id.0].as_any_mut())
    }

    // --- change epoch ---

    /// The current change epoch (ENG-CORE, Change detection).
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Advances the change epoch by one and returns the new epoch.
    pub fn advance_epoch(&mut self) -> u64 {
        self.epoch += 1;
        self.epoch
    }

    /// The epoch at which the entity's `T` was last changed, if it has one.
    ///
    /// # Panics
    ///
    /// If `T` isn't registered.
    pub fn changed_at<T: 'static>(&self, entity: Entity) -> Option<u64> {
        self.storage::<T>().stamp(entity)
    }

    /// Sets the epoch that [`World::query`]'s `Changed` terms compare against: the running
    /// system's last-run epoch, 0 outside a system.
    pub(crate) fn set_since(&mut self, since: u64) {
        self.since = since;
    }

    // --- removal detection ---

    /// Adds a consumer of `id`'s removal log, creating the log; returns the consumer's index.
    pub(crate) fn add_removal_consumer(&mut self, id: ComponentId) -> usize {
        if self.removal_logs.len() <= id.0 {
            self.removal_logs.resize_with(id.0 + 1, || None);
        }
        self.removal_logs[id.0]
            .get_or_insert_with(Default::default)
            .get_mut()
            .add_consumer()
    }

    /// The consumer's unread removals of `id`, or an overflow; marks them read.
    pub(crate) fn read_removals(&self, id: ComponentId, consumer: usize) -> Removals {
        match self.removal_logs.get(id.0) {
            Some(Some(log)) => log.borrow_mut().read(consumer),
            _ => unreachable!("removal consumer of an unlogged component"),
        }
    }

    /// The number of entries `T`'s removal log keeps, 0 if no system declared `T`.
    pub fn removal_log_len<T: 'static>(&self) -> usize {
        let id = self.registry.expect::<T>();
        match self.removal_logs.get(id.0) {
            Some(Some(log)) => log.borrow().len(),
            _ => 0,
        }
    }

    fn log_removal(&mut self, id: usize, entity: Entity) {
        if let Some(Some(log)) = self.removal_logs.get_mut(id) {
            log.get_mut().push(entity);
        }
    }

    // --- entities ---

    /// Spawns an entity with no components.
    ///
    /// # Panics
    ///
    /// When every one of the 2³² entity slots is in use or retired.
    pub fn spawn(&mut self) -> Entity {
        self.entities.get_mut().allocate()
    }

    /// Reserves an entity ID for a spawn recorded in a command buffer. The ID refers to no
    /// entity until [`World::commit_reserved`] runs at the flush.
    pub(crate) fn reserve(&self) -> Entity {
        let entity = self.entities.borrow_mut().allocate();
        self.reserved.borrow_mut().insert(entity);
        entity
    }

    /// Turns a reserved ID into a live entity with no components.
    pub(crate) fn commit_reserved(&mut self, entity: Entity) {
        let was_reserved = self.reserved.get_mut().remove(&entity);
        debug_assert!(was_reserved, "{entity:?} was not reserved");
    }

    /// Whether the entity is alive: spawned and not despawned. A stale ID never is
    /// (ENG-ARCH-005), nor is an ID reserved by a command buffer before its flush.
    pub fn is_alive(&self, entity: Entity) -> bool {
        self.entities.borrow().is_live(entity) && !self.reserved.borrow().contains(&entity)
    }

    /// The number of live entities.
    pub fn entity_count(&self) -> usize {
        self.entities.borrow().live_count() - self.reserved.borrow().len()
    }

    /// Despawns the entity and all its descendants, removing all their components, and takes
    /// it out of its parent's `Children`; returns false for a despawned or stale ID, which is
    /// skipped and logged at debug level.
    pub fn despawn(&mut self, entity: Entity) -> bool {
        if !self.is_alive(entity) {
            log::debug!("despawn of {entity:?} skipped: the entity is despawned");
            return false;
        }
        self.unlink(entity);
        for e in self.subtree(entity) {
            for id in 0..self.storages.len() {
                if self.storages[id].remove_entity(e) {
                    self.log_removal(id, e);
                }
            }
            self.entities.get_mut().free(e);
        }
        true
    }

    /// Inserts or replaces the entity's `T`, stamped with the current epoch; returns the old
    /// value. On a despawned or stale ID it is skipped and logged at debug level. A first
    /// `Transform` brings `WorldTransform` and `PreviousTransform` and marks the entity
    /// (ENG-CORE, Hierarchy).
    ///
    /// # Panics
    ///
    /// If `T` isn't registered (ENG-CORE-004), or is `Parent` or `Children` (ENG-CORE-036).
    pub fn insert<T: 'static>(&mut self, entity: Entity, value: T) -> Option<T> {
        self.forbid_hierarchy::<T>("inserted");
        self.forbid_extract_write::<T>();
        let epoch = self.epoch;
        let alive = self.is_alive(entity);
        let storage = self.storage_mut::<T>();
        if !alive {
            log::debug!(
                "insert of `{}` on {entity:?} skipped: the entity is despawned",
                storage.name
            );
            return None;
        }
        let old = storage.insert(entity, value, epoch);
        if TypeId::of::<T>() == TypeId::of::<Transform>() {
            self.on_transform_inserted(entity, old.is_none());
        }
        old
    }

    /// Removes and returns the entity's `T`, if it has one. Removing `Transform` removes
    /// `WorldTransform` and `PreviousTransform` too.
    ///
    /// # Panics
    ///
    /// If `T` isn't registered, or is `Parent` or `Children` (ENG-CORE-036).
    pub fn remove<T: 'static>(&mut self, entity: Entity) -> Option<T> {
        self.forbid_hierarchy::<T>("removed");
        self.forbid_extract_write::<T>();
        let removed = self.remove_unchecked::<T>(entity);
        if removed.is_some() && TypeId::of::<T>() == TypeId::of::<Transform>() {
            self.on_transform_removed(entity);
        }
        removed
    }

    /// Panics if `T` is `Parent` or `Children`, which only the hierarchy operations change.
    pub(crate) fn forbid_hierarchy<T: 'static>(&self, action: &str) {
        let ty = TypeId::of::<T>();
        if ty == TypeId::of::<Parent>() || ty == TypeId::of::<Children>() {
            panic!(
                "`{}` {action} directly; only attach, detach, and despawn change it",
                self.registry.name_of::<T>()
            );
        }
    }

    /// Removes the entity's `T`, logging the removal, without the hierarchy's rules.
    pub(crate) fn remove_unchecked<T: 'static>(&mut self, entity: Entity) -> Option<T> {
        let alive = self.is_alive(entity);
        let storage = self.storage_mut::<T>();
        if !alive {
            log::debug!(
                "removal of `{}` from {entity:?} skipped: the entity is despawned",
                storage.name
            );
            return None;
        }
        let removed = storage.remove(entity);
        if removed.is_some() {
            let id = self.registry.expect::<T>();
            self.log_removal(id.0, entity);
        }
        removed
    }

    /// Whether the entity has a `T`.
    ///
    /// # Panics
    ///
    /// If `T` isn't registered.
    pub fn has<T: 'static>(&self, entity: Entity) -> bool {
        self.storage::<T>().contains(entity)
    }

    // --- events ---

    /// Registers the event type `E` under `name` and creates its queue.
    ///
    /// # Panics
    ///
    /// After startup has ended, for a name already in use, and for a type already registered.
    pub fn register_event<E: 'static>(&mut self, name: &'static str) {
        let ty = type_name::<E>();
        if self.registry.startup_ended() {
            panic!("event `{ty}` registered as `{name}` after startup has ended");
        }
        if let Some(other) = self.event_names.get(name) {
            panic!("event name `{name}` registered for both `{other}` and `{ty}`");
        }
        if let Some(queue) = self.events.get(&TypeId::of::<E>()) {
            let other = event_queue::<E>(queue.as_ref()).borrow().name();
            panic!("event `{ty}` registered under both `{other}` and `{name}`");
        }
        self.event_names.insert(name, ty);
        self.events.insert(
            TypeId::of::<E>(),
            Box::new(RefCell::new(EventQueue::<E>::new(name))),
        );
    }

    fn queue<E: 'static>(&self) -> &RefCell<EventQueue<E>> {
        match self.events.get(&TypeId::of::<E>()) {
            Some(queue) => event_queue(queue.as_ref()),
            None => panic!("event `{}` is not registered", type_name::<E>()),
        }
    }

    /// Sends an event, from a system or from code outside one (ENG-CORE, Events).
    ///
    /// # Panics
    ///
    /// If `E` isn't registered (ENG-CORE-058), or while a read of `E` is live.
    pub fn send_event<E: 'static>(&self, event: E) {
        let queue = self.queue::<E>();
        let Ok(mut queue) = queue.try_borrow_mut() else {
            panic!(
                "borrow conflict: event `{}` sent while a read of it is live",
                type_name::<E>()
            );
        };
        queue.push(self.tick, event);
    }

    /// The unread events of `E` for a reader at `cursor` (`None` for a new reader), with the
    /// reader's new cursor.
    pub(crate) fn read_events<E: 'static>(&self, cursor: Option<u64>) -> (Events<'_, E>, u64) {
        let Ok(queue) = self.queue::<E>().try_borrow() else {
            unreachable!("event queues are borrowed mutably only while sending");
        };
        Events::read(queue, cursor)
    }

    /// The current tick: the one an event sent, or an effect applied, now belongs to. The
    /// post-tick upkeep advances it, so from the start of a tick's pre-tick phase to the end
    /// of its post-tick phase it stays the same, and outside a tick it is the next one.
    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// The number of events of `E` in its queue.
    ///
    /// # Panics
    ///
    /// If `E` isn't registered.
    pub fn queued_events<E: 'static>(&self) -> usize {
        ErasedQueue::len(self.queue::<E>())
    }

    /// The number of events in every queue together.
    pub fn queued_events_total(&self) -> usize {
        self.events.values().map(|q| q.len()).sum()
    }

    /// The event queue upkeep, after the last post-tick system and its flush: drops the
    /// events sent before the current tick, then advances the tick (ENG-CORE-009).
    pub(crate) fn event_upkeep(&mut self) {
        for queue in self.events.values() {
            queue.upkeep(self.tick);
        }
        self.tick += 1;
    }

    // --- world replacement ---

    /// How many times the world's contents were replaced.
    pub fn replacements(&self) -> u64 {
        self.replacements
    }

    /// What a consumer that isn't a system saves after it has seen the world: the epoch and
    /// the replacement count (ENG-CORE, Change detection).
    pub fn seen(&self) -> Seen {
        Seen {
            epoch: self.epoch,
            replacements: self.replacements,
        }
    }

    /// Replaces the world's contents: despawns every entity, empties every event queue,
    /// makes every removal log report an overflow, and counts the replacement, so every
    /// consumer of change and removal detection then sees the world as on its first run. The
    /// entity allocator then reuses slots in ascending order (ENG-CORE, Change detection).
    ///
    /// World-state resources are replaced here once the registry registers them.
    ///
    /// # Panics
    ///
    /// While a command buffer holds an unflushed spawn.
    pub fn replace(&mut self) {
        assert!(
            self.reserved.get_mut().is_empty(),
            "world replaced with buffered spawns unflushed"
        );
        for storage in &mut self.storages {
            storage.clear();
        }
        self.entities.get_mut().free_all();
        for queue in self.events.values() {
            queue.clear();
        }
        for log in self.removal_logs.iter_mut().flatten() {
            log.get_mut().overflow_all();
        }
        self.replacements += 1;
        self.propagation.seen = 0;
    }

    // --- queries ---

    /// A query over every entity its terms select, such as `(Entity, &mut A, With<B>)`
    /// (ENG-CORE, Queries and borrowing). Its borrows last until it is dropped. Its `Changed`
    /// terms compare against the running system's last-run epoch, 0 outside a system.
    ///
    /// # Panics
    ///
    /// On a borrow conflict (ENG-CORE-003), an unregistered type, or without a required
    /// component term.
    pub fn query<Q: QueryData>(&self) -> Query<'_, Q> {
        Query::new(self, self.since)
    }

    /// A query whose `Changed` terms compare against the epoch a consumer that isn't a system
    /// saved with [`World::seen`]; after a world replacement since then, against 0, so the
    /// consumer sees the new world as on its first run (ENG-CORE, Change detection).
    ///
    /// # Panics
    ///
    /// As [`World::query`].
    pub fn query_since<Q: QueryData>(&self, seen: Seen) -> Query<'_, Q> {
        let since = if seen.replacements == self.replacements {
            seen.epoch
        } else {
            0
        };
        Query::new(self, since)
    }

    /// The entity's `T`, or nothing if the entity is missing, stale, or lacks it. Borrows
    /// `T`'s storage until the result is dropped.
    ///
    /// # Panics
    ///
    /// On a borrow conflict, or if `T` isn't registered.
    pub fn get<T: 'static>(&self, entity: Entity) -> Option<Ref<'_, T>> {
        let storage = self.storage::<T>();
        let guard = storage.flag.shared().unwrap_or_else(|held| {
            conflict(&format!("&{}", storage.name), &held.term(storage.name))
        });
        storage.read(entity, Some(guard))
    }

    /// Mutable access to the entity's `T`; writes through it stamp the current epoch.
    /// Borrows `T`'s storage exclusively until the result is dropped.
    ///
    /// # Panics
    ///
    /// On a borrow conflict, or if `T` isn't registered.
    pub fn get_mut<T: 'static>(&self, entity: Entity) -> Option<Mut<'_, T>> {
        self.forbid_extract_write::<T>();
        let storage = self.storage::<T>();
        let guard = storage.flag.exclusive().unwrap_or_else(|held| {
            conflict(&format!("&mut {}", storage.name), &held.term(storage.name))
        });
        storage.write(entity, self.epoch, Some(guard))
    }

    // --- resources ---

    /// Inserts a resource, replacing and returning a value of the same type the world held.
    pub fn insert_resource<R: 'static>(&mut self, value: R) -> Option<R> {
        let old = self
            .resources
            .insert(TypeId::of::<R>(), Box::new(RefCell::new(value)))?;
        Some(downcast_box::<RefCell<R>>(old).into_inner())
    }

    /// Removes and returns the resource, if the world holds it.
    pub fn remove_resource<R: 'static>(&mut self) -> Option<R> {
        let old = self.resources.remove(&TypeId::of::<R>())?;
        Some(downcast_box::<RefCell<R>>(old).into_inner())
    }

    /// Whether the world holds a resource of type `R`.
    pub fn contains_resource<R: 'static>(&self) -> bool {
        self.resources.contains_key(&TypeId::of::<R>())
    }

    fn resource_cell<R: 'static>(&self) -> Option<&RefCell<R>> {
        self.resources
            .get(&TypeId::of::<R>())
            .map(|r| downcast::<RefCell<R>>(r.as_ref()))
    }

    /// Shared access to the resource.
    ///
    /// # Panics
    ///
    /// If the world doesn't hold it (ENG-CORE-045), or on a borrow conflict (ENG-CORE-003).
    pub fn resource<R: 'static>(&self) -> Res<'_, R> {
        self.try_resource()
            .unwrap_or_else(|| panic!("resource `{}` is not in the world", type_name::<R>()))
    }

    /// Exclusive access to the resource.
    ///
    /// # Panics
    ///
    /// If the world doesn't hold it, or on a borrow conflict.
    pub fn resource_mut<R: 'static>(&self) -> ResMut<'_, R> {
        self.try_resource_mut()
            .unwrap_or_else(|| panic!("resource `{}` is not in the world", type_name::<R>()))
    }

    /// Shared access to the resource, or nothing if the world doesn't hold it.
    ///
    /// # Panics
    ///
    /// On a borrow conflict.
    pub fn try_resource<R: 'static>(&self) -> Option<Res<'_, R>> {
        let cell = self.resource_cell::<R>()?;
        match cell.try_borrow() {
            Ok(r) => Some(r),
            Err(_) => resource_conflict::<R>(Held::Shared, Held::Exclusive),
        }
    }

    /// Exclusive access to the resource, or nothing if the world doesn't hold it.
    ///
    /// # Panics
    ///
    /// On a borrow conflict.
    pub fn try_resource_mut<R: 'static>(&self) -> Option<ResMut<'_, R>> {
        let cell = self.resource_cell::<R>()?;
        match cell.try_borrow_mut() {
            Ok(r) => Some(r),
            Err(_) => {
                let held = if cell.try_borrow().is_ok() {
                    Held::Shared
                } else {
                    Held::Exclusive
                };
                resource_conflict::<R>(Held::Exclusive, held)
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn force_max_generation(&mut self, entity: Entity) -> Option<Entity> {
        self.entities.get_mut().force_max_generation(entity)
    }
}

fn resource_conflict<R: 'static>(requested: Held, held: Held) -> ! {
    let name = type_name::<R>();
    conflict(&requested.term(name), &held.term(name))
}

// The registry, the resource map, and the event map key each box by its own type's `TypeId`,
// so these downcasts can't fail.
fn event_queue<E: 'static>(queue: &dyn ErasedQueue) -> &RefCell<EventQueue<E>> {
    downcast(queue.as_any())
}

fn downcast<T: 'static>(any: &dyn Any) -> &T {
    match any.downcast_ref() {
        Some(t) => t,
        None => unreachable!("`{}` stored under another type", type_name::<T>()),
    }
}

fn downcast_mut<T: 'static>(any: &mut dyn Any) -> &mut T {
    match any.downcast_mut() {
        Some(t) => t,
        None => unreachable!("`{}` stored under another type", type_name::<T>()),
    }
}

fn downcast_box<T: 'static>(any: Box<dyn Any>) -> T {
    match any.downcast() {
        Ok(t) => *t,
        Err(_) => unreachable!("`{}` stored under another type", type_name::<T>()),
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use super::*;
    use crate::{With, Without};

    #[derive(Debug, PartialEq)]
    struct A(u32);
    #[derive(Debug, PartialEq)]
    struct B;
    #[derive(Debug, PartialEq)]
    struct C;
    struct Unregistered;
    #[derive(Debug, PartialEq)]
    struct Score(u32);

    fn world() -> World {
        let mut w = World::new();
        w.register_transient::<A>("test_a");
        w.register_transient::<B>("test_b");
        w.register_transient::<C>("test_c");
        w.end_startup();
        w
    }

    /// The panic message of `f`, which must panic.
    fn panic_message(f: impl FnOnce()) -> String {
        let err = catch_unwind(AssertUnwindSafe(f)).expect_err("expected a panic");
        err.downcast_ref::<String>()
            .cloned()
            .or_else(|| err.downcast_ref::<&str>().map(|s| (*s).to_owned()))
            .unwrap_or_default()
    }

    // req: ENG-ARCH-005
    #[test]
    fn a_stale_id_never_resolves_to_the_slots_new_entity() {
        let mut w = world();
        let old = w.spawn();
        w.insert(old, A(1));
        assert!(w.despawn(old));
        let mut spawned = Vec::new();
        loop {
            let e = w.spawn();
            w.insert(e, A(2));
            spawned.push(e);
            if e.index() == old.index() {
                break;
            }
        }
        assert!(!w.is_alive(old));
        assert!(w.get::<A>(old).is_none());
        assert!(w.get_mut::<A>(old).is_none());
        assert!(!w.has::<A>(old));
        assert_eq!(w.insert(old, A(3)), None);
        assert_eq!(w.remove::<A>(old), None);
        assert!(!w.despawn(old));
        // The new occupant is untouched by everything done through the old ID.
        let new = *spawned.last().unwrap();
        assert_eq!(*w.get::<A>(new).unwrap(), A(2));
        assert_eq!(w.query::<(Entity, &A)>().count(), spawned.len());
    }

    // req: ENG-ARCH-005
    #[test]
    fn a_slot_at_maximum_generation_is_retired_after_despawn() {
        let mut w = world();
        let e = w.spawn();
        let e = w.force_max_generation(e).unwrap();
        assert!(w.despawn(e));
        let slots = w.entities.borrow().slot_count();
        for _ in 0..4 {
            assert_ne!(w.spawn().index(), e.index());
        }
        assert_eq!(w.entities.borrow().slot_count(), slots + 4);
        assert!(!w.is_alive(e));
    }

    // req: ENG-CORE-003
    #[test]
    fn a_mutable_query_while_a_shared_one_is_live_panics() {
        let mut w = world();
        let e = w.spawn();
        w.insert(e, A(1));
        let msg = panic_message(|| {
            let _shared = w.query::<&A>();
            let _ = w.query::<&mut A>();
        });
        assert!(msg.contains("`&mut test_a`"), "{msg}");
        assert!(msg.contains("`&test_a`"), "{msg}");
    }

    // req: ENG-CORE-003
    #[test]
    fn the_same_type_twice_mutably_in_one_query_panics() {
        let w = world();
        let msg = panic_message(|| {
            let _ = w.query::<(&mut A, &mut A)>();
        });
        assert!(
            msg.contains("`&mut test_a` requested while `&mut test_a`"),
            "{msg}"
        );
        // The guard of the first term is released by the unwind.
        assert_eq!(w.query::<&mut A>().count(), 0);
    }

    // req: ENG-CORE-003
    #[test]
    fn a_mutable_resource_access_while_a_shared_one_is_live_panics() {
        let mut w = world();
        w.insert_resource(Score(1));
        let msg = panic_message(|| {
            let _shared = w.resource::<Score>();
            let _ = w.resource_mut::<Score>();
        });
        let name = type_name::<Score>();
        assert!(msg.contains(&format!("`&mut {name}`")), "{msg}");
        assert!(msg.contains(&format!("`&{name}`")), "{msg}");
    }

    // req: ENG-CORE-003
    #[test]
    fn shared_borrows_of_one_type_coexist() {
        let mut w = world();
        let e = w.spawn();
        w.insert(e, A(7));
        w.insert_resource(Score(3));
        let queries: Vec<_> = (0..8).map(|_| w.query::<&A>()).collect();
        let get = w.get::<A>(e).unwrap();
        let both = w.query::<(&A, &A)>().count();
        let resources: Vec<_> = (0..8).map(|_| w.resource::<Score>()).collect();
        assert_eq!(both, 1);
        assert_eq!(*get, A(7));
        assert_eq!(queries.len() + resources.len(), 16);
    }

    // req: ENG-CORE-004
    #[test]
    fn inserting_an_unregistered_component_panics_naming_it() {
        let mut w = world();
        let e = w.spawn();
        let msg = panic_message(|| {
            w.insert(e, Unregistered);
        });
        assert!(msg.contains(type_name::<Unregistered>()), "{msg}");
    }

    // req: ENG-CORE-021
    #[test]
    fn two_types_under_one_name_panic_naming_both() {
        let mut w = World::new();
        w.register_transient::<A>("shared_name");
        let msg = panic_message(|| w.register_transient::<B>("shared_name"));
        assert!(msg.contains("shared_name"), "{msg}");
        assert!(msg.contains(type_name::<A>()), "{msg}");
        assert!(msg.contains(type_name::<B>()), "{msg}");
    }

    #[test]
    fn one_type_under_two_names_panics_naming_both() {
        let mut w = World::new();
        w.register_transient::<A>("first");
        let msg = panic_message(|| w.register_transient::<A>("second"));
        assert!(msg.contains("`first`") && msg.contains("`second`"), "{msg}");
    }

    // req: ENG-CORE-022
    #[test]
    fn registering_after_startup_panics_naming_the_type() {
        let mut w = world();
        let msg = panic_message(|| w.register_transient::<Unregistered>("late"));
        assert!(msg.contains(type_name::<Unregistered>()), "{msg}");
        assert!(msg.contains("after startup"), "{msg}");
    }

    // req: ENG-CORE-045
    #[test]
    fn a_missing_resource_panics_and_its_checked_access_returns_nothing() {
        let w = world();
        let msg = panic_message(|| {
            let _ = w.resource::<Score>();
        });
        assert!(msg.contains(type_name::<Score>()), "{msg}");
        let msg = panic_message(|| {
            let _ = w.resource_mut::<Score>();
        });
        assert!(msg.contains(type_name::<Score>()), "{msg}");
        assert!(w.try_resource::<Score>().is_none());
        assert!(w.try_resource_mut::<Score>().is_none());
    }

    #[test]
    fn a_resource_is_replaced_and_removed() {
        let mut w = world();
        assert_eq!(w.insert_resource(Score(1)), None);
        assert_eq!(w.insert_resource(Score(2)), Some(Score(1)));
        w.resource_mut::<Score>().0 += 1;
        assert_eq!(*w.resource::<Score>(), Score(3));
        assert_eq!(w.remove_resource::<Score>(), Some(Score(3)));
        assert!(!w.contains_resource::<Score>());
    }

    fn hundred() -> (World, Vec<Entity>) {
        let mut w = world();
        let es: Vec<Entity> = (0..100).map(|_| w.spawn()).collect();
        for (i, &e) in es.iter().enumerate() {
            w.insert(e, A(i as u32));
            if i % 2 == 0 {
                w.insert(e, B);
            }
            if i % 3 == 0 {
                w.insert(e, C);
            }
        }
        (w, es)
    }

    // req: ENG-CORE-061
    #[test]
    fn a_query_returns_exactly_the_entities_its_terms_select() {
        let (w, es) = hundred();
        let got: Vec<(Entity, u32)> = w
            .query::<(Entity, &A, With<B>, Without<C>)>()
            .map(|(e, a, (), ())| (e, a.0))
            .collect();
        let want: Vec<(Entity, u32)> = (0..100u32)
            .filter(|i| i % 2 == 0 && i % 3 != 0)
            .map(|i| (es[i as usize], i))
            .collect();
        assert_eq!(got, want);

        let all: Vec<(u32, bool)> = w
            .query::<(&A, Option<&C>)>()
            .map(|(a, c)| (a.0, c.is_some()))
            .collect();
        assert_eq!(all.len(), 100);
        assert!(all.iter().all(|&(i, c)| c == (i % 3 == 0)));
    }

    // req: ENG-CORE-061
    #[test]
    fn get_through_a_stale_id_returns_nothing_and_get_mut_stamps_only_its_entity() {
        let (mut w, es) = hundred();
        let stale = es[10];
        w.despawn(stale);
        let reused = w.spawn();
        w.insert(reused, A(999));
        assert!(w.get::<A>(stale).is_none());

        let before = w.epoch();
        let now = w.advance_epoch();
        w.get_mut::<A>(es[42]).unwrap().0 = 4242;
        assert_eq!(*w.get::<A>(es[42]).unwrap(), A(4242));
        for &e in es.iter().filter(|&&e| e != stale) {
            let want = if e == es[42] { now } else { before };
            assert_eq!(w.changed_at::<A>(e), Some(want), "{e:?}");
        }
        // Read-only access through the wrapper doesn't stamp.
        w.advance_epoch();
        assert_eq!(w.get_mut::<A>(es[43]).unwrap().0, 43);
        assert_eq!(w.changed_at::<A>(es[43]), Some(before));
    }

    #[test]
    fn mutable_query_items_write_through() {
        let (w, _) = hundred();
        for (mut a, ()) in w.query::<(&mut A, With<B>)>() {
            a.0 += 1000;
        }
        let total = w.query::<&A>().filter(|a| a.0 >= 1000).count();
        assert_eq!(total, 50);
    }

    #[test]
    fn a_query_without_a_required_component_term_panics_naming_its_terms() {
        let w = world();
        let msg = panic_message(|| {
            let _ = w.query::<(Entity, Option<&A>, With<B>)>();
        });
        assert!(
            msg.contains("(Entity, Option<&test_a>, With<test_b>)"),
            "{msg}"
        );
    }

    #[test]
    fn despawn_removes_every_component() {
        let (mut w, es) = hundred();
        w.despawn(es[0]);
        assert_eq!(w.query::<&A>().count(), 99);
        assert_eq!(w.query::<&B>().count(), 49);
        assert_eq!(w.query::<&C>().count(), 33);
        assert_eq!(w.entity_count(), 99);
    }
}
