//! The frame cap and the frame pacing on the CPU side (ENG-PLAT, Timing).

use std::time::{Duration, Instant};

/// A frame cap: unlimited, or a rate in frames per second.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum FrameCap {
    /// No cap; the default, with vsync on.
    #[default]
    Unlimited,
    /// A rate from [`FrameCap::MIN`] to [`FrameCap::MAX`] frames per second.
    Fps(u32),
}

impl FrameCap {
    /// The lowest custom cap.
    pub const MIN: u32 = 20;
    /// The highest custom cap.
    pub const MAX: u32 = 500;
    /// The settings' presets besides unlimited.
    pub const PRESETS: [u32; 4] = [30, 60, 120, 144];
    /// The cap while the window is hidden, which overrides the player's (ENG-PLAT-007).
    pub const HIDDEN: Self = Self::Fps(20);

    /// The cap for a value as the setting and `--frame-cap` take it: 0 for unlimited, or
    /// 20 to 500; `None` outside that.
    pub fn from_value(fps: u32) -> Option<Self> {
        match fps {
            0 => Some(Self::Unlimited),
            Self::MIN..=Self::MAX => Some(Self::Fps(fps)),
            _ => None,
        }
    }

    /// The value as the setting stores it, 0 for unlimited.
    pub fn value(self) -> u32 {
        match self {
            Self::Unlimited => 0,
            Self::Fps(fps) => fps,
        }
    }

    /// The frame period, or `None` when unlimited.
    pub fn period(self) -> Option<Duration> {
        match self {
            Self::Unlimited => None,
            Self::Fps(fps) => Some(Duration::from_nanos(
                (1_000_000_000 + u64::from(fps) / 2) / u64::from(fps),
            )),
        }
    }

    /// The cap in force: the hidden frame cap while the window is hidden, this one otherwise.
    pub fn effective(self, hidden: bool) -> Self {
        if hidden { Self::HIDDEN } else { self }
    }
}

/// Computes each frame's target end time. Each target is the previous target plus the
/// frame period, so wake-up delays don't add up; a frame that ends after its target starts
/// the next target from its own end.
#[derive(Debug, Clone, Default)]
pub struct FramePacer {
    period: Option<Duration>,
    target: Option<Instant>,
}

impl FramePacer {
    /// A pacer with no frame ended yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Called when a frame's work ends at `now`: the instant to wait until with the precise
    /// sleep, or `None` if the frame is late or the cap is unlimited. A changed cap starts
    /// afresh from `now`.
    pub fn end_frame(&mut self, now: Instant, cap: FrameCap) -> Option<Instant> {
        let period = cap.period();
        if period != self.period {
            self.period = period;
            self.target = None;
        }
        let period = period?;
        match self.target {
            Some(target) if now <= target => {
                self.target = Some(target + period);
                Some(target)
            }
            _ => {
                self.target = Some(now + period);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_take_0_or_20_to_500() {
        assert_eq!(FrameCap::from_value(0), Some(FrameCap::Unlimited));
        assert_eq!(FrameCap::from_value(19), None);
        assert_eq!(FrameCap::from_value(20), Some(FrameCap::Fps(20)));
        assert_eq!(FrameCap::from_value(500), Some(FrameCap::Fps(500)));
        assert_eq!(FrameCap::from_value(501), None);
        assert_eq!(FrameCap::Fps(144).effective(true), FrameCap::HIDDEN);
        assert_eq!(FrameCap::Unlimited.effective(true), FrameCap::HIDDEN);
    }

    /// Simulates `frames` frames whose work takes `work(i)` and whose sleep wakes `late(i)`
    /// after the requested instant, returning the frame times.
    fn simulate(
        cap: FrameCap,
        frames: usize,
        work: impl Fn(usize) -> Duration,
        late: impl Fn(usize) -> Duration,
    ) -> (Vec<Duration>, Vec<bool>) {
        let mut pacer = FramePacer::new();
        let start = Instant::now();
        let mut now = start;
        let mut frame_start = start;
        let mut times = Vec::new();
        let mut on_time = Vec::new();
        for i in 0..frames {
            now += work(i);
            match pacer.end_frame(now, cap) {
                Some(until) => {
                    now = until + late(i);
                    on_time.push(true);
                }
                None => on_time.push(false),
            }
            times.push(now - frame_start);
            frame_start = now;
        }
        (times, on_time)
    }

    fn ms(d: Duration) -> f64 {
        d.as_secs_f64() * 1000.0
    }

    // req: ENG-PLAT-025
    #[test]
    fn a_cap_of_60_paces_frames_at_16_67_ms() {
        // Work of 4 to 9 ms, and a sleep that wakes up to 0.3 ms late.
        let (times, on_time) = simulate(
            FrameCap::Fps(60),
            601,
            |i| Duration::from_micros(4_000 + (i as u64 * 7_919) % 5_000),
            |i| Duration::from_micros((i as u64 * 104_729) % 300),
        );
        let times = &times[1..];
        let mean = times.iter().map(|&t| ms(t)).sum::<f64>() / times.len() as f64;
        assert!((mean - 16.67).abs() <= 0.1, "mean {mean}");
        for (t, &ok) in times.iter().zip(&on_time[1..]) {
            if ok {
                assert!((ms(*t) - 16.67).abs() <= 1.0, "{t:?}");
            }
        }
    }

    // req: ENG-PLAT-025
    #[test]
    fn a_late_frame_restarts_the_targets_from_its_end() {
        let (times, on_time) = simulate(
            FrameCap::Fps(30),
            601,
            |i| Duration::from_millis(if i % 100 == 50 { 50 } else { 5 }),
            |_| Duration::ZERO,
        );
        let times = &times[1..];
        let mean = times.iter().map(|&t| ms(t)).sum::<f64>() / times.len() as f64;
        // Six frames of 50 ms raise the mean by about 0.17 ms over 33.33 ms.
        assert!((mean - 33.33).abs() <= 0.2, "mean {mean}");
        // The frame after a late one (frame 50, its time at index 49 here) waits a full
        // period from the late frame's end, not a shortened one.
        assert!(!on_time[50] && on_time[51]);
        assert!((ms(times[50]) - 33.33).abs() <= 0.01, "{:?}", times[50]);
    }

    #[test]
    fn unlimited_never_waits() {
        let mut pacer = FramePacer::new();
        let now = Instant::now();
        assert_eq!(pacer.end_frame(now, FrameCap::Unlimited), None);
        assert_eq!(
            pacer.end_frame(now + Duration::from_millis(1), FrameCap::Unlimited),
            None
        );
    }
}
