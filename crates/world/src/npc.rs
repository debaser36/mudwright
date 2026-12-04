//! Live NPCs (ENG-SIM, Selection for full simulation; Reduced simulation; Routine
//! suspension; Inert NPCs): the components that hold an NPC's simulation state, the walk
//! that keeps a live NPC on its routine, and selection for full simulation.

use std::collections::BTreeSet;
use std::rc::Rc;

use mudwright_content::{Compiled, LogicRegistry, RunValue, Type, eval};
use mudwright_core::math::{Quat, Vec3};
use mudwright_core::serial::{FieldType, Serial, Value};
use mudwright_core::serial_struct;
use mudwright_ecs::{Entity, Phase, ScheduleBuilder, Transform, World};

use crate::access::{id_of, read, write};
use crate::animation::{ACTIVITY_REACH, ActivityUpdate, Doing, Wanted, update_activity};
use crate::clock::{Clock, ClockSettings};
use crate::define::CHARACTER_KIND;
use crate::effects::{LogicFns, SharedLogic, WorldEnv};
use crate::physics::{NavTarget, Physics};
use crate::random::SimRandom;
use crate::sim::{Derived, derive, derive_on_plan};
use crate::stream::{Persistent, Resolved, Streaming};

serial_struct! {
    /// A suspended routine: the routine moves the NPC no longer. It holds when it was
    /// suspended, for the warning about a forgotten release.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Suspended { pub day: u64, pub ms: u64 }
}

serial_struct! {
    /// An inert NPC: nothing runs for it, and it never qualifies for selection.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub struct Inert {}
}

/// Marks a live entity spawned from a character entry, other than the player.
#[derive(Debug, Clone, Copy, Default)]
pub struct Npc;

/// Marks an NPC detained by a conversation (ENG-DLG, Detaining NPCs): its routine doesn't
/// move it while it takes part. Transient, and separate from suspension.
#[derive(Debug, Clone, Copy, Default)]
pub struct Detained;

/// Marks an NPC at full simulation; every other live NPC is at reduced simulation.
#[derive(Debug, Clone, Copy, Default)]
pub struct FullySimulated;

/// The reasons an NPC is engaged, such as `conversation` or `combat`. An NPC is engaged
/// while it holds at least one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Engaged {
    /// The reasons, each added and removed by whatever engages the NPC.
    pub reasons: BTreeSet<String>,
}

/// A live routine NPC's state between rechecks. All of it is derived but what it does at its
/// marker, which alone is saved, so a load resumes its activity in its phase (ENG-ANIM, Poses
/// and the tick update).
#[derive(Debug, Clone, PartialEq)]
pub struct RoutineState {
    /// The index of its current plan; `usize::MAX` until its first update.
    pub plan: usize,
    /// The index of its current period in that plan.
    pub period: usize,
    /// Whether its plan is rechecked at its next update.
    pub recheck: bool,
    /// Whether it is at its marker: it came within [`ACTIVITY_REACH`] of it in its current
    /// period.
    pub at_rest: bool,
    /// The activity it does at its marker; `None` while it walks.
    pub activity: Option<String>,
    /// Where it is in an activity it does, or still ends after its period.
    pub doing: Option<Doing>,
    /// Whether it was placed since its last update, by a spawn, a load, or a time skip, so
    /// at its marker its activity starts in the loop.
    pub placed: bool,
    /// Whether the warning about its region, or about a long suspension, was logged.
    pub warned: bool,
    /// Whether its navigation target is the routine's: its marker, which the crowd walks it
    /// to while it is fully simulated.
    pub steering: bool,
}

impl Default for RoutineState {
    fn default() -> Self {
        Self {
            plan: usize::MAX,
            period: 0,
            recheck: true,
            at_rest: false,
            activity: None,
            doing: None,
            placed: true,
            warned: false,
            steering: false,
        }
    }
}

