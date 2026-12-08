//! The window the UI lays out in and the UI scale (ENG-UI, Scaling).

use mudwright_core::math::Vec2;

/// The window height, in physical pixels, at which one UI unit is one pixel at a UI scale
/// setting of 100 %.
pub const REFERENCE_HEIGHT: f32 = 1080.0;

/// The window a frame lays out in: its size in physical pixels and the player's UI scale
/// setting. The display's scale factor isn't part of it (ENG-UI-015).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    /// Width in physical pixels.
    pub width_px: u32,
    /// Height in physical pixels.
    pub height_px: u32,
    /// The player's UI scale setting, 1.0 for 100 %.
    pub scale_setting: f32,
}

impl Viewport {
    /// A window of this size in physical pixels, with the setting at 100 %.
    pub fn new(width_px: u32, height_px: u32) -> Self {
        Self {
            width_px,
            height_px,
            scale_setting: 1.0,
        }
    }

    /// The same window with another UI scale setting.
    pub fn with_scale_setting(self, scale_setting: f32) -> Self {
        Self {
            scale_setting,
            ..self
        }
    }

    /// Physical pixels per UI unit: the height over [`REFERENCE_HEIGHT`], times the setting.
    pub fn scale(&self) -> f32 {
        (self.height_px.max(1) as f32 / REFERENCE_HEIGHT * self.scale_setting).max(f32::EPSILON)
    }

    /// The layout's size in UI units.
    pub fn size_units(&self) -> Vec2 {
        Vec2::new(self.width_px as f32, self.height_px as f32) / self.scale()
    }
}
