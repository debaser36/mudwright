//! Systems, phases, and the fixed per-phase system lists (ENG-CORE, Systems and phases).

use std::any::{TypeId, type_name};
use std::collections::HashMap;
use std::fmt::{self, Write as _};
use std::time::{Duration, Instant};

use mudwright_core::BudgetRow;

use crate::World;
use crate::commands::{CommandBuffer, Commands};
use crate::events::Events;
use crate::registry::{ComponentId, Registry};
use crate::removal::Removals;

/// The name of the engine's transform propagation system, the last engine system of the
/// post-tick phase. Systems can be inserted after it, not before it (ENG-CORE-048).
pub const TRANSFORM_PROPAGATION: &str = "transform_propagation";

/// The name of transform propagation's second pass, the first system of the render-extract
/// phase. Systems can be inserted after it, not before it (ENG-CORE-048).
pub const TRANSFORM_PROPAGATION_LATE: &str = "transform_propagation_late";

/// The systems that no system can be inserted before.
const NOTHING_BEFORE: [&str; 2] = [TRANSFORM_PROPAGATION, TRANSFORM_PROPAGATION_LATE];

/// One of the four phases of ENG-ARCH (Data model).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Phase {
    /// Runs once per tick, before the tick phase.
    PreTick,
    /// Runs once per tick: gameplay, AI, physics, animation, and content logic.
    Tick,
    /// Runs once per tick, after the tick phase.
    PostTick,
    /// Runs once per frame.
    RenderExtract,
}

impl Phase {
    /// Every phase, in the order a frame runs them.
    pub const ALL: [Self; 4] = [
        Self::PreTick,
        Self::Tick,
        Self::PostTick,
        Self::RenderExtract,
    ];

    /// Whether the phase runs once per tick rather than once per frame.
    pub fn is_per_tick(self) -> bool {
        self != Self::RenderExtract
    }

    /// The budget rows the phase's systems can count toward (ENG-CORE-037).
    pub fn rows(self) -> &'static [BudgetRow] {
        if self.is_per_tick() {
            &BudgetRow::PER_TICK
        } else {
            &BudgetRow::RENDER_EXTRACT
        }
    }

    /// The row of a system in this phase that names none.
    pub fn default_row(self) -> BudgetRow {
        if self.is_per_tick() {
            BudgetRow::OtherGameplay
        } else {
            BudgetRow::Render
        }
    }

    fn index(self) -> usize {
        match self {
            Self::PreTick => 0,
            Self::Tick => 1,
            Self::PostTick => 2,
            Self::RenderExtract => 3,
        }
    }
}

impl fmt::Display for Phase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::PreTick => "pre-tick",
            Self::Tick => "tick",
            Self::PostTick => "post-tick",
            Self::RenderExtract => "render-extract",
        })
    }
}

/// What a system receives besides the world: its phase's command buffer, the epoch of its
/// last run, and its removal cursors (ENG-CORE, Systems and phases).
pub struct Context<'a> {
    commands: &'a mut CommandBuffer,
    removals: &'a [RemovalReader],
    readers: &'a mut HashMap<TypeId, u64>,
    system: &'static str,
    phase: Phase,
    last_run: u64,
}