impl Serial for RoutineState {
    fn field_type() -> FieldType {
        FieldType::Struct(vec![("doing".to_owned(), Vec::<Doing>::field_type())])
    }

    fn to_value(&self) -> Value {
        let doing: Vec<Doing> = self.doing.iter().cloned().collect();
        Value::Struct(vec![("doing".to_owned(), doing.to_value())])
    }

    fn from_value(value: &Value) -> Option<Self> {
        let doing = Vec::<Doing>::from_value(value.field("doing")?)?;
        Some(Self {
            doing: doing.into_iter().next(),
            ..Self::default()
        })
    }

    fn default_value() -> Value {
        Self::default().to_value()
    }
}

/// The settings of selection for full simulation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimSettings {
    /// The NPC budget: how many NPCs get full simulation.
    pub budget: usize,
    /// The full-simulation radius around the player, in meters.
    pub radius: f32,
    /// The selection margin, in meters.
    pub margin: f32,
    /// How many ticks pass between selection runs, and between a reduced NPC's updates.
    pub interval: u64,
}

impl Default for SimSettings {
    fn default() -> Self {
        Self {
            budget: 50,
            radius: 40.0,
            margin: 5.0,
            interval: 15,
        }
    }
}

/// What the simulation systems keep between ticks.
#[derive(Debug, Clone, Default)]
pub struct SimState {
    /// Ticks begun.
    pub tick: u64,
    /// The count of ticks begun before the running one, which staggers the reduced updates:
    /// an NPC gets its update in a tick where its ID plus this is a multiple of the interval.
    pub update_tick: u64,
    /// Whether an NPC got its first engagement reason since the last tick.
    pub engaged_trigger: bool,
    /// Reduced updates and plan rechecks run, for tests and timers.
    pub reduced_updates: u64,
    /// Plan rechecks run.
    pub rechecks: u64,
}

/// Registers the simulation's components.
pub fn register_npc_components(world: &mut World) {
    world.register_serial::<Suspended>("suspended");
    world.register_serial::<Inert>("inert");
    world.register_transient::<Npc>("npc");
    world.register_transient::<FullySimulated>("fully_simulated");
    world.register_transient::<Engaged>("engaged");
    world.register_transient::<Detained>("detained");
    world.register_serial::<RoutineState>("routine_state");
}

/// Adds an engagement reason to a live NPC. Its first reason triggers a selection run at
/// the next tick boundary, so it is fully simulated from the next tick (ENG-SIM-015). An
/// inert NPC can't be engaged.
pub fn engage(world: &mut World, entity: Entity, reason: &str) {
    if world.has::<Inert>(entity) {
        return;
    }
    let first = match world.get_mut::<Engaged>(entity) {
        Some(mut e) => {
            e.reasons.insert(reason.to_owned());
            false
        }
        None => true,
    };
    if first {
        world.insert(
            entity,
            Engaged {
                reasons: BTreeSet::from([reason.to_owned()]),
            },
        );
        if let Some(mut s) = world.try_resource_mut::<SimState>() {
            s.engaged_trigger = true;
        }
    }
}

/// Removes one engagement reason from an NPC; with its last reason, it is engaged no
/// longer.
pub fn disengage(world: &mut World, entity: Entity, reason: &str) {
    let empty = match world.get_mut::<Engaged>(entity) {
        Some(mut e) => {
            e.reasons.remove(reason);
            e.reasons.is_empty()
        }
        None => false,
    };
    if empty {
        world.remove::<Engaged>(entity);
    }
}

/// One NPC as selection sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Candidate {
    /// Its persistent ID.
    pub id: u64,
    /// Its 3D distance from the player.
    pub distance: f32,
    /// Whether it is engaged.
    pub engaged: bool,
    /// Whether it is fully simulated now.
    pub full: bool,
}

fn by_distance(a: &(f32, u64), b: &(f32, u64)) -> std::cmp::Ordering {
    a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))
}

