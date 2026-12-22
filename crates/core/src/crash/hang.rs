//! Hang detection (ENG-DIAG, Crash reports): the crash helper samples the game's frame signal
//! and decides when the main thread has finished no frame for long enough to report a hang.

use std::time::Duration;

/// How long the main thread may finish no frame before it counts as hung.
const HANG_AFTER: Duration = Duration::from_secs(10);
/// The same once the game panics, counted from the panic. The panic's own report says why the
/// frames stopped, and resolving its backtrace can take over 10 s in a development build, so
/// only a panic that got stuck before the process ended is a hang.
const PANIC_HANG_AFTER: Duration = Duration::from_secs(60);

/// How long the main thread may finish no frame, by whether a panic is being reported.
pub(super) fn limit(panicking: bool) -> Duration {
    if panicking {
        PANIC_HANG_AFTER
    } else {
        HANG_AFTER
    }
}

/// A clock that moves this much further than expected between two samples restarts the
/// count, as after the system resumes from suspend.
const JUMP: Duration = Duration::from_secs(10);
/// How often the helper samples.
pub(super) const SAMPLE_EVERY: Duration = Duration::from_millis(100);

/// One sample of the game and the clocks.
#[derive(Clone, Copy, Debug)]
pub(super) struct Sample {
    /// The monotonic clock.
    pub mono: Duration,
    /// The wall clock, since the epoch.
    pub wall: Duration,
    /// The frames the game finished.
    pub frames: u64,
    /// Whether a native message box is open.
    pub paused: bool,
    /// Whether a panic is being reported.
    pub panicking: bool,
}

/// The watch over the frame signal.
#[derive(Debug, Default)]
pub(super) struct Watch {
    /// The frames at the last sample.
    frames: u64,
    /// When the count of the current stall started, on the monotonic clock.
    since: Duration,
    /// The previous sample's clocks.
    last: Option<(Duration, Duration)>,
    /// Whether this stall was reported; a finished frame arms the watch again.
    reported: bool,
    /// Whether a panic was being reported at the last sample.
    panicking: bool,
}

impl Watch {
    /// Takes a sample; returns whether a hang is due now. The watch counts from the first
    /// finished frame, at most once per stall.
    pub(super) fn sample(&mut self, s: Sample) -> bool {
        let jumped = self.last.is_some_and(|(mono, wall)| {
            let mono_step = s.mono.saturating_sub(mono);
            let wall_step = if s.wall >= wall {
                s.wall - wall
            } else {
                // A wall clock set back is a jump too.
                return true;
            };
            mono_step > JUMP || wall_step.abs_diff(mono_step) > JUMP
        });
        self.last = Some((s.mono, s.wall));
        if s.frames != self.frames {
            self.frames = s.frames;
            self.reported = false;
            self.since = s.mono;
            return false;
        }
        let panicked = s.panicking && !self.panicking;
        self.panicking = s.panicking;
        if s.frames == 0 || s.paused || jumped || panicked {
            self.since = s.mono;
            return false;
        }
        if self.reported || s.mono.saturating_sub(self.since) < limit(s.panicking) {
            return false;
        }
        self.reported = true;
        true
    }