impl Context<'_> {
    /// Records structural changes into the phase's command buffer, flushed at the end of the
    /// phase. Takes the world shared, so it works while queries are live.
    pub fn commands<'c>(&'c mut self, world: &'c World) -> Commands<'c> {
        Commands::new(self.commands, world)
    }

    /// The entities whose `T` was removed, directly or by despawning, since this system's
    /// last removal query of `T`, or an overflow (ENG-CORE, Removal detection).
    ///
    /// # Panics
    ///
    /// If the system didn't declare `T` with [`SystemConfig::reads_removals`]
    /// (ENG-CORE-039).
    pub fn removed<T: 'static>(&self, world: &World) -> Removals {
        let Some(reader) = self
            .removals
            .iter()
            .find(|r| r.type_id == TypeId::of::<T>())
        else {
            panic!(
                "system `{}` queries removals of `{}`, which it didn't declare",
                self.system,
                world.registry().name_of::<T>()
            );
        };
        world.read_removals(reader.component, reader.consumer)
    }

    /// The events of `E` this system hasn't read yet, oldest first. The system's reader of
    /// `E` is created on its first call and starts at the oldest event in the queue
    /// (ENG-CORE, Events).
    ///
    /// # Panics
    ///
    /// If `E` isn't registered, or when a system in a per-frame phase creates a reader
    /// (ENG-CORE-028).
    pub fn read_events<'w, E: 'static>(&mut self, world: &'w World) -> Events<'w, E> {
        let cursor = self.readers.get(&TypeId::of::<E>()).copied();
        if cursor.is_none() && !self.phase.is_per_tick() {
            panic!(
                "system `{}` in the {} phase creates a reader of event `{}`; only per-tick \
                 systems read events",
                self.system,
                self.phase,
                type_name::<E>()
            );
        }
        let (events, next) = world.read_events::<E>(cursor);
        self.readers.insert(TypeId::of::<E>(), next);
        events
    }

    /// The running system's registered name.
    pub fn system(&self) -> &'static str {
        self.system
    }

    /// The running system's phase.
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// The world's epoch during the system's previous run, 0 before its first
    /// (ENG-CORE, Change detection).
    pub fn last_run(&self) -> u64 {
        self.last_run
    }
}