/// The full selection run (ENG-SIM, Selection for full simulation): engaged NPCs nearest
/// first, then NPCs inside the radius by rank, their distance less the margin for one
/// already fully simulated, then fully simulated NPCs in the margin band while places
/// remain. A tie goes to the lower persistent ID.
pub fn select(candidates: &[Candidate], settings: &SimSettings) -> BTreeSet<u64> {
    let mut out = BTreeSet::new();
    let take = |mut ranked: Vec<(f32, u64)>, out: &mut BTreeSet<u64>| {
        ranked.sort_by(by_distance);
        for (_, id) in ranked {
            if out.len() >= settings.budget {
                break;
            }
            out.insert(id);
        }
    };
    take(
        candidates
            .iter()
            .filter(|c| c.engaged)
            .map(|c| (c.distance, c.id))
            .collect(),
        &mut out,
    );
    take(
        candidates
            .iter()
            .filter(|c| !c.engaged && c.distance <= settings.radius)
            .map(|c| {
                let rank = if c.full {
                    c.distance - settings.margin
                } else {
                    c.distance
                };
                (rank, c.id)
            })
            .collect(),
        &mut out,
    );
    take(
        candidates
            .iter()
            .filter(|c| {
                !c.engaged
                    && c.full
                    && c.distance > settings.radius
                    && c.distance <= settings.radius + settings.margin
            })
            .map(|c| (c.distance, c.id))
            .collect(),
        &mut out,
    );
    out
}

/// The selection run an engagement triggers, which applies only the first step: engaged
/// NPCs take their places at once, from the farthest NPC that isn't engaged.
pub fn select_engaged(candidates: &[Candidate], settings: &SimSettings) -> BTreeSet<u64> {
    let mut full: Vec<&Candidate> = candidates.iter().filter(|c| c.full || c.engaged).collect();
    // Who leaves first: not engaged before engaged, then farthest, then the higher ID.
    full.sort_by(|a, b| {
        a.engaged
            .cmp(&b.engaged)
            .then(b.distance.total_cmp(&a.distance))
            .then(b.id.cmp(&a.id))
    });
    let over = full.len().saturating_sub(settings.budget);
    full.into_iter().skip(over).map(|c| c.id).collect()
}

fn selection_system(world: &mut World) {
    let (settings, tick, trigger) = {
        let (Some(settings), Some(mut state)) = (
            world.try_resource::<SimSettings>().map(|s| *s),
            world.try_resource_mut::<SimState>(),
        ) else {
            return;
        };
        let out = (settings, state.tick, state.engaged_trigger);
        state.engaged_trigger = false;
        state.update_tick = state.tick;
        state.tick += 1;
        out
    };
    let periodic = tick.is_multiple_of(settings.interval);
    if !periodic && !trigger {
        return;
    }
    let player = {
        let Some(s) = world.try_resource::<Streaming>() else {
            return;
        };
        let Some(p) = s
            .player_entity()
            .and_then(|e| world.get::<Transform>(e).map(|t| t.translation))
        else {
            return;
        };
        p
    };
    let npcs: Vec<(Entity, Candidate)> = world
        .query::<(Entity, &Persistent, &Npc, &Transform)>()
        .filter(|(e, ..)| !world.has::<Inert>(*e))
        .map(|(e, p, _, t)| {
            (
                e,
                Candidate {
                    id: p.0,
                    distance: t.translation.distance(player),
                    engaged: world.has::<Engaged>(e),
                    full: world.has::<FullySimulated>(e),
                },
            )
        })
        .collect();
    let candidates: Vec<Candidate> = npcs.iter().map(|(_, c)| *c).collect();
    let chosen = if periodic {
        select(&candidates, &settings)
    } else {
        select_engaged(&candidates, &settings)
    };
    for (e, c) in npcs {
        match (chosen.contains(&c.id), c.full) {
            (true, false) => {
                world.insert(e, FullySimulated);
            }
            (false, true) => {
                world.remove::<FullySimulated>(e);
                // It returns to Calm and forgets its opponents, so its routine moves it again.
                crate::combat::release(world, e);
            }
            _ => {}
        }
    }
}

