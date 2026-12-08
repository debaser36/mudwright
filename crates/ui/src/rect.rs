//! Rectangles in UI units or physical pixels.

use mudwright_core::math::Vec2;

/// An axis-aligned rectangle, +y down.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    /// The top-left corner.
    pub min: Vec2,
    /// The bottom-right corner.
    pub max: Vec2,
}

impl Rect {
    /// A rectangle from its top-left corner and its size.
    pub fn new(min: Vec2, size: Vec2) -> Self {
        Self {
            min,
            max: min + size,
        }
    }

    /// The width and height.
    pub fn size(&self) -> Vec2 {
        self.max - self.min
    }

    /// The center point.
    pub fn center(&self) -> Vec2 {
        (self.min + self.max) * 0.5
    }

    /// Whether `p` lies inside, the top and left edges included.
    pub fn contains(&self, p: Vec2) -> bool {
        p.cmpge(self.min).all() && p.cmplt(self.max).all()
    }

    /// The rectangle with both corners multiplied by `s`.
    pub fn scaled(&self, s: f32) -> Self {
        Self {
            min: self.min * s,
            max: self.max * s,
        }
    }
}
