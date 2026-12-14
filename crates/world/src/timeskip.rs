//! The time skip (ENG-SIM, Time skip): the clock jumps forward in one step, live NPCs are
//! teleported to where their routines place them, and every listed unloaded NPC is derived
//! once, in slices.

use std::collections::VecDeque;
use std::rc::Rc;

use mudwright_content::{LogicRegistry, RunValue, Type};
use mudwright_ecs::{Entity, Phase, ScheduleBuilder, Transform, World};

use crate::clock::{Clock, ClockSettings, MS_PER_HOUR, MS_PER_MINUTE};
use crate::effects::LogicFns;
use crate::entity_logic::with_streaming;
use crate::npc::{Engaged, Inert, RoutineState, Suspended, derive_any};
use crate::stream::{Persistent, Resolved, SETTLE_PER_TICK, Streaming};

/// One time skip, sent in the tick the clock moves, before its slices begin: a game system
/// reads the new clock and the NPCs' positions from before the skip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeSkipped {
    /// The clock time skipped, in clock milliseconds.
    pub ms: u64,
}

/// The time skips waiting and settling.
#[derive(Debug, Clone, Default)]
pub struct TimeSkips {
    /// Skips queued, in clock milliseconds; one that runs while another settles waits.
    waiting: VecDeque<u64>,
    /// The live NPCs the settling skip still has to move (step 2).
    moving: VecDeque<u64>,
    /// The listed NPCs it still has to derive (step 3); `None` until step 2 is done.
    listed: Option<VecDeque<u64>>,
    /// Whether a skip's slices are still running.
    settling: bool,
}

impl TimeSkips {
    /// Whether a time skip waits or its slices are still running.
    pub fn settling(&self) -> bool {
        self.settling || !self.waiting.is_empty()
    }
}

/// Queues a time skip of clock milliseconds; a skip of no time does nothing.
pub fn skip_time(world: &World, ms: u64) {
    if ms > 0
        && let Some(mut skips) = world.try_resource_mut::<TimeSkips>()
    {
        skips.waiting.push_back(ms);
    }
}

/// At the tick boundary, after the clock's own advance: starts the next waiting skip once
/// none is settling. It moves the clock and sends the event; its slices start after the
/// tick's systems.
fn start_skip(world: &mut World) {
    let ms = {
        let Some(mut skips) = world.try_resource_mut::<TimeSkips>() else {
            return;
        };
        if skips.settling {
            return;
        }
        let Some(ms) = skips.waiting.pop_front() else {
            return;
        };
        skips.settling = true;
        ms
    };
    if let (Some(settings), Some(mut clock)) = (
        world.try_resource::<ClockSettings>().map(|s| *s),
        world.try_resource_mut::<Clock>(),
    ) {
        clock.add_ms(ms, &settings);
    }
    world.send_event(TimeSkipped { ms });
    let moving = following(world);
    if let Some(mut skips) = world.try_resource_mut::<TimeSkips>() {
        skips.moving = moving.into();
        skips.listed = None;
    }
}

/// The live NPCs that follow their routines, in ID order: not suspended, inert, or engaged.
fn following(world: &World) -> Vec<u64> {
    let mut ids: Vec<u64> = world
        .query::<(Entity, &Persistent, &RoutineState)>()
        .filter(|(e, ..)| {
            !world.has::<Suspended>(*e) && !world.has::<Inert>(*e) && !world.has::<Engaged>(*e)
        })
        .map(|(_, p, _)| p.0)
        .collect();
    ids.sort_unstable();
    ids
}

/// Moves every live NPC that follows its routine to where the routine places it at the
/// clock's time, at once, as a time skip moves live NPCs; the clock doesn't move. A play
/// test does this in its first tick (ENG-EDIT, The edit-mode world). Needs the streaming
/// state lent.
pub fn place_live_npcs(world: &mut World) {
    for id in following(world) {
        move_live(world, id);
    }
}