/// Whether a plan's condition holds; position reads inside it give stored positions, so two
/// NPCs' routines can't depend on each other in a cycle.
fn holds<'a>(
    world: &'a World,
    fns: &'a LogicFns,
    streaming: &'a Streaming,
) -> impl Fn(&Compiled) -> bool + 'a {
    move |c| {
        streaming.in_plan.set(true);
        let r = eval(c, &WorldEnv::new(world, fns)) == RunValue::Bool(true);
        streaming.in_plan.set(false);
        r
    }
}

/// The derived position of an unloaded routine NPC at the current clock and world state;
/// `None` if it has no routine, is suspended or inert, isn't unloaded, or a save gave it a
/// combat state that holds its routine (ENG-SIM, Saves and hot reload).
pub fn derived_now(world: &World, streaming: &Streaming, id: u64) -> Option<Derived> {
    if !matches!(streaming.resolve(id), Resolved::NotLoaded)
        || streaming.stored_component(id, "suspended").is_some()
        || streaming.stored_component(id, "inert").is_some()
        || crate::combat::holds_stored(streaming, id)
    {
        return None;
    }
    derive_any(world, streaming, id)
}

/// The derived position of a routine NPC, live or not, at the current clock, on the plan
/// current world state gives, as a time skip moves live NPCs; `None` if it has no routine
/// or is in another region than its markers.
pub(crate) fn derive_any(world: &World, streaming: &Streaming, id: u64) -> Option<Derived> {
    let sim = &streaming.table().sim;
    let entry = sim.npcs.get(&id)?;
    if entry.region != streaming.table().region {
        return None;
    }
    let routine = streaming.definitions().routine(&entry.character)?.clone();
    let clock = *world.try_resource::<Clock>()?;
    let settings = *world.try_resource::<ClockSettings>()?;
    let fns = world.try_resource::<SharedLogic>().map(|l| l.0.clone());
    match fns {
        Some(fns) => derive(
            entry,
            &routine,
            sim,
            &clock,
            &settings,
            &holds(world, &fns, streaming),
        ),
        None => derive(entry, &routine, sim, &clock, &settings, &|_| false),
    }
}

/// The rotation that faces a heading; `None` for no heading.
pub(crate) fn facing(heading: Vec3) -> Option<Quat> {
    (heading.length_squared() > 0.0)
        .then(|| Quat::from_rotation_y(f32::atan2(-heading.x, -heading.z)))
}

