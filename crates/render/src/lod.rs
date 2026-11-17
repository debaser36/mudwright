//! Level-of-detail selection by size on screen, with hysteresis (ENG-REN, Culling and level of
//! detail).

/// A mesh drops to the next coarser level when its bounding sphere covers less than these
/// fractions of the screen height (ENG-REN-085).
pub const LOD_THRESHOLDS: [f32; 3] = [0.25, 0.12, 0.06];

/// Going back to a finer level needs this factor more than the threshold, so an object at a
/// threshold doesn't flicker between levels (ENG-REN-015).
pub const LOD_RETURN: f32 = 1.1;

/// The fraction of the screen height a sphere of `radius` at `distance` covers, for a camera
/// with vertical field of view `fov_y`.
pub(crate) fn screen_fraction(radius: f32, distance: f32, fov_y: f32) -> f32 {
    radius / (distance.max(f32::EPSILON) * (fov_y * 0.5).tan())
}

/// The level of a mesh with `levels` levels at screen fraction `fraction`, coming from level
/// `current`.
pub(crate) fn select(current: u8, levels: u8, fraction: f32) -> u8 {
    let last = usize::from(levels.max(1) - 1).min(LOD_THRESHOLDS.len());
    let mut level = usize::from(current).min(last);
    while level < last && fraction < LOD_THRESHOLDS[level] {
        level += 1;
    }
    while level > 0 && fraction >= LOD_THRESHOLDS[level - 1] * LOD_RETURN {
        level -= 1;
    }
    u8::try_from(level).unwrap_or(u8::MAX)
}