/// Moves one live NPC to its derived position as a teleport, or stores it there if that
/// lies in an unloaded area.
fn move_live(world: &mut World, id: u64) {
    let placed = {
        let Some(s) = world.try_resource::<Streaming>() else {
            return;
        };
        if !matches!(s.resolve(id), Resolved::Live(_)) {
            return;
        }
        derive_any(world, &s, id).map(|d| {
            let area = if d.at_rest {
                d.marker_area.clone()
            } else {
                s.nearest_area(d.position)
                    .unwrap_or_else(|| d.marker_area.clone())
            };
            let loaded = s.is_loaded(&area);
            (d, area, loaded)
        })
    };
    let Some((d, area, loaded)) = placed else {
        return;
    };
    let mut t = Transform::from_translation(d.position);
    t.rotation = d.facing;
    with_streaming(world, |world, s| {
        let Some(e) = s.entities.get(&id).copied() else {
            return;
        };
        if loaded {
            world.teleport(e, t);
            // Placed afresh: at its marker, its activity starts in the loop.
            if let Some(mut state) = world.get_mut::<RoutineState>(e) {
                state.recheck = true;
                state.placed = true;
                state.doing = None;
            }
            s.recheck(world, id, None);
        } else {
            s.store_at(world, id, &area, t);
        }
    });
}

/// The next NPC a settling skip handles: a live one to move (`true`), else a listed one to
/// derive; the listed NPCs are read once the live ones are done.
fn next_to_settle(world: &World) -> Option<(u64, bool)> {
    let mut skips = world.try_resource_mut::<TimeSkips>()?;
    if let Some(id) = skips.moving.pop_front() {
        return Some((id, true));
    }
    if skips.listed.is_none() {
        let listed = world
            .try_resource::<Streaming>()
            .map(|s| s.listed())
            .unwrap_or_default();
        skips.listed = Some(listed.into());
    }
    skips.listed.as_mut()?.pop_front().map(|id| (id, false))
}

/// One slice of a settling skip, after the tick's systems: moves live NPCs (step 2), then
/// derives the listed NPCs, each arriving if it is near (step 3), up to
/// [`SETTLE_PER_TICK`] together.
fn settle_slice(world: &mut World) {
    if !world
        .try_resource::<TimeSkips>()
        .is_some_and(|s| s.settling)
    {
        return;
    }
    for _ in 0..SETTLE_PER_TICK {
        match next_to_settle(world) {
            Some((id, true)) => move_live(world, id),
            Some((id, false)) => {
                with_streaming(world, |world, s| s.arrive_if_near(world, id));
            }
            None => break,
        }
    }
    if let Some(mut skips) = world.try_resource_mut::<TimeSkips>()
        && skips.moving.is_empty()
        && skips.listed.as_ref().is_some_and(VecDeque::is_empty)
    {
        skips.settling = false;
    }
}

/// Registers the time skip's event.
pub fn register_time_skip_event(world: &mut World) {
    world.register_event::<TimeSkipped>("time_skipped");
}

/// Registers the time skip: its state and its systems. A skip starts at a tick boundary,
/// after the clock's own advance, and its slices run after the tick's systems, so those
/// read the event with the NPCs where they were. It needs the clock and the simulation
/// registered.
pub fn register_time_skip(world: &mut World, schedule: &mut ScheduleBuilder) {
    world.insert_resource(TimeSkips::default());
    schedule
        .add(Phase::PreTick, "time_skip", |world, _| start_skip(world))
        .after("advance_clock");
    schedule.add(Phase::PostTick, "time_skip_settle", |world, _| {
        settle_slice(world);
    });
}

/// Registers `advance_clock(hours, minutes)` and `time_skip_settling()`.
pub fn register_time_skip_logic(logic: &mut LogicRegistry, fns: &mut LogicFns) {
    logic.query("time_skip_settling", Vec::new(), Type::Bool);
    fns.queries.push(Rc::new(|world, _| {
        RunValue::Bool(
            world
                .try_resource::<TimeSkips>()
                .is_some_and(|s| s.settling()),
        )
    }));
    logic.effect("advance_clock", vec![Type::Amount, Type::Amount]);
    fns.effects.push(Rc::new(|args, cx| {
        // A computed amount below 0 skips nothing, with a warning; a huge one saturates.
        let part = |i: usize| match args.get(i) {
            Some(RunValue::Int(n)) => u64::try_from(*n).unwrap_or_else(|_| {
                log::warn!("`advance_clock` got the negative amount {n}; it counts as 0");
                0
            }),
            _ => 0,
        };
        let ms = part(0)
            .saturating_mul(MS_PER_HOUR)
            .saturating_add(part(1).saturating_mul(MS_PER_MINUTE));
        skip_time(cx.world, ms);
    }));
}

#[cfg(test)]
mod tests;