/// The routine walk: keeps each live routine NPC on its routine. A fully simulated NPC
/// updates every tick, and a reduced one on a coarse, staggered update. Where physics runs, a
/// fully simulated NPC gets its current period's marker as its navigation target, so it walks
/// there with the crowd's pathfinding and avoidance (ENG-SIM, Routes). Otherwise it walks at
/// its pace along the cooked route to the marker, with no AI, avoidance, or reactions. Within
/// [`ACTIVITY_REACH`] of the marker it leaves the walk and does the period's activity, which
/// holds it until its exit is done (ENG-ANIM, Activities); a detained or suspended NPC keeps
/// the activity it does. An NPC's plan is rechecked at period changes and on request, and at
/// no other time (ENG-SIM-010).
fn routine_system(world: &mut World) {
    let Some(s) = world.try_resource::<Streaming>() else {
        return;
    };
    let (Some(clock), Some(clock_settings), Some(settings)) = (
        world.try_resource::<Clock>().map(|c| *c),
        world.try_resource::<ClockSettings>().map(|c| *c),
        world.try_resource::<SimSettings>().map(|c| *c),
    ) else {
        return;
    };
    let tick = world
        .try_resource::<SimState>()
        .map_or(0, |s| s.update_tick);
    let fns = world.try_resource::<SharedLogic>().map(|l| l.0.clone());
    let sim = s.table().sim.clone();
    let defs = s.definitions().clone();
    let activities = |id: &str| defs.activity(id).cloned();
    let minutes = u32::try_from(clock.minutes_of_day()).unwrap_or(0);
    let npcs: Vec<(Entity, u64)> = world
        .query::<(Entity, &Persistent, &RoutineState)>()
        .map(|(e, p, _)| (e, p.0))
        .collect();
    let crowd = world.try_resource::<Physics>().is_some();
    let tick_length = 1.0 / clock_settings.tick_rate as f32;
    // The navigation targets the routine sets, `None` to take its own away.
    let mut targets: Vec<(Entity, Option<Vec3>)> = Vec::new();
    let mut intents = Vec::new();
    let (mut updates, mut rechecks) = (0, 0);
    for (e, id) in npcs {
        if world.has::<Inert>(e) {
            continue;
        }
        let Some(mut state) = world.get_mut::<RoutineState>(e) else {
            continue;
        };
        let full = world.has::<FullySimulated>(e);
        let due = state.plan == usize::MAX || full || (tick + id).is_multiple_of(settings.interval);
        // A new NPC has had no update, and a loaded one goes on from the update before its
        // save.
        let dt = if state.plan == usize::MAX && state.doing.is_none() {
            0.0
        } else if full {
            tick_length
        } else {
            settings.interval as f32 * tick_length
        };
        let pace = sim
            .npcs
            .get(&id)
            .and_then(|n| defs.routine(&n.character))
            .map_or(crate::routine::DEFAULT_PACE, |r| r.pace);
        let mut activity = ActivityUpdate {
            world,
            activities: &activities,
            dt,
            controlled: full && crowd,
            pace,
            intents: &mut intents,
        };
        let suspended = world.get::<Suspended>(e).map(|s| *s);
        if let Some(since) = suspended {
            // A forgotten release leaves an NPC stuck: warn after one in-game day.
            let waited =
                (clock.day - since.day.min(clock.day)) * clock_settings.day_ms() + clock.ms;
            if cfg!(debug_assertions)
                && !state.warned
                && waited >= since.ms + clock_settings.day_ms()
            {
                state.warned = true;
                log::warn!(
                    "the routine of the NPC {id:#x} has been suspended for longer than one in-game day"
                );
            }
        }
        // A detained NPC stays, and so does one in combat; when that ends, it walks on as on
        // release. It keeps the activity it does until something asks it to end, and a
        // suspended one ends it.
        let held = world.has::<Detained>(e) || crate::combat::holds_routine(world, e);
        if suspended.is_some() || held {
            state.recheck = true;
            if std::mem::take(&mut state.steering) {
                targets.push((e, None));
            }
            if due {
                let keep = suspended.is_none();
                keep_doing(&mut activity, e, &mut state.doing, &sim, id, keep);
            }
            continue;
        }
        let Some(entry) = sim.npcs.get(&id) else {
            continue;
        };
        if entry.region != s.table().region {
            if !state.warned {
                state.warned = true;
                log::warn!(
                    "the NPC `{}` is in the region `{}`, away from its markers in `{}`; its routine doesn't move it",
                    entry.name,
                    s.table().region,
                    entry.region
                );
            }
            continue;
        }
        let Some(routine) = defs.routine(&entry.character) else {
            continue;
        };
        let fresh = state.plan == usize::MAX;
        // The plan: rechecked at a period change and on request.
        let period_now = routine.plans.get(state.plan).map(|p| p.period_at(minutes));
        if fresh || state.recheck || period_now != Some(state.period) {
            let plan = match &fns {
                Some(fns) => routine.plan_now(&holds(world, fns, &s)),
                None => routine.plan_now(&|_| false),
            };
            state.plan = plan;
            state.period = routine.plans[plan].period_at(minutes);
            state.recheck = false;
            state.warned = false;
            rechecks += 1;
        }
        if !due {
            continue;
        }
        updates += 1;
        let plan = &routine.plans[state.plan];
        let period = &plan.periods[state.period];
        let Some(goal) = entry.roles.get(&period.role) else {
            continue;
        };
        // At rest within reach of the marker, or while doing the period's activity there.
        let near = world.get::<Transform>(e).is_some_and(|t| {
            (goal.position - t.translation).with_y(0.0).length() <= ACTIVITY_REACH
        });
        let doing_here = state
            .doing
            .as_ref()
            .is_some_and(|d| !d.ending && d.marker == goal.id && d.activity == period.activity);
        state.at_rest = near || doing_here;
        state.activity = state.at_rest.then(|| period.activity.clone());
        let placed = std::mem::take(&mut state.placed);
        let wanted = state.at_rest.then(|| Wanted {
            activity: &period.activity,
            marker: goal,
            placed,
        });
        let held = update_activity(&mut activity, e, &mut state.doing, wanted);
        if held || state.at_rest {
            if std::mem::take(&mut state.steering) {
                targets.push((e, None));
            }
            continue;
        }
        if full && crowd {
            state.steering = true;
            targets.push((e, Some(goal.position)));
            continue;
        }
        if std::mem::take(&mut state.steering) {
            targets.push((e, None));
        }
        let Some(mut t) = world.get_mut::<Transform>(e) else {
            continue;
        };
        let step = routine.pace * dt;
        let n = plan.periods.len();
        let prev = &plan.periods[(state.period + n - 1) % n];
        let route = entry
            .roles
            .get(&prev.role)
            .and_then(|from| sim.routes.get(&(from.id, goal.id)));
        let target = match route {
            Some(route) => route.point_at(route.nearest(t.translation) + step),
            None => goal.position,
        };
        let delta = target - t.translation;
        let d = delta.length();
        if d > 0.0 {
            t.translation += delta * (step.min(d) / d);
            if let Some(q) = facing(delta) {
                t.rotation = q;
            }
        }
    }
    drop(s);
    for (e, target) in targets {
        match target {
            Some(p) if world.get::<NavTarget>(e).map(|t| t.0) != Some(p) => {
                world.insert(e, NavTarget(p));
            }
            None if world.has::<NavTarget>(e) => {
                world.remove::<NavTarget>(e);
            }
            _ => {}
        }
    }
    for (e, intent) in intents {
        world.insert(e, intent);
    }
    if let Some(mut state) = world.try_resource_mut::<SimState>() {
        state.reduced_updates += updates;
        state.rechecks += rechecks;
    }
}