type SystemFn = Box<dyn FnMut(&mut World, &mut Context<'_>)>;

/// A component type a system declared it reads removals of.
struct Declared {
    type_id: TypeId,
    resolve: fn(&Registry) -> ComponentId,
}

/// A system's cursor into one removal log.
struct RemovalReader {
    type_id: TypeId,
    component: ComponentId,
    consumer: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Anchor {
    End,
    Before(&'static str),
    After(&'static str),
}

struct Registration {
    name: &'static str,
    /// The registering function's type name, which tells two registrations apart.
    origin: &'static str,
    phase: Phase,
    anchor: Anchor,
    row: Option<BudgetRow>,
    /// The component types whose removals the system reads.
    removals: Vec<Declared>,
    run: SystemFn,
}

impl Registration {
    fn describe(&self) -> String {
        format!("`{}` ({}, {} phase)", self.name, self.origin, self.phase)
    }
}

/// Collects the systems registered during startup. [`ScheduleBuilder::build`] fixes the
/// order when startup ends; the engine registers its systems first.
#[derive(Default)]
pub struct ScheduleBuilder {
    registrations: Vec<Registration>,
    hooks: Vec<PhaseHook>,
    start_hooks: Vec<StartHook>,
}

/// Where in a phase a hook runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhaseEdge {
    /// Before the phase's first system.
    Start,
    /// After its last system, before its command buffer is flushed.
    End,
}

/// A hook the world layer runs at the edges of every phase, such as applying the effects
/// queued in the phase (ENG-ARCH, Logic in content). It records into the phase's command
/// buffer, after what the systems recorded.
pub type PhaseHook = Box<dyn FnMut(&World, &mut Commands<'_>, Phase, PhaseEdge)>;

/// A hook the world layer runs at the start of every phase with the world itself: after the
/// phase hooks' start edge, whose commands are flushed first, and before the phase's first
/// system, such as applying the UI commands after the deferred effects (ENG-LOOP, Pre-tick
/// queue).
pub type StartHook = Box<dyn FnMut(&mut World, Phase)>;

/// Sets where a just-registered system goes and which budget row it counts toward.
pub struct SystemConfig<'b>(&'b mut Registration);

impl SystemConfig<'_> {
    /// Inserts the system directly before the named system of its phase.
    pub fn before(self, name: &'static str) -> Self {
        self.0.anchor = Anchor::Before(name);
        self
    }

    /// Inserts the system after the named system of its phase, after the systems already
    /// inserted after it.
    pub fn after(self, name: &'static str) -> Self {
        self.0.anchor = Anchor::After(name);
        self
    }

    /// Declares that the system reads removals of `T` (ENG-CORE, Removal detection).
    pub fn reads_removals<T: 'static>(self) -> Self {
        let type_id = TypeId::of::<T>();
        if !self.0.removals.iter().any(|d| d.type_id == type_id) {
            self.0.removals.push(Declared {
                type_id,
                resolve: Registry::expect::<T>,
            });
        }
        self
    }

    /// Counts the system toward a budget row; without one it counts toward its phase's
    /// [`Phase::default_row`].
    pub fn counts_toward(self, row: BudgetRow) -> Self {
        self.0.row = Some(row);
        self
    }
}

impl ScheduleBuilder {
    /// A builder with no systems.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a hook that runs at the start and end of every phase, in the order added.
    pub fn add_phase_hook(&mut self, hook: PhaseHook) {
        self.hooks.push(hook);
    }

    /// Adds a hook that runs at the start of every phase with the world, in the order added.
    pub fn add_start_hook(&mut self, hook: StartHook) {
        self.start_hooks.push(hook);
    }

    /// Registers a system at the end of `phase` under `name`; the returned config can
    /// insert it before or after a named system instead.
    ///
    /// # Panics
    ///
    /// If a system is already registered under `name`, naming both registrations
    /// (ENG-CORE-024).
    pub fn add<F>(&mut self, phase: Phase, name: &'static str, system: F) -> SystemConfig<'_>
    where
        F: FnMut(&mut World, &mut Context<'_>) + 'static,
    {
        let registration = Registration {
            name,
            origin: type_name::<F>(),
            phase,
            anchor: Anchor::End,
            row: None,
            removals: Vec::new(),
            run: Box::new(system),
        };
        if let Some(other) = self.registrations.iter().find(|r| r.name == name) {
            panic!(
                "system name `{name}` registered twice: by {} and by {}",
                other.describe(),
                registration.describe()
            );
        }
        self.registrations.push(registration);
        let last = self.registrations.len() - 1;
        SystemConfig(&mut self.registrations[last])
    }

    /// Removes the system registered under `name`, so a game can replace an engine system
    /// with its own (ENG-CORE, Systems and phases).
    ///
    /// # Panics
    ///
    /// If no system is registered under `name`.
    pub fn remove(&mut self, name: &str) {
        let Some(i) = self.registrations.iter().position(|r| r.name == name) else {
            panic!("can't remove the system `{name}`: no system is registered under that name");
        };
        self.registrations.remove(i);
    }
    /// Resolves every insertion and fixes each phase's system list, logging it at debug
    /// level, and gives every declared removal type of `world` its log and each declaring
    /// system a cursor. Runs when startup ends.
    ///
    /// # Panics
    ///
    /// On an insertion relative to a name missing from its phase (ENG-CORE-023), before a
    /// transform propagation system (ENG-CORE-048), on insertions that form a cycle
    /// (ENG-CORE-069), on a budget row its phase doesn't allow (ENG-CORE-037), and on an
    /// unregistered removal type.
    /// Also panics if a declared removal type isn't registered.
    pub fn build(self, world: &mut World) -> Schedule {
        let mut by_phase: [Vec<Registration>; 4] = Default::default();
        for registration in self.registrations {
            by_phase[registration.phase.index()].push(registration);
        }
        let phases = by_phase.map(|registrations| PhaseList {
            systems: resolve(registrations)
                .into_iter()
                .map(|r| SystemSlot {
                    row: row_of(&r),
                    name: r.name,
                    run: r.run,
                    last_run: 0,
                    readers: HashMap::new(),
                    replacements: world.replacements(),
                    removals: r
                        .removals
                        .iter()
                        .map(|d| {
                            let component = (d.resolve)(world.registry());
                            RemovalReader {
                                type_id: d.type_id,
                                component,
                                consumer: world.add_removal_consumer(component),
                            }
                        })
                        .collect(),
                })
                .collect(),
            commands: CommandBuffer::new(),
        });
        let schedule = Schedule {
            phases,
            row_times: Default::default(),
            hooks: self.hooks,
            start_hooks: self.start_hooks,
        };
        for phase in Phase::ALL {
            log::debug!("{}", schedule.describe(phase));
        }
        schedule
    }
}

fn row_of(registration: &Registration) -> BudgetRow {
    let phase = registration.phase;
    let row = registration.row.unwrap_or_else(|| phase.default_row());
    if !phase.rows().contains(&row) {
        let allowed: Vec<_> = phase.rows().iter().map(|r| r.column()).collect();
        panic!(
            "system `{}` counts toward `{row}`, which isn't a row of the {phase} phase \
             (allowed: {})",
            registration.name,
            allowed.join(", ")
        );
    }
    row
}

/// Orders one phase's registrations: around each system, the groups anchored before it in
/// registration order, then the system, then the groups anchored after it in registration
/// order; the groups anchored to the end of the phase form the list, in registration order.
fn resolve(registrations: Vec<Registration>) -> Vec<Registration> {
    let index: HashMap<&str, usize> = registrations
        .iter()
        .enumerate()
        .map(|(i, r)| (r.name, i))
        .collect();
    let anchors: Vec<Option<usize>> = registrations
        .iter()
        .map(|r| {
            let (target, relation) = match r.anchor {
                Anchor::End => return None,
                Anchor::Before(target) => (target, "before"),
                Anchor::After(target) => (target, "after"),
            };
            let Some(&i) = index.get(target) else {
                panic!(
                    "system `{}` is inserted {relation} `{target}`, which doesn't exist in the \
                     {} phase",
                    r.name, r.phase
                );
            };
            if relation == "before" && NOTHING_BEFORE.contains(&target) {
                panic!(
                    "system `{}` is inserted before `{target}`; systems can only be inserted \
                     after `{target}`",
                    r.name
                );
            }
            Some(i)
        })
        .collect();
    check_cycles(&registrations, &anchors);

    let mut before = vec![Vec::new(); registrations.len()];
    let mut after = vec![Vec::new(); registrations.len()];
    let mut roots = Vec::new();
    for (i, r) in registrations.iter().enumerate() {
        match (r.anchor, anchors[i]) {
            (Anchor::Before(_), Some(a)) => before[a].push(i),
            (Anchor::After(_), Some(a)) => after[a].push(i),
            _ => roots.push(i),
        }
    }
    let mut order = Vec::with_capacity(registrations.len());
    for root in roots {
        emit(root, &before, &after, &mut order);
    }
    let mut slots: Vec<Option<Registration>> = registrations.into_iter().map(Some).collect();
    order.into_iter().filter_map(|i| slots[i].take()).collect()
}

fn emit(i: usize, before: &[Vec<usize>], after: &[Vec<usize>], order: &mut Vec<usize>) {
    for &b in &before[i] {
        emit(b, before, after, order);
    }
    order.push(i);
    for &a in &after[i] {
        emit(a, before, after, order);
    }
}

/// Panics, naming the systems, if following anchors from some system leads back to it.
fn check_cycles(registrations: &[Registration], anchors: &[Option<usize>]) {
    const NEW: u8 = 0;
    const ON_PATH: u8 = 1;
    const DONE: u8 = 2;
    let mut state = vec![NEW; registrations.len()];
    for start in 0..registrations.len() {
        let mut path = Vec::new();
        let mut at = Some(start);
        while let Some(i) = at {
            match state[i] {
                NEW => {
                    state[i] = ON_PATH;
                    path.push(i);
                    at = anchors[i];
                }
                ON_PATH => {
                    let first = path.iter().position(|&p| p == i).unwrap_or(0);
                    let mut message = format!(
                        "system insertions in the {} phase can't all be satisfied:",
                        registrations[i].phase
                    );
                    for &p in &path[first..] {
                        let r = &registrations[p];
                        let (relation, target) = match r.anchor {
                            Anchor::Before(t) => ("before", t),
                            Anchor::After(t) => ("after", t),
                            Anchor::End => ("at the end", ""),
                        };
                        let _ = write!(message, " `{}` is inserted {relation} `{target}`;", r.name);
                    }
                    message.pop();
                    panic!("{message}");
                }
                _ => break,
            }
        }
        for p in path {
            state[p] = DONE;
        }
    }
}

struct SystemSlot {
    name: &'static str,
    row: BudgetRow,
    run: SystemFn,
    last_run: u64,
    removals: Vec<RemovalReader>,
    /// Each event reader's cursor, by event type.
    readers: HashMap<TypeId, u64>,
    /// The world's replacement count at the system's last run.
    replacements: u64,
}

struct PhaseList {
    systems: Vec<SystemSlot>,
    commands: CommandBuffer,
}

/// The fixed system list of every phase, with each phase's command buffer.
pub struct Schedule {
    phases: [PhaseList; 4],
    row_times: [Duration; 12],
    hooks: Vec<PhaseHook>,
    start_hooks: Vec<StartHook>,
}

impl Schedule {
    /// The phase's systems in run order, each with the budget row it counts toward.
    pub fn order(&self, phase: Phase) -> impl Iterator<Item = (&'static str, BudgetRow)> + '_ {
        self.phases[phase.index()]
            .systems
            .iter()
            .map(|s| (s.name, s.row))
    }

    /// The phase's system list as [`ScheduleBuilder::build`] logs it.
    pub fn describe(&self, phase: Phase) -> String {
        let systems: Vec<String> = self
            .order(phase)
            .map(|(name, row)| format!("{name} [{row}]"))
            .collect();
        format!("{phase} phase systems: {}", systems.join(", "))
    }

    /// Runs the phase's systems in order, advancing the world's epoch before each, then
    /// flushes the phase's command buffer; after the post-tick phase, runs the event queue
    /// upkeep.
    pub fn run_phase(&mut self, world: &mut World, phase: Phase) {
        let list = &mut self.phases[phase.index()];
        for hook in &mut self.hooks {
            let mut commands = Commands::new(&mut list.commands, world);
            hook(world, &mut commands, phase, PhaseEdge::Start);
        }
        if !self.start_hooks.is_empty() {
            list.commands.flush(world);
            for hook in &mut self.start_hooks {
                hook(world, phase);
            }
        }
        for system in &mut list.systems {
            if system.replacements != world.replacements() {
                // The world was replaced: see it as on the first run.
                system.replacements = world.replacements();
                system.last_run = 0;
            }
            let epoch = world.advance_epoch();
            let mut context = Context {
                commands: &mut list.commands,
                removals: &system.removals,
                readers: &mut system.readers,
                system: system.name,
                phase,
                last_run: system.last_run,
            };
            let start = Instant::now();
            world.set_since(system.last_run);
            if phase == Phase::RenderExtract {
                world.extracting.set(Some(system.name));
            }
            {
                // Every system is a profiler span named after it (ENG-DIAG, Full profiler).
                mudwright_core::span!(system.name);
                (system.run)(world, &mut context);
            }
            world.extracting.set(None);
            world.set_since(0);
            self.row_times[system.row.index()] += start.elapsed();
            system.last_run = epoch;
        }
        for hook in &mut self.hooks {
            let mut commands = Commands::new(&mut list.commands, world);
            hook(world, &mut commands, phase, PhaseEdge::End);
        }
        let start = Instant::now();
        list.commands.flush(world);
        if phase == Phase::PostTick {
            world.event_upkeep();
        }
        // A tick phase's flush and upkeep are engine upkeep; render-extract's flush is part
        // of render extraction (ENG-CORE, Per-phase timers).
        let upkeep = if phase.is_per_tick() {
            BudgetRow::EngineUpkeep
        } else {
            BudgetRow::Render
        };
        self.row_times[upkeep.index()] += start.elapsed();
    }

    /// The time each budget row's systems, flushes, and event upkeep took since the last
    /// call, and resets them; the main loop adds them to the per-phase timers.
    pub fn take_row_times(&mut self) -> impl Iterator<Item = (BudgetRow, Duration)> {
        let times = std::mem::take(&mut self.row_times);
        BudgetRow::ALL
            .into_iter()
            .zip(times)
            .filter(|(_, d)| !d.is_zero())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use log::Level;

    use super::*;
    use crate::testutil::{self, panic_message};

    /// The names each run appends to, in run order.
    struct Ran(Vec<&'static str>);

    fn world() -> World {
        let mut w = World::new();
        w.insert_resource(Ran(Vec::new()));
        w.end_startup();
        w
    }

    /// Registers a system that records its name when it runs.
    fn add<'b>(b: &'b mut ScheduleBuilder, phase: Phase, name: &'static str) -> SystemConfig<'b> {
        b.add(phase, name, move |w: &mut World, _: &mut Context<'_>| {
            w.resource_mut::<Ran>().0.push(name);
        })
    }

    fn names(s: &Schedule, phase: Phase) -> Vec<&'static str> {
        s.order(phase).map(|(n, _)| n).collect()
    }

    /// The debug line the build logged for `phase`.
    fn logged(phase: Phase) -> String {
        let prefix = format!("{phase} phase systems: ");
        testutil::lines()
            .into_iter()
            .find(|(level, line)| *level == Level::Debug && line.starts_with(&prefix))
            .map(|(_, line)| line)
            .unwrap_or_else(|| panic!("no debug line for the {phase} phase"))
    }

    // req: ENG-CORE-014
    #[test]
    fn game_systems_go_before_and_after_named_systems() {
        testutil::start();
        let mut b = ScheduleBuilder::new();
        // The engine's systems come first, at the end of their phase.
        add(&mut b, Phase::Tick, "engine_e");
        add(&mut b, Phase::Tick, "engine_f");
        // The game's.
        add(&mut b, Phase::Tick, "game_before").before("engine_e");
        add(&mut b, Phase::Tick, "game_after_1").after("engine_e");
        add(&mut b, Phase::Tick, "game_after_2").after("engine_e");
        add(&mut b, Phase::Tick, "game_after_late").after("game_late");
        add(&mut b, Phase::Tick, "game_late");
        let mut s = b.build(&mut World::new());
        let expected = [
            "game_before",
            "engine_e",
            "game_after_1",
            "game_after_2",
            "engine_f",
            "game_late",
            "game_after_late",
        ];
        assert_eq!(names(&s, Phase::Tick), expected);
        let listed: Vec<_> = expected
            .iter()
            .map(|n| format!("{n} [other_gameplay]"))
            .collect();
        assert_eq!(
            logged(Phase::Tick),
            format!("tick phase systems: {}", listed.join(", "))
        );
        let mut w = world();
        s.run_phase(&mut w, Phase::Tick);
        assert_eq!(w.resource::<Ran>().0, expected);
    }

    // req: ENG-CORE-014
    #[test]
    fn a_group_runs_with_its_system() {
        testutil::start();
        let mut b = ScheduleBuilder::new();
        add(&mut b, Phase::PostTick, "e");
        add(&mut b, Phase::PostTick, "x").after("e");
        add(&mut b, Phase::PostTick, "y").after("e");
        add(&mut b, Phase::PostTick, "z").after("x");
        let s = b.build(&mut World::new());
        assert_eq!(names(&s, Phase::PostTick), ["e", "x", "z", "y"]);
        assert_eq!(
            logged(Phase::PostTick),
            "post-tick phase systems: e [other_gameplay], x [other_gameplay], \
             z [other_gameplay], y [other_gameplay]"
        );
    }

    #[test]
    fn a_removed_system_never_runs_and_a_missing_one_panics() {
        let mut b = ScheduleBuilder::new();
        add(&mut b, Phase::Tick, "engine_e");
        add(&mut b, Phase::Tick, "engine_f");
        b.remove("engine_e");
        add(&mut b, Phase::Tick, "engine_e");
        let mut s = b.build(&mut World::new());
        assert_eq!(names(&s, Phase::Tick), ["engine_f", "engine_e"]);
        let mut w = world();
        s.run_phase(&mut w, Phase::Tick);
        assert_eq!(w.resource::<Ran>().0, ["engine_f", "engine_e"]);
        let mut b = ScheduleBuilder::new();
        let msg = panic_message(move || b.remove("missing_system"));
        assert!(msg.contains("`missing_system`"), "{msg}");
    }

    // req: ENG-CORE-023
    #[test]
    fn an_insertion_relative_to_a_missing_name_panics_naming_both() {
        let mut b = ScheduleBuilder::new();
        add(&mut b, Phase::Tick, "present");
        add(&mut b, Phase::PreTick, "elsewhere");
        add(&mut b, Phase::Tick, "inserted").after("missing_system");
        let msg = panic_message(|| drop(b.build(&mut World::new())));
        assert!(
            msg.contains("`inserted`") && msg.contains("`missing_system`"),
            "{msg}"
        );

        // A name in another phase doesn't exist in this one.
        let mut b = ScheduleBuilder::new();
        add(&mut b, Phase::PreTick, "elsewhere");
        add(&mut b, Phase::Tick, "inserted").before("elsewhere");
        let msg = panic_message(|| drop(b.build(&mut World::new())));
        assert!(
            msg.contains("`inserted`") && msg.contains("`elsewhere`"),
            "{msg}"
        );
    }

    fn first(_: &mut World, _: &mut Context<'_>) {}
    fn second(_: &mut World, _: &mut Context<'_>) {}

    // req: ENG-CORE-024
    #[test]
    fn two_systems_under_one_name_panic_naming_both() {
        let mut b = ScheduleBuilder::new();
        b.add(Phase::Tick, "shared_name", first);
        let msg = panic_message(|| {
            b.add(Phase::PostTick, "shared_name", second);
        });
        assert!(msg.contains("`shared_name`"), "{msg}");
        assert!(
            msg.contains("tests::first") && msg.contains("tests::second"),
            "{msg}"
        );
    }

    // req: ENG-CORE-069
    #[test]
    fn insertions_that_cannot_all_be_satisfied_panic_naming_the_cycle() {
        let mut b = ScheduleBuilder::new();
        add(&mut b, Phase::Tick, "anchor");
        add(&mut b, Phase::Tick, "sys_a").before("sys_b");
        add(&mut b, Phase::Tick, "sys_b").before("sys_a");
        let msg = panic_message(|| drop(b.build(&mut World::new())));
        assert!(msg.contains("`sys_a`") && msg.contains("`sys_b`"), "{msg}");
        assert!(!msg.contains("`anchor`"), "{msg}");

        let mut b = ScheduleBuilder::new();
        add(&mut b, Phase::Tick, "outside");
        add(&mut b, Phase::Tick, "lead").after("sys_p");
        add(&mut b, Phase::Tick, "sys_p").after("sys_q");
        add(&mut b, Phase::Tick, "sys_q").after("sys_r");
        add(&mut b, Phase::Tick, "sys_r").after("sys_p");
        let msg = panic_message(|| drop(b.build(&mut World::new())));
        for name in ["`sys_p`", "`sys_q`", "`sys_r`"] {
            assert!(msg.contains(name), "{msg}");
        }
        assert!(
            !msg.contains("`lead`") && !msg.contains("`outside`"),
            "{msg}"
        );
    }

    // req: ENG-CORE-048
    #[test]
    fn nothing_goes_before_transform_propagation() {
        for (phase, name) in [
            (Phase::PostTick, TRANSFORM_PROPAGATION),
            (Phase::RenderExtract, TRANSFORM_PROPAGATION_LATE),
        ] {
            let mut b = ScheduleBuilder::new();
            add(&mut b, phase, name);
            add(&mut b, phase, "game_early").before(name);
            let msg = panic_message(|| drop(b.build(&mut World::new())));
            assert!(
                msg.contains("`game_early`") && msg.contains(&format!("`{name}`")),
                "{msg}"
            );

            let mut b = ScheduleBuilder::new();
            add(&mut b, phase, name);
            add(&mut b, phase, "game_late").after(name);
            let mut s = b.build(&mut World::new());
            let mut w = world();
            s.run_phase(&mut w, phase);
            assert_eq!(w.resource::<Ran>().0, [name, "game_late"]);
        }
    }

    // req: ENG-CORE-037
    #[test]
    fn every_system_counts_toward_one_row_of_its_phase() {
        testutil::start();
        let mut b = ScheduleBuilder::new();
        add(&mut b, Phase::PreTick, "input").counts_toward(BudgetRow::ContentLogic);
        add(&mut b, Phase::Tick, "physics_step").counts_toward(BudgetRow::Physics);
        add(&mut b, Phase::Tick, "game_tick");
        add(&mut b, Phase::PostTick, TRANSFORM_PROPAGATION);
        add(&mut b, Phase::RenderExtract, TRANSFORM_PROPAGATION_LATE);
        add(&mut b, Phase::RenderExtract, "particles").counts_toward(BudgetRow::Vfx);
        add(&mut b, Phase::RenderExtract, "game_extract");
        let s = b.build(&mut World::new());
        for phase in Phase::ALL {
            let line = logged(phase);
            for (name, row) in s.order(phase) {
                assert!(phase.rows().contains(&row), "{name} counts toward {row}");
                assert!(line.contains(&format!("{name} [{row}]")), "{line}");
            }
        }
        assert!(logged(Phase::Tick).contains("game_tick [other_gameplay]"));
        assert!(logged(Phase::RenderExtract).contains("game_extract [render]"));
        assert!(logged(Phase::RenderExtract).contains("particles [vfx]"));

        let mut b = ScheduleBuilder::new();
        add(&mut b, Phase::RenderExtract, "misplaced").counts_toward(BudgetRow::Ai);
        let msg = panic_message(|| drop(b.build(&mut World::new())));
        assert!(msg.contains("`misplaced`") && msg.contains("`ai`"), "{msg}");
        let mut b = ScheduleBuilder::new();
        add(&mut b, Phase::Tick, "misplaced").counts_toward(BudgetRow::Audio);
        let msg = panic_message(|| drop(b.build(&mut World::new())));
        assert!(
            msg.contains("`misplaced`") && msg.contains("`audio`"),
            "{msg}"
        );
    }

    #[test]
    fn each_system_sees_the_epoch_of_its_previous_run() {
        let mut b = ScheduleBuilder::new();
        b.add(
            Phase::Tick,
            "watcher",
            |w: &mut World, ctx: &mut Context<'_>| {
                let seen = (ctx.last_run(), w.epoch());
                w.resource_mut::<Vec<(u64, u64)>>().push(seen);
            },
        );
        let mut s = b.build(&mut World::new());
        let mut w = World::new();
        w.insert_resource(Vec::<(u64, u64)>::new());
        s.run_phase(&mut w, Phase::Tick);
        s.run_phase(&mut w, Phase::Tick);
        let runs = w.resource::<Vec<(u64, u64)>>().clone();
        assert_eq!(runs[0].0, 0);
        assert_eq!(runs[1].0, runs[0].1);
        assert!(runs[1].1 > runs[0].1);
    }

    // req: ENG-CORE-056
    #[test]
    fn a_phase_s_time_goes_to_its_systems_rows_and_upkeep() {
        let mut w = World::new();
        let mut b = ScheduleBuilder::new();
        b.add(
            Phase::Tick,
            "slow_physics",
            |_: &mut World, _: &mut Context<'_>| {
                let start = Instant::now();
                while start.elapsed() < Duration::from_millis(2) {}
            },
        )
        .counts_toward(BudgetRow::Physics);
        b.add(
            Phase::Tick,
            "game_tick",
            |_: &mut World, _: &mut Context<'_>| {},
        );
        let mut s = b.build(&mut w);
        s.run_phase(&mut w, Phase::Tick);
        let times: Vec<(BudgetRow, Duration)> = s.take_row_times().collect();
        let row = |r| times.iter().find(|(x, _)| *x == r).map(|(_, d)| *d);
        assert!(row(BudgetRow::Physics).is_some_and(|d| d >= Duration::from_millis(2)));
        assert!(row(BudgetRow::EngineUpkeep).is_some(), "the flush");
        assert_eq!(s.take_row_times().count(), 0, "taken");
    }

    #[test]
    fn a_start_hook_sees_the_phase_hooks_commands_and_runs_before_the_first_system() {
        let mut w = world();
        let mut b = ScheduleBuilder::new();
        let spawned = Rc::new(Cell::new(None));
        let s2 = spawned.clone();
        b.add_phase_hook(Box::new(move |w, commands, phase, edge| {
            if phase == Phase::PreTick && edge == PhaseEdge::Start {
                w.resource_mut::<Ran>().0.push("phase hook");
                s2.set(Some(commands.spawn()));
            }
        }));
        let s3 = spawned.clone();
        b.add_start_hook(Box::new(move |w, phase| {
            if phase == Phase::PreTick {
                let alive = s3.get().is_some_and(|e| w.is_alive(e));
                w.resource_mut::<Ran>()
                    .0
                    .push(if alive { "flushed" } else { "unflushed" });
            }
        }));
        add(&mut b, Phase::PreTick, "first");
        let mut s = b.build(&mut w);
        s.run_phase(&mut w, Phase::PreTick);
        assert_eq!(w.resource::<Ran>().0, ["phase hook", "flushed", "first"]);
    }
}
