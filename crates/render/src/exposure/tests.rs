use super::*;

/// A frame of the test field or cellar: mostly one luminance, with a few very dark and very
/// bright pixels (shadowed corners, the sun disc or the torch flame).
fn frame(luminance: f32) -> LuminanceHistogram {
    let mut h = LuminanceHistogram::default();
    for _ in 0..920 {
        h.add(luminance);
    }
    for _ in 0..40 {
        h.add(luminance / 1_000.0);
        h.add(luminance * 1_000.0);
    }
    h
}

/// Frames at 60 Hz until the exposed mean of `luminance` stays within 20 % of `settled`;
/// returns the seconds taken.
fn seconds_to_settle(e: &mut Exposure, luminance: f32, settled: f32) -> f32 {
    let measured = frame(luminance).average_log2();
    let dt = 1.0 / 60.0;
    let mut t = 0.0;
    for _ in 0..600 {
        e.update(measured, 0.0, dt);
        t += dt;
        if (luminance * e.multiplier() / settled - 1.0).abs() <= 0.2 {
            return t;
        }
    }
    f32::INFINITY
}

fn settled(luminance: f32) -> f32 {
    let mut e = Exposure::default();
    e.update(frame(luminance).average_log2(), 0.0, 0.0);
    luminance * e.multiplier()
}

// The CPU side of ENG-REN-019; pass::tests checks the drawn image.
#[test]
fn exposure_adapts_into_the_cellar_within_4_s_and_back_out_within_2_s() {
    // Noon in the test field and one torch in the test cellar, in cd/m².
    let (field, cellar) = (8_000.0, 3.0);
    let mut e = Exposure::default();
    e.update(frame(field).average_log2(), 0.0, 0.0);
    let into = seconds_to_settle(&mut e, cellar, settled(cellar));
    assert!(into <= 4.0, "into the cellar: {into} s");
    assert!(into > 1.0, "darker adapts gradually: {into} s");
    for _ in 0..600 {
        e.update(frame(cellar).average_log2(), 0.0, 1.0 / 60.0);
    }
    let out = seconds_to_settle(&mut e, field, settled(field));
    assert!(out <= 2.0, "back outside: {out} s");
    assert!(out > 0.25, "brighter adapts gradually: {out} s");
}

// The CPU side of ENG-REN-019; pass::tests checks the drawn image.
#[test]
fn adaptation_stays_within_its_clamped_range() {
    let mut e = Exposure::default();
    e.update(Some(30.0), 0.0, 0.0);
    let bright = e.multiplier();
    e.update(Some(-30.0), 0.0, 100.0);
    let dark = e.multiplier();
    let stops = (dark / bright).log2();
    assert!((stops - (ADAPTATION_LOG2_MAX - ADAPTATION_LOG2_MIN)).abs() < 1e-3);
    assert!((stops - 10.0).abs() < 1e-3, "about 10 stops");
}

#[test]
fn the_average_ignores_the_darkest_and_brightest_5_percent() {
    let mut h = LuminanceHistogram::default();
    for _ in 0..90 {
        h.add(16.0);
    }
    for _ in 0..5 {
        h.add(1e-6);
        h.add(1e6);
    }
    let avg = h.average_log2().unwrap();
    assert!((avg - 4.0).abs() <= BIN_STOPS, "{avg}");
    assert_eq!(LuminanceHistogram::default().average_log2(), None);
    assert_eq!(LuminanceHistogram::bin(0.0), 0);
    assert_eq!(LuminanceHistogram::bin(f32::INFINITY), HISTOGRAM_BINS - 1);
}

#[test]
fn a_missing_measurement_keeps_the_exposure() {
    let mut e = Exposure::default();
    e.update(Some(5.0), 0.0, 0.0);
    let before = e.multiplier();
    e.update(None, 0.0, 1.0);
    e.update(Some(f32::NAN), 0.0, 1.0);
    assert_eq!(e.multiplier(), before);
}
