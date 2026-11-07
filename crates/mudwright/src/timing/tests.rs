use std::panic::catch_unwind;

use super::*;

/// A small seeded generator, so jittered runs are reproducible.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// Uniform in `-range..=range`.
    fn jitter(&mut self, range: i64) -> i64 {
        (self.next() % (2 * range as u64 + 1)) as i64 - range
    }
}

const TICK: u64 = 16_666_667;
const MS_TENTH: i64 = 100_000;

fn ns(n: i64) -> Duration {
    Duration::from_nanos(n as u64)
}

/// Game time, in nanoseconds, after `ticks` ticks with `acc` left.
fn game(ticks: u64, acc: &Accumulator) -> i128 {
    i128::from(ticks) * i128::from(TICK) + i128::from(acc.accumulated_ns())
}

// req: ENG-LOOP-001
#[test]
fn the_tick_length_is_one_second_over_the_rate_rounded() {
    assert_eq!(
        TickSettings::new(30, 4, Duration::ZERO).tick_ns(),
        33_333_333
    );
    assert_eq!(TickSettings::default().tick_ns(), 16_666_667);
    assert_eq!(TickSettings::default().rate(), 60);
}

// req: ENG-LOOP-026
#[test]
fn invalid_timing_settings_panic_naming_the_values() {
    let tolerance = Duration::from_micros(200);
    let cases: [(u32, u32, Duration, &str); 5] = [
        (60, 4, Duration::from_nanos(8_333_334), "8333334 ns"),
        (0, 4, tolerance, "tick rate of 0"),
        (60, 0, tolerance, "maximum of 0"),
        (90, 4, tolerance, "tick rate of 90 with a maximum of 4"),
        (61, 4, tolerance, "tick rate of 61 with a maximum of 4"),
    ];
    for (rate, max, tol, text) in cases {
        let message = catch_unwind(|| TickSettings::new(rate, max, tol))
            .expect_err("invalid settings panic")
            .downcast::<String>()
            .map(|s| *s)
            .unwrap_or_default();
        assert!(message.contains(text), "{message}");
    }
    let ok = TickSettings::new(60, 4, tolerance);
    assert_eq!((ok.max_ticks(), ok.tolerance_ns()), (4, 200_000));
}

// req: ENG-ARCH-003
#[test]
fn a_stall_runs_the_maximum_and_keeps_the_fraction() {
    let mut acc = Accumulator::new(TickSettings::default());
    let stall = Duration::from_nanos(TICK * 60 + TICK / 2);
    assert_eq!(acc.advance(stall), 4);
    let left = acc.accumulated_ns() as f64 / TICK as f64;
    assert!((left - 0.5).abs() <= 0.02, "{left}");
    assert_eq!(acc.advance(Duration::from_micros(16_700)), 1);
    let left = acc.accumulated_ns() as f64 / TICK as f64;
    assert!((left - 0.5).abs() <= 0.02, "{left}");
}

// req: ENG-ARCH-026
#[test]
fn snapped_frames_run_whole_ticks_and_game_time_keeps_to_real_time() {
    let mut rng = Rng(0x5eed);
    let mut acc = Accumulator::new(TickSettings::default());
    let (mut real, mut ticks) = (0i128, 0u64);
    for _ in 0..10_000 {
        let t = TICK as i64 + rng.jitter(MS_TENTH);
        real += i128::from(t);
        let n = acc.advance(ns(t));
        ticks += u64::from(n);
        if n != 1 {
            assert!(
                acc.carry_applied(),
                "a frame ran {n} ticks without applying the carry"
            );
        }
        assert!((game(ticks, &acc) - real).abs() < 2 * i128::from(TICK));
    }

    // One tick + 0.1 ms every frame: 60 ± 1 frames of 10,000 run two ticks, none zero.
    let mut acc = Accumulator::new(TickSettings::default());
    let (mut real, mut ticks, mut doubles) = (0i128, 0u64, 0);
    for _ in 0..10_000 {
        let t = TICK as i64 + MS_TENTH;
        real += i128::from(t);
        let n = acc.advance(ns(t));
        assert_ne!(n, 0);
        doubles += u32::from(n == 2);
        ticks += u64::from(n);
        assert!((game(ticks, &acc) - real).abs() < 2 * i128::from(TICK));
    }
    assert!((59..=61).contains(&doubles), "{doubles}");
}

// req: ENG-LOOP-047
#[test]
fn the_accumulator_stays_non_negative_and_the_factor_in_range() {
    let mut rng = Rng(0xfeed);
    let mut acc = Accumulator::new(TickSettings::default());
    for i in 0..10_000 {
        let t = if i % 2 == 0 {
            2_000_000
        } else {
            TICK as i64 + rng.jitter(MS_TENTH)
        };
        acc.advance(ns(t));
        assert!(acc.accumulated_ns() < TICK);
        assert!((0.0..=1.0).contains(&acc.factor()));
    }
    // One tick − 0.1 ms: frames without a tick only where the carry is applied.
    let mut acc = Accumulator::new(TickSettings::default());
    let (mut real, mut ticks) = (0i128, 0u64);
    for _ in 0..10_000 {
        let t = TICK as i64 - MS_TENTH;
        real += i128::from(t);
        let n = acc.advance(ns(t));
        if n == 0 {
            assert!(acc.carry_applied());
        }
        ticks += u64::from(n);
        assert!((game(ticks, &acc) - real).abs() < 2 * i128::from(TICK));
    }
}

// req: ENG-LOOP-018
#[test]
fn an_entry_frame_discards_its_time_and_the_next_runs_one_tick() {
    let mut acc = Accumulator::new(TickSettings::default());
    acc.advance(Duration::from_micros(16_700));
    // The frame entering Play measured 8 s; it is an entry frame, which runs no tick.
    acc.enter();
    assert!(acc.accumulated_ns() < TICK);
    assert_eq!(acc.advance(Duration::from_micros(16_700)), 1);
    // A freeze that ends right after a step: the factor of 1 doesn't run a tick at once.
    acc.stepped();
    acc.enter();
    assert_eq!(acc.accumulated_ns(), TICK - 1);
    assert_eq!(acc.carry_ns(), 0);
    assert_eq!(acc.advance(Duration::from_micros(16_700)), 1);
}

// req: ENG-LOOP-055
#[test]
fn the_factor_keeps_its_value_without_ticks_and_resets_with_the_world() {
    let mut acc = Accumulator::new(TickSettings::default());
    assert_eq!(acc.factor(), 0.0);
    acc.advance(Duration::from_nanos(TICK + TICK / 3));
    let factor = acc.factor();
    assert!(factor > 0.3);
    // Paused frames and entry frames don't advance the accumulator.
    acc.enter();
    assert_eq!(acc.factor(), factor);
    acc.reset();
    assert_eq!(acc.factor(), 0.0);
}
