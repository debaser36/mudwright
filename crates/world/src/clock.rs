//! The in-game clock (ENG-SIM, In-game clock): a day counter and a time of day in world
//! state, advanced once per tick in integers so it can't drift across frame rates.

use std::rc::Rc;

use mudwright_content::{LogicRegistry, RunValue, Type};
use mudwright_core::serial_struct;
use mudwright_ecs::{Phase, ScheduleBuilder, World};

use crate::effects::LogicFns;

/// Clock milliseconds in a clock minute.
pub const MS_PER_MINUTE: u64 = 60_000;
/// Clock milliseconds in a clock hour.
pub const MS_PER_HOUR: u64 = 60 * MS_PER_MINUTE;

serial_struct! {
    /// The clock, as world state holds and saves it under the name `clock`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Clock {
        /// The day counter.
        pub day: u64,
        /// Clock milliseconds into the day.
        pub ms: u64,
        /// The remainder of the last tick's division, carried to the next tick.
        pub carry: u32,
    }
}

/// What the game sets at registration: the day length, the clock rate, and where a new
/// game's clock starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockSettings {
    /// Clock hours in a day.
    pub hours: u32,
    /// Clock seconds per real second.
    pub rate: u32,
    /// Ticks per real second.
    pub tick_rate: u32,
    /// The day a new game starts at.
    pub start_day: u64,
    /// The time a new game starts at, in clock minutes into the day.
    pub start_minutes: u32,
}

impl Default for ClockSettings {
    /// A 24-hour day at 30 clock seconds per real second, so a day lasts 48 real minutes;
    /// a new game starts on day 1 at 08:00.
    fn default() -> Self {
        Self {
            hours: 24,
            rate: 30,
            tick_rate: 60,
            start_day: 1,
            start_minutes: 8 * 60,
        }
    }
}

impl ClockSettings {
    /// Clock milliseconds in a day.
    pub fn day_ms(&self) -> u64 {
        u64::from(self.hours) * MS_PER_HOUR
    }

    /// The clock a new game starts with.
    pub fn start(&self) -> Clock {
        Clock {
            day: self.start_day,
            ms: (u64::from(self.start_minutes) * MS_PER_MINUTE) % self.day_ms(),
            carry: 0,
        }
    }
}

impl Clock {
    /// The hour of the day.
    pub fn hour(&self) -> u64 {
        self.ms / MS_PER_HOUR
    }

    /// The minute of the hour.
    pub fn minute(&self) -> u64 {
        self.ms % MS_PER_HOUR / MS_PER_MINUTE
    }

    /// Clock minutes into the day.
    pub fn minutes_of_day(&self) -> u64 {
        self.ms / MS_PER_MINUTE
    }

    /// The time of day as a fraction of a day, which rendering reads for the day-night
    /// cycle.
    pub fn day_fraction(&self, settings: &ClockSettings) -> f32 {
        self.ms as f32 / settings.day_ms() as f32
    }

    /// Moves the clock forward by clock milliseconds, into the following days.
    pub fn add_ms(&mut self, ms: u64, settings: &ClockSettings) {
        let total = self.ms.saturating_add(ms);
        self.day = self.day.saturating_add(total / settings.day_ms());
        self.ms = total % settings.day_ms();
    }

    /// One tick: adds the clock rate times 1,000 clock milliseconds divided by the tick
    /// rate; the whole quotient advances the clock, and the remainder is carried.
    pub fn tick(&mut self, settings: &ClockSettings) {
        let total = u64::from(settings.rate) * 1000 + u64::from(self.carry);
        let tick_rate = u64::from(settings.tick_rate);
        self.carry = u32::try_from(total % tick_rate).unwrap_or(0);
        self.add_ms(total / tick_rate, settings);
    }
}

/// Registers the clock: its settings, its world-state resource under the name `clock`, and
/// the pre-tick system that advances it once per tick (ENG-SIM-001).
///
/// # Panics
///
/// For a day length, a clock rate, or a tick rate of 0, naming the value: a clock that
/// can't run is a bug in the game's registration (ENG-SIM-003).
pub fn register_clock(world: &mut World, schedule: &mut ScheduleBuilder, settings: ClockSettings) {
    assert!(
        settings.hours > 0,
        "the clock's day length is 0 hours; it must be at least 1"
    );
    assert!(
        settings.rate > 0,
        "the clock rate is 0; it must be at least 1 clock second per real second"
    );
    assert!(
        settings.tick_rate > 0,
        "the clock's tick rate is 0; it must be at least 1"
    );
    world.register_serial_resource("clock", settings.start());
    world.insert_resource(settings);
    schedule.add(Phase::PreTick, "advance_clock", |world, _| {
        let settings = *world.resource::<ClockSettings>();
        world.resource_mut::<Clock>().tick(&settings);
    });
}

/// Sets the clock to where a new game starts.
pub fn reset_clock(world: &World) {
    if let (Some(settings), Some(mut clock)) = (
        world.try_resource::<ClockSettings>(),
        world.try_resource_mut::<Clock>(),
    ) {
        *clock = settings.start();
    }
}

/// The test hook that changes the clock rate during a run, which is how accelerated tests
/// run a day in seconds (ENG-SIM-004). Nothing else changes the rate.
///
/// # Panics
///
/// For a rate of 0.
pub fn set_clock_rate_hook(world: &World, rate: u32) {
    assert!(rate > 0, "the clock rate is 0; it must be at least 1");
    world.resource_mut::<ClockSettings>().rate = rate;
}

/// Registers the clock's query functions: `day()`, `hour()`, and `minute()`.
pub fn register_clock_logic(logic: &mut LogicRegistry, fns: &mut LogicFns) {
    let read = |f: fn(&Clock) -> u64| -> crate::effects::QueryFn {
        Rc::new(move |world: &World, _: &[RunValue]| {
            let v = world.try_resource::<Clock>().map_or(0, |c| f(&c));
            RunValue::Int(i64::try_from(v).unwrap_or(i64::MAX))
        })
    };
    for (name, f) in [
        ("day", (|c: &Clock| c.day) as fn(&Clock) -> u64),
        ("hour", Clock::hour),
        ("minute", Clock::minute),
    ] {
        logic.query(name, Vec::new(), Type::Int);
        fns.queries.push(read(f));
    }
}

#[cfg(test)]
mod tests;