/// Updates the activity of a detained or suspended NPC: one it `keep`s goes on at its marker
/// unless something asked it to end, and any other ends.
fn keep_doing(
    activity: &mut ActivityUpdate<'_>,
    e: Entity,
    doing: &mut Option<Doing>,
    sim: &crate::sim::SimTable,
    id: u64,
    keep: bool,
) {
    let Some(d) = doing.as_ref() else {
        return;
    };
    if !keep {
        update_activity(activity, e, doing, None);
        return;
    }
    let marker = sim
        .npcs
        .get(&id)
        .and_then(|n| n.roles.values().find(|m| m.id == d.marker))
        .cloned();
    let name = d.activity.clone();
    let wanted = marker.as_ref().map(|m| Wanted {
        activity: &name,
        marker: m,
        placed: false,
    });
    update_activity(activity, e, doing, wanted);
}

/// A live NPC on the reduced update (ENG-SIM, Reduced simulation), in the running tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReducedUpdate {
    /// Whether it gets its update in this tick.
    pub(crate) due: bool,
    /// The ticks between its updates.
    pub(crate) interval: u64,
}

/// The reduced update of an NPC that isn't fully simulated, for a tick system; `None` for an
/// entity that isn't an NPC, one at full simulation, and in a world without the simulation.
pub(crate) fn reduced_update(world: &World, e: Entity) -> Option<ReducedUpdate> {
    if !world.has::<Npc>(e) || world.has::<FullySimulated>(e) {
        return None;
    }
    let interval = world.try_resource::<SimSettings>()?.interval.max(1);
    let tick = world.try_resource::<SimState>()?.update_tick;
    let id = world.get::<Persistent>(e).map_or(0, |p| p.0);
    Some(ReducedUpdate {
        due: tick.wrapping_add(id).is_multiple_of(interval),
        interval,
    })
}

