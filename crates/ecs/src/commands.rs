//! The command buffer: structural changes recorded while queries iterate, applied at the
//! flush in recording order (ENG-CORE, Command buffer).

use std::fmt;

use crate::hierarchy::{Transform, Via};
use crate::{Entity, World};

type Apply = Box<dyn FnOnce(&mut World)>;

enum Command {
    /// Turns an ID reserved at recording into a live entity.
    Spawn(Entity),
    Despawn(Entity),
    /// An insert or removal, which skips a despawned entity itself.
    Change(Apply),
}

/// The command buffer one phase's systems share. Only the engine creates and flushes one;
/// systems record into it through [`crate::Context::commands`].
#[derive(Default)]
pub struct CommandBuffer {
    commands: Vec<Command>,
}

impl fmt::Debug for CommandBuffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandBuffer")
            .field("len", &self.commands.len())
            .finish()
    }
}

impl CommandBuffer {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// The number of commands recorded and not yet flushed.
    pub fn len(&self) -> usize {
        self.commands.len()
    }

    /// Whether no command waits for the flush.
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Advances the world's epoch, then applies every command in recording order, leaving
    /// the buffer empty. A command on a despawned entity is skipped and logged at debug level.
    pub(crate) fn flush(&mut self, world: &mut World) {
        world.advance_epoch();
        for command in self.commands.drain(..) {
            match command {
                Command::Spawn(entity) => world.commit_reserved(entity),
                Command::Despawn(entity) => {
                    world.despawn(entity);
                }
                Command::Change(apply) => apply(world),
            }
        }
    }
}

impl Drop for CommandBuffer {
    fn drop(&mut self) {
        // A reserved ID whose spawn never reaches a world would leak its slot; the engine
        // flushes every buffer before dropping it (ENG-CORE, Command buffer).
        debug_assert!(
            self.commands.is_empty() || std::thread::panicking(),
            "command buffer dropped with {} unflushed commands",
            self.commands.len()
        );
    }
}

/// Records into a command buffer on behalf of the world it will be flushed into. It takes
/// the world shared, so it works while queries are live.
pub struct Commands<'c> {
    buffer: &'c mut CommandBuffer,
    world: &'c World,
}

impl<'c> Commands<'c> {
    pub(crate) fn new(buffer: &'c mut CommandBuffer, world: &'c World) -> Self {
        Self { buffer, world }
    }

    /// Records a spawn and returns the new entity's ID, reserved at once: later commands
    /// can target it, and the world reports it as missing until the flush (ENG-CORE-025).
    pub fn spawn(&mut self) -> Entity {
        let entity = self.world.reserve();
        self.buffer.commands.push(Command::Spawn(entity));
        entity
    }

    /// Records a despawn.
    pub fn despawn(&mut self, entity: Entity) {
        self.buffer.commands.push(Command::Despawn(entity));
    }

    /// Records an insert or replacement of the entity's `T`.
    ///
    /// # Panics
    ///
    /// At once, if `T` isn't registered (ENG-CORE-004), or is `Parent` or `Children`
    /// (ENG-CORE-036).
    pub fn insert<T: 'static>(&mut self, entity: Entity, value: T) {
        self.world.registry().expect::<T>();
        self.world.forbid_hierarchy::<T>("inserted");
        self.buffer
            .commands
            .push(Command::Change(Box::new(move |world: &mut World| {
                world.insert(entity, value);
            })));
    }

    /// Records a removal of the entity's `T`.
    ///
    /// # Panics
    ///
    /// At once, if `T` isn't registered, or is `Parent` or `Children`.
    pub fn remove<T: 'static>(&mut self, entity: Entity) {
        self.world.registry().expect::<T>();
        self.world.forbid_hierarchy::<T>("removed");
        self.buffer
            .commands
            .push(Command::Change(Box::new(move |world: &mut World| {
                world.remove::<T>(entity);
            })));
    }

    /// Records an attach or re-parent of `child` to `parent`. At the flush, one that would
    /// make `child` its own ancestor is skipped with a warning naming both (ENG-CORE-018).
    pub fn attach(&mut self, child: Entity, parent: Entity) {
        self.change(move |world| world.attach_via(child, parent, Via::Buffer));
    }

    /// Records a detach.
    pub fn detach(&mut self, entity: Entity) {
        self.change(move |world| world.detach(entity));
    }

    /// Records a teleport, checked at the flush: the entity must have a `Transform` by then.
    pub fn teleport(&mut self, entity: Entity, transform: Transform) {
        self.change(move |world| world.teleport(entity, transform));
    }

    /// Records a change that needs the whole world, applied at the flush in recording
    /// order, such as a world-layer operation on persistent entities.
    pub fn run(&mut self, apply: impl FnOnce(&mut World) + 'static) {
        self.change(apply);
    }

    /// Records setting a serializable component from its value, by registered name, as
    /// content and entity access do (ENG-ARCH-015). A name or value that doesn't fit is
    /// logged as a warning at the flush.
    pub fn insert_serialized(
        &mut self,
        entity: Entity,
        name: &str,
        value: mudwright_core::serial::Value,
    ) {
        let name = name.to_owned();
        self.change(move |world| {
            if let Err(e) = world.deserialize_component(entity, &name, &value) {
                log::warn!("{e}");
            }
        });
    }

    /// Records removing a serializable component by registered name.
    pub fn remove_named(&mut self, entity: Entity, name: &str) {
        let name = name.to_owned();
        self.change(move |world| world.remove_component_named(entity, &name));
    }

    fn change(&mut self, apply: impl FnOnce(&mut World) + 'static) {
        self.buffer.commands.push(Command::Change(Box::new(apply)));
    }
}

