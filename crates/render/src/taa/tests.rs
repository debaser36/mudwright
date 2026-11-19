use super::*;

#[test]
fn the_jitter_sequence_covers_the_pixel_and_repeats() {
    let offsets: Vec<Vec2> = (0..JITTER_SAMPLES).map(jitter_offset).collect();
    for o in &offsets {
        assert!(o.x.abs() <= 0.5 && o.y.abs() <= 0.5, "{o}");
    }
    let mean = offsets.iter().copied().sum::<Vec2>() / JITTER_SAMPLES as f32;
    assert!(mean.length() < 0.05, "{mean}");
    assert_eq!(jitter_offset(JITTER_SAMPLES), offsets[0]);
}