/// Registers the simulation of live NPCs: its settings, and the systems for selection and
/// for the routine walk. The world layer lends the streaming state while ticks run.
pub fn register_simulation(
    world: &mut World,
    schedule: &mut ScheduleBuilder,
    settings: SimSettings,
) {
    world.insert_resource(settings);
    world.insert_resource(SimState::default());
    world.register_serial_resource("random", SimRandom::default());
    schedule.add(Phase::PreTick, "select_npcs", |world, _| {
        selection_system(world);
    });
    schedule.add(Phase::Tick, "routine_walk", |world, _| {
        routine_system(world);
    });
    schedule.add(Phase::Tick, "rolling_check", |world, _| {
        crate::entity_logic::with_streaming(world, |world, s| s.rolling_check(world));
    });
}

/// The plan a routine NPC is on: a live one's current plan, and for an unloaded one the
/// plan current world state gives.
fn plan_of(world: &World, id: u64) -> Option<(String, String)> {
    let s = world.try_resource::<Streaming>()?;
    let entry = s.table().sim.npcs.get(&id)?;
    let routine = s.definitions().routine(&entry.character)?.clone();
    let plan = match s.resolve(id) {
        Resolved::Live(e) => {
            let state = world.get::<RoutineState>(e)?;
            if state.plan == usize::MAX {
                return None;
            }
            state.plan
        }
        Resolved::NotLoaded => {
            let fns = world.try_resource::<SharedLogic>().map(|l| l.0.clone())?;
            routine.plan_now(&holds(world, &fns, &s))
        }
        _ => return None,
    };
    Some((entry.character.clone(), routine.plans.get(plan)?.id.clone()))
}

/// Whether an effect's entity is absent: destroyed, gone, or unknown. The effect does
/// nothing, and this logs the warning (ENG-ENT, Entities that aren't loaded).
fn absent(world: &World, id: u64, effect: &str) -> bool {
    let absent = world
        .try_resource::<Streaming>()
        .is_none_or(|s| !matches!(s.resolve(id), Resolved::Live(_) | Resolved::NotLoaded));
    if absent {
        log::warn!("`{effect}` did nothing: the entity {id:#x} is absent");
    }
    absent
}

