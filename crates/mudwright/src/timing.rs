//! Tick timing: the game's timing settings and the accumulator that turns frame times into
//! ticks (ENG-LOOP, Tick timing; ENG-ARCH, Main loop and timing). Every time is in integer
//! nanoseconds.

use std::time::Duration;

use mudwright_platform::FrameCap;

const SECOND: u64 = 1_000_000_000;

/// The timing settings a game sets at registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickSettings {
    rate: u32,
    max_ticks: u32,
    tolerance: u64,
    tick: u64,
}

impl Default for TickSettings {
    fn default() -> Self {
        Self::new(60, 4, Duration::from_micros(200))
    }
}

impl TickSettings {
    /// The settings, checked: invalid timing settings are a bug and panic, naming the
    /// values (ENG-LOOP-026).
    pub fn new(rate: u32, max_ticks: u32, tolerance: Duration) -> Self {
        assert!(rate > 0, "invalid timing settings: a tick rate of {rate}");
        assert!(
            max_ticks >= 1,
            "invalid timing settings: a maximum of {max_ticks} ticks per frame"
        );
        let tick = (SECOND + u64::from(rate) / 2) / u64::from(rate);
        let tolerance = u64::try_from(tolerance.as_nanos()).unwrap_or(u64::MAX);
        assert!(
            tolerance.saturating_mul(2) < tick,
            "invalid timing settings: a snapping tolerance of {tolerance} ns is not under half a tick of {tick} ns"
        );
        // rate / hidden cap + 1 <= max, as whole numbers.
        let hidden = match FrameCap::HIDDEN {
            FrameCap::Fps(fps) => fps,
            FrameCap::Unlimited => 1,
        };
        assert!(
            u64::from(rate) + u64::from(hidden) <= u64::from(max_ticks) * u64::from(hidden),
            "invalid timing settings: a tick rate of {rate} with a maximum of {max_ticks} ticks \
             per frame can't keep game time at real time at the hidden frame cap of {hidden} fps"
        );
        Self {
            rate,
            max_ticks,
            tolerance,
            tick,
        }
    }

    /// Ticks per second.
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// The maximum ticks per frame.
    pub fn max_ticks(&self) -> u32 {
        self.max_ticks
    }

    /// The snapping tolerance in nanoseconds.
    pub fn tolerance_ns(&self) -> u64 {
        self.tolerance
    }

    /// The tick length in nanoseconds: one second divided by the rate, rounded.
    pub fn tick_ns(&self) -> u64 {
        self.tick
    }

    /// The tick length.
    pub fn tick(&self) -> Duration {
        Duration::from_nanos(self.tick)
    }
}

/// Turns frame times into ticks (ENG-LOOP, Accumulator).
#[derive(Debug, Clone)]
pub struct Accumulator {
    settings: TickSettings,
    accumulated: u64,
    carry: i64,
    factor: f32,
    carry_applied: bool,
}

impl Accumulator {
    /// An empty accumulator with an interpolation factor of 0.
    pub fn new(settings: TickSettings) -> Self {
        Self {
            settings,
            accumulated: 0,
            carry: 0,
            factor: 0.0,
            carry_applied: false,
        }
    }

    /// The settings.
    pub fn settings(&self) -> TickSettings {
        self.settings
    }

    /// A frame in a state that runs ticks: snaps the frame time, applies the carry, adds
    /// it, and returns the ticks to run, at most the maximum (whole ticks beyond it are
    /// dropped, ENG-ARCH-003).
    pub fn advance(&mut self, frame: Duration) -> u32 {
        let t = u64::try_from(frame.as_nanos()).unwrap_or(u64::MAX);
        let tick = self.settings.tick;
        let max = u64::from(self.settings.max_ticks);
        let n = ((t + tick / 2) / tick).clamp(1, max);
        let whole = n * tick;
        let diff = t as i128 - whole as i128;
        self.carry_applied = false;
        let snapped = if diff.unsigned_abs() <= u128::from(self.settings.tolerance) {
            let mut snapped = whole as i128;
            if self.carry.unsigned_abs() * 2 >= tick {
                snapped += i128::from(self.carry);
                self.carry = 0;
                self.carry_applied = true;
            }
            self.carry += diff as i64;
            // A snapping frame's time is at least one tick and the applied carry is under
            // one tick, so this stays positive.
            snapped.max(0) as u64
        } else {
            t
        };
        self.accumulated = self.accumulated.saturating_add(snapped);
        let due = self.accumulated / tick;
        let ticks = if due > max {
            self.accumulated %= tick;
            max
        } else {
            self.accumulated -= due * tick;
            due
        };
        self.factor = self.accumulated as f32 / tick as f32;
        ticks as u32
    }

    /// An entry frame (ENG-LOOP, Accumulator): clears the carry and sets the accumulator
    /// to the interpolation factor times one tick, at most one tick minus 1 ns. The frame
    /// time is discarded and no tick runs.
    pub fn enter(&mut self) {
        self.carry = 0;
        let tick = self.settings.tick;
        self.accumulated = ((f64::from(self.factor) * tick as f64) as u64).min(tick - 1);
    }

    /// After a stepped tick: the frame draws that tick's result.
    pub fn stepped(&mut self) {
        self.factor = 1.0;
    }

    /// The world was unloaded: the interpolation factor starts again at 0.
    pub fn reset(&mut self) {
        self.accumulated = 0;
        self.carry = 0;
        self.factor = 0.0;
    }

    /// The interpolation factor, 0 to 1. Frames that run no ticks leave it unchanged.
    pub fn factor(&self) -> f32 {
        self.factor
    }

    /// The time in the accumulator, in nanoseconds.
    pub fn accumulated_ns(&self) -> u64 {
        self.accumulated
    }

    /// Whether the latest frame moved the carry into the accumulator.
    pub fn carry_applied(&self) -> bool {
        self.carry_applied
    }

    /// The carry, in nanoseconds.
    pub fn carry_ns(&self) -> i64 {
        self.carry
    }
}

#[cfg(test)]
mod tests;