    /// Starts the count again, as when a debugger is attached at the moment a hang is due.
    pub(super) fn restart(&mut self, mono: Duration) {
        self.since = mono;
        self.reported = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPOCH: Duration = Duration::from_secs(1_800_000_000);

    /// Samples every 100 ms from `from` to `to` seconds, with the frames, pause, and a wall
    /// clock that runs `wall_ahead` ahead of the monotonic one; returns the seconds at which
    /// a hang was due.
    fn run(
        watch: &mut Watch,
        (from, to): (f64, f64),
        frames: impl Fn(f64) -> u64,
        paused: impl Fn(f64) -> bool,
        wall_ahead: impl Fn(f64) -> f64,
    ) -> Vec<f64> {
        let mut due = Vec::new();
        let steps = ((to - from) * 10.0).round() as u64;
        for i in 0..=steps {
            let t = from + i as f64 / 10.0;
            let sample = Sample {
                mono: Duration::from_secs_f64(t),
                wall: EPOCH + Duration::from_secs_f64(t + wall_ahead(t)),
                frames: frames(t),
                paused: paused(t),
                panicking: false,
            };
            if watch.sample(sample) {
                due.push((t * 10.0).round() / 10.0);
            }
        }
        due
    }

    fn running_until(stall: f64) -> impl Fn(f64) -> u64 {
        move |t| (t.min(stall) * 60.0) as u64 + 1
    }

    // req: ENG-DIAG-002
    #[test]
    fn a_35_s_stall_is_one_hang_10_s_after_the_last_frame() {
        let mut watch = Watch::default();
        let frames = |t: f64| {
            if t < 5.0 || t >= 40.0 {
                (t * 60.0) as u64 + 1
            } else {
                301
            }
        };
        let due = run(&mut watch, (0.0, 60.0), frames, |_| false, |_| 0.0);
        assert_eq!(due.len(), 1, "{due:?}");
        assert!(due[0] >= 15.0 && due[0] <= 15.2, "{due:?}");
    }

    // req: ENG-DIAG-002
    #[test]
    fn a_second_stall_after_a_frame_is_reported_again() {
        let mut watch = Watch::default();
        let frames = |t: f64| match t {
            t if t < 1.0 => 1,
            t if t < 12.0 => 2,
            t if t < 13.0 => 3,
            _ => 4,
        };
        let due = run(&mut watch, (0.0, 30.0), frames, |_| false, |_| 0.0);
        assert_eq!(due, [11.0, 23.0]);
    }

    // req: ENG-DIAG-002
    #[test]
    fn nothing_counts_before_the_first_frame() {
        let mut watch = Watch::default();
        assert!(run(&mut watch, (0.0, 30.0), |_| 0, |_| false, |_| 0.0).is_empty());
    }

    // req: ENG-DIAG-002
    #[test]
    fn time_while_a_message_box_is_open_does_not_count() {
        let mut watch = Watch::default();
        let paused = |t: f64| (2.0..17.0).contains(&t);
        // The box opens at 2 s and is held 15 s; frames stop meanwhile and for 5 s after.
        let due = run(&mut watch, (0.0, 22.0), running_until(2.0), paused, |_| 0.0);
        assert!(due.is_empty(), "{due:?}");
        // Without the box, the same stall is a hang.
        let mut watch = Watch::default();
        let due = run(
            &mut watch,
            (0.0, 22.0),
            running_until(2.0),
            |_| false,
            |_| 0.0,
        );
        assert_eq!(due, [12.0]);
    }

    // req: ENG-DIAG-002
    #[test]
    fn a_60_s_suspend_restarts_the_count() {
        // Linux: the monotonic clock stops while suspended, the wall clock jumps 60 s.
        let mut watch = Watch::default();
        let mut due = run(
            &mut watch,
            (0.0, 9.0),
            running_until(2.0),
            |_| false,
            |_| 0.0,
        );
        due.extend(run(
            &mut watch,
            (9.1, 12.0),
            running_until(2.0),
            |_| false,
            |_| 60.0,
        ));
        due.extend(run(
            &mut watch,
            (12.1, 15.0),
            |t| running_until(2.0)(t) + (t > 12.0) as u64 * 1000,
            |_| false,
            |_| 60.0,
        ));
        assert!(due.is_empty(), "{due:?}");

        // Windows: both clocks run on, 60 s between two samples.
        let mut watch = Watch::default();
        let mut due = run(
            &mut watch,
            (0.0, 9.0),
            running_until(2.0),
            |_| false,
            |_| 0.0,
        );
        due.extend(run(
            &mut watch,
            (69.0, 69.5),
            running_until(2.0),
            |_| false,
            |_| 0.0,
        ));
        due.extend(run(
            &mut watch,
            (69.6, 70.0),
            |t| t as u64 * 100,
            |_| false,
            |_| 0.0,
        ));
        assert!(due.is_empty(), "{due:?}");
    }

    // req: ENG-DIAG-002
    #[test]
    fn a_panic_is_a_hang_only_if_it_is_stuck_for_60_s() {
        let mut watch = Watch::default();
        // The last frame at 0 s, a panic at 7 s that never ends the process.
        let due: Vec<u64> = (0..=1_500)
            .filter(|i| {
                let t = Duration::from_millis(i * 100);
                watch.sample(Sample {
                    mono: t,
                    wall: EPOCH + t,
                    frames: 1,
                    paused: false,
                    panicking: t >= Duration::from_secs(7),
                })
            })
            .collect();
        assert_eq!(due, [670], "once, 60 s after the panic");
    }

    #[test]
    fn a_restart_after_a_due_hang_counts_10_s_again() {
        let mut watch = Watch::default();
        let mut due = run(
            &mut watch,
            (0.0, 11.0),
            running_until(0.5),
            |_| false,
            |_| 0.0,
        );
        assert_eq!(due, [10.5]);
        watch.restart(Duration::from_secs_f64(10.5));
        due = run(
            &mut watch,
            (11.1, 25.0),
            running_until(0.5),
            |_| false,
            |_| 0.0,
        );
        assert_eq!(due, [20.5]);
    }
}