/// Registers the query functions and effect types of routines' state: suspension,
/// inertness, the current plan, and the routine refresh (ENG-SIM, Content interface).
pub fn register_npc_logic(logic: &mut LogicRegistry, fns: &mut LogicFns) {
    let mut query = |name: &str, params: Vec<Type>, f: crate::effects::QueryFn| {
        logic.query(name, params, Type::Bool);
        fns.queries.push(f);
    };
    for (name, component) in [("routine_suspended", "suspended"), ("is_inert", "inert")] {
        query(
            name,
            vec![Type::Entity],
            Rc::new(move |world, args| {
                RunValue::Bool(
                    args.first()
                        .and_then(id_of)
                        .is_some_and(|id| read(world, id, component).is_some()),
                )
            }),
        );
    }
    query(
        "on_plan",
        vec![Type::Entity, Type::SubEntry(CHARACTER_KIND.to_owned())],
        Rc::new(|world, args| {
            let (Some(id), Some(RunValue::SubEntry(_, entry, plan))) =
                (args.first().and_then(id_of), args.get(1))
            else {
                return RunValue::Bool(false);
            };
            RunValue::Bool(plan_of(world, id).is_some_and(|(c, p)| c == *entry && p == *plan))
        }),
    );
    let mut effect = |name: &str, f: crate::effects::EffectFn| {
        logic.effect(name, vec![Type::Entity]);
        fns.effects.push(f);
    };
    effect(
        "suspend_routine",
        Rc::new(|args, cx| {
            let Some(id) = args.first().and_then(id_of) else {
                return;
            };
            // Suspending twice is the same as once.
            if read(cx.world, id, "suspended").is_some() {
                return;
            }
            let now = cx
                .world
                .try_resource::<Clock>()
                .map_or(Suspended { day: 0, ms: 0 }, |c| Suspended {
                    day: c.day,
                    ms: c.ms,
                });
            write(cx, id, "suspended", now.to_value());
        }),
    );
    effect(
        "release_routine",
        Rc::new(|args, cx| {
            if let Some(id) = args.first().and_then(id_of)
                && !absent(cx.world, id, "release_routine")
                && read(cx.world, id, "suspended").is_some()
            {
                crate::access::remove(cx, id, "suspended");
            }
        }),
    );
    effect(
        "set_inert",
        Rc::new(|args, cx| {
            let Some(id) = args.first().and_then(id_of) else {
                return;
            };
            if read(cx.world, id, "inert").is_none() && write(cx, id, "inert", Inert {}.to_value())
            {
                // Inertness removes `Engaged` with all its reasons, and its place.
                cx.commands.run(move |world| {
                    let e = world
                        .try_resource::<Streaming>()
                        .and_then(|s| match s.resolve(id) {
                            Resolved::Live(e) => Some(e),
                            _ => None,
                        });
                    if let Some(e) = e {
                        world.remove::<Engaged>(e);
                        world.remove::<FullySimulated>(e);
                    }
                });
            }
        }),
    );
    effect(
        "clear_inert",
        Rc::new(|args, cx| {
            if let Some(id) = args.first().and_then(id_of)
                && !absent(cx.world, id, "clear_inert")
                && read(cx.world, id, "inert").is_some()
            {
                crate::access::remove(cx, id, "inert");
            }
        }),
    );
    effect(
        "refresh_routine",
        Rc::new(|args, cx| {
            let Some(id) = args.first().and_then(id_of) else {
                return;
            };
            if absent(cx.world, id, "refresh_routine") {
                return;
            }
            let e = cx
                .world
                .try_resource::<Streaming>()
                .and_then(|s| match s.resolve(id) {
                    Resolved::Live(e) => Some(e),
                    _ => None,
                });
            // An unloaded NPC needs none: its next derivation reads current world state.
            if let Some(e) = e
                && let Some(mut state) = cx.world.get_mut::<RoutineState>(e)
            {
                state.recheck = true;
            }
        }),
    );
}

/// The derived position a plan-independent read of an NPC's transform gives, as entity
/// access uses it; `None` inside a plan's condition, where the stored position is read.
pub(crate) fn derived_transform(
    world: &World,
    streaming: &Streaming,
    id: u64,
) -> Option<Transform> {
    if streaming.in_plan.get() {
        return None;
    }
    let d = derived_now(world, streaming, id)?;
    let mut t = Transform::from_translation(d.position);
    t.rotation = d.facing;
    Some(t)
}

/// As [`derive_on_plan`], for tests and tools that hold a plan index.
pub fn derived_on(world: &World, streaming: &Streaming, id: u64, plan: usize) -> Option<Derived> {
    let sim = &streaming.table().sim;
    let entry = sim.npcs.get(&id)?;
    let routine = streaming.definitions().routine(&entry.character)?;
    let clock = *world.try_resource::<Clock>()?;
    let settings = *world.try_resource::<ClockSettings>()?;
    derive_on_plan(entry, routine, sim, &clock, &settings, plan)
}

#[cfg(test)]
pub(crate) mod tests;
