//! Axis-aligned bounds, and the region bound of ADR-0004.

use mudwright_core::math::Vec3;
use mudwright_ecs::Transform;

/// Every position in a region lies within this distance of its origin on each axis, in
/// meters (ADR-0004).
pub const BOUND: f32 = 4000.0;

/// An axis-aligned box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    /// The lowest corner.
    pub min: Vec3,
    /// The highest corner.
    pub max: Vec3,
}

impl Aabb {
    /// A box from two corners in any order.
    pub fn new(a: Vec3, b: Vec3) -> Self {
        Self {
            min: a.min(b),
            max: a.max(b),
        }
    }

    /// A box holding one point.
    pub fn point(p: Vec3) -> Self {
        Self { min: p, max: p }
    }

    /// The smallest box holding both.
    pub fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    /// The box around this box after a transform: the transformed corners' bounds.
    pub fn transformed(self, t: &Transform) -> Self {
        let mut out: Option<Self> = None;
        for i in 0..8 {
            let corner = Vec3::new(
                if i & 1 == 0 { self.min.x } else { self.max.x },
                if i & 2 == 0 { self.min.y } else { self.max.y },
                if i & 4 == 0 { self.min.z } else { self.max.z },
            );
            let p = t.translation + t.rotation * (corner * t.scale);
            out = Some(out.map_or(Self::point(p), |b| b.union(Self::point(p))));
        }
        out.unwrap_or(Self::point(t.translation))
    }

    /// The distance from a point to the box, 0 inside it.
    pub fn distance_to(&self, p: Vec3) -> f32 {
        (self.min - p).max(p - self.max).max(Vec3::ZERO).length()
    }

    /// The center.
    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    /// The size on each axis.
    pub fn size(&self) -> Vec3 {
        self.max - self.min
    }
}