#[cfg(test)]
mod tests {
    use std::any::type_name;

    use log::Level;

    use crate::testutil::{self, panic_message};
    use crate::{Context, Entity, Phase, ScheduleBuilder, World};

    #[derive(Debug, PartialEq)]
    struct A(u32);
    #[derive(Debug, PartialEq)]
    struct B(u32);
    struct Unregistered;

    /// The entities a test system targets.
    struct Targets(Vec<Entity>);

    fn world() -> World {
        let mut w = World::new();
        w.register_transient::<A>("test_a");
        w.register_transient::<B>("test_b");
        w.end_startup();
        w
    }

    /// Runs `system` as the only system of the tick phase, flush included.
    fn run_once(w: &mut World, system: impl FnMut(&mut World, &mut Context<'_>) + 'static) {
        let mut b = ScheduleBuilder::new();
        b.add(Phase::Tick, "test_system", system);
        b.build(w).run_phase(w, Phase::Tick);
    }

    // req: ENG-CORE-015
    #[test]
    fn commands_apply_in_recording_order() {
        let mut w = world();
        let e = w.spawn();
        w.insert_resource(Targets(vec![e]));
        run_once(&mut w, |w, ctx| {
            let e = w.resource::<Targets>().0[0];
            let mut commands = ctx.commands(w);
            commands.insert(e, A(1));
            commands.remove::<A>(e);
            commands.insert(e, B(2));
            assert!(!w.has::<B>(e), "applied before the flush");
        });
        assert!(!w.has::<A>(e));
        assert_eq!(w.get::<B>(e).as_deref(), Some(&B(2)));
    }

    // req: ENG-CORE-016
    #[test]
    fn changes_to_a_despawned_entity_are_skipped() {
        testutil::start();
        let mut w = world();
        let victim = w.spawn();
        w.insert(victim, A(1));
        let bystander = w.spawn();
        w.insert(bystander, A(5));
        w.insert_resource(Targets(vec![victim]));
        let bystander_stamp = w.changed_at::<A>(bystander);

        let mut b = ScheduleBuilder::new();
        for name in ["killer_1", "killer_2"] {
            b.add(Phase::Tick, name, |w: &mut World, ctx: &mut Context<'_>| {
                let e = w.resource::<Targets>().0[0];
                // Record while a query is live, as a system that iterates does.
                let query = w.query::<&A>();
                let mut commands = ctx.commands(w);
                commands.despawn(e);
                commands.insert(e, B(9));
                drop(query);
            });
        }
        b.build(&mut w).run_phase(&mut w, Phase::Tick);

        assert!(!w.is_alive(victim));
        assert_eq!(w.entity_count(), 1);
        assert_eq!(w.get::<A>(bystander).as_deref(), Some(&A(5)));
        assert!(!w.has::<B>(bystander));
        assert_eq!(w.changed_at::<A>(bystander), bystander_stamp);

        testutil::start();
        assert_eq!(w.insert(victim, B(3)), None);
        assert!(!w.has::<B>(bystander));
        let lines = testutil::lines();
        assert!(
            lines
                .iter()
                .any(|(level, line)| *level == Level::Debug && line.contains("skipped")),
            "{lines:?}"
        );
    }

    // req: ENG-CORE-025
    #[test]
    fn a_buffered_spawn_is_targetable_and_missing_until_the_flush() {
        let mut w = world();
        w.insert_resource(Targets(Vec::new()));
        run_once(&mut w, |w, ctx| {
            let mut commands = ctx.commands(w);
            let e = commands.spawn();
            commands.insert(e, A(4));
            assert!(!w.is_alive(e));
            assert!(w.get::<A>(e).is_none());
            assert_eq!(w.entity_count(), 0);
            w.resource_mut::<Targets>().0.push(e);
        });
        let e = w.resource::<Targets>().0[0];
        assert!(w.is_alive(e));
        assert_eq!(w.entity_count(), 1);
        assert_eq!(w.get::<A>(e).as_deref(), Some(&A(4)));
        // A direct spawn after the reservation got a slot of its own.
        assert_ne!(w.spawn(), e);
    }

    // req: ENG-CORE-004
    #[test]
    fn recording_an_insert_of_an_unregistered_type_panics_naming_it() {
        let mut w = world();
        let e = w.spawn();
        let msg = panic_message(|| {
            run_once(&mut w, move |w, ctx| {
                ctx.commands(w).insert(e, Unregistered)
            });
        });
        assert!(msg.contains(type_name::<Unregistered>()), "{msg}");
    }
}
