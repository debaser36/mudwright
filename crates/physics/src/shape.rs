//! Collision shapes and poses, the crate's own types (ENG-PHYS, Collision shapes; ADR-0019).

use std::fmt;

use mudwright_core::math::{Quat, Vec3};
use parry3d::utils::Array2;
use rapier3d::prelude as rp;

use crate::terrain::TerrainField;

/// A rigid placement: a position and a rotation, without scale.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Pose {
    /// Position in region space, or in the parent's space for a body part.
    pub position: Vec3,
    /// Rotation.
    pub rotation: Quat,
}

impl Pose {
    /// No translation, no rotation.
    pub const IDENTITY: Pose = Pose {
        position: Vec3::ZERO,
        rotation: Quat::IDENTITY,
    };

    /// A pose at `position`, unrotated.
    pub fn at(position: Vec3) -> Pose {
        Pose {
            position,
            rotation: Quat::IDENTITY,
        }
    }
}

/// One collision shape, in its part's space.
#[derive(Clone, PartialEq, Debug)]
pub enum Shape {
    /// A sphere around the origin.
    Sphere {
        /// Radius.
        radius: f32,
    },
    /// A box around the origin.
    Box {
        /// Half the size along each axis.
        half_extents: Vec3,
    },
    /// A capsule along the Y axis, around the origin.
    Capsule {
        /// Half the length of its axis segment, without the caps.
        half_height: f32,
        /// Radius.
        radius: f32,
    },
    /// The convex hull of points.
    ConvexHull {
        /// The points; at least four, not all in one plane.
        points: Vec<Vec3>,
    },
    /// A triangle mesh. Static and kinematic bodies only: it has no inside.
    TriMesh {
        /// Vertex positions.
        vertices: Vec<Vec3>,
        /// Triangles, as indices into `vertices`.
        triangles: Vec<[u32; 3]>,
    },
    /// A plain height field of 32-bit heights, for small grids.
    HeightField(HeightField),
    /// The region's terrain, built from its cooked heights and hole mask (ADR-0010). It is
    /// scale-free: a body's scale doesn't apply to it.
    Terrain(TerrainField),
}

/// A grid of heights. Sample (x, z) sits at (x × spacing, height, z × spacing) in its part's
/// space, so the grid starts at the origin and extends along +X and +Z.
#[derive(Clone, PartialEq, Debug)]
pub struct HeightField {
    /// Samples along X; at least 2.
    pub columns: usize,
    /// Samples along Z; at least 2.
    pub rows: usize,
    /// Distance between neighboring samples, in meters.
    pub spacing: f32,
    /// Heights row by row: sample (x, z) is `heights[z * columns + x]`.
    pub heights: Vec<f32>,
}

/// Why a shape can't become a collider.
#[derive(Clone, PartialEq, Debug)]
pub enum ShapeError {
    /// A convex hull with no volume.
    DegenerateHull,
    /// A triangle mesh rapier rejects, with its reason.
    TriMesh(String),
    /// A triangle mesh or height field on a dynamic body, or on a sensor.
    NoInside,
    /// A height field whose sizes don't match its heights.
    HeightField,
    /// A body with no parts.
    Empty,
}

impl fmt::Display for ShapeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShapeError::DegenerateHull => write!(f, "a convex hull has no volume"),
            ShapeError::TriMesh(why) => write!(f, "invalid triangle mesh: {why}"),
            ShapeError::NoInside => write!(
                f,
                "a triangle mesh or height field can't be a loose object or a volume"
            ),
            ShapeError::HeightField => write!(f, "a height field's sizes don't match its heights"),
            ShapeError::Empty => write!(f, "a body needs at least one shape"),
        }
    }
}

impl std::error::Error for ShapeError {}

impl Shape {
    /// Whether the shape encloses a volume: false for a triangle mesh and a height field.
    pub fn has_inside(&self) -> bool {
        !matches!(
            self,
            Shape::TriMesh { .. } | Shape::HeightField(_) | Shape::Terrain(_)
        )
    }

    /// The rapier shape for this shape at uniform `scale`, and the pose offset its
    /// convention needs within the part.
    pub(crate) fn to_rapier(&self, scale: f32) -> Result<(rp::SharedShape, Vec3), ShapeError> {
        let shape = match self {
            Shape::Sphere { radius } => rp::SharedShape::ball(radius * scale),
            Shape::Box { half_extents } => {
                let h = *half_extents * scale;
                rp::SharedShape::cuboid(h.x, h.y, h.z)
            }
            Shape::Capsule {
                half_height,
                radius,
            } => rp::SharedShape::capsule_y(half_height * scale, radius * scale),
            Shape::ConvexHull { points } => {
                let points: Vec<rp::Vector> = points.iter().map(|p| vector(*p * scale)).collect();
                rp::SharedShape::convex_hull(&points).ok_or(ShapeError::DegenerateHull)?
            }
            Shape::TriMesh {
                vertices,
                triangles,
            } => {
                let vertices = vertices.iter().map(|p| vector(*p * scale)).collect();
                rp::SharedShape::trimesh(vertices, triangles.clone())
                    .map_err(|e| ShapeError::TriMesh(format!("{e:?}")))?
            }
            Shape::HeightField(field) => {
                let (shape, extent) = field.to_rapier(scale)?;
                return Ok((shape, extent * 0.5));
            }
            Shape::Terrain(field) => return Ok(field.to_rapier()),
        };
        Ok((shape, Vec3::ZERO))
    }
}

impl HeightField {
    /// The rapier height field, centered on its own origin as rapier's are, and the full
    /// extent it covers.
    fn to_rapier(&self, scale: f32) -> Result<(rp::SharedShape, Vec3), ShapeError> {
        let (cols, rows) = (self.columns, self.rows);
        if cols < 2 || rows < 2 || self.heights.len() != cols * rows || self.spacing <= 0.0 {
            return Err(ShapeError::HeightField);
        }
        // Rapier's rows run along Z and its columns along X, stored column by column.
        let mut data = vec![0.0; cols * rows];
        for z in 0..rows {
            for x in 0..cols {
                data[z + x * rows] = self.heights[z * cols + x] * scale;
            }
        }
        let extent = Vec3::new(
            (cols - 1) as f32 * self.spacing * scale,
            0.0,
            (rows - 1) as f32 * self.spacing * scale,
        );
        let shape = rp::SharedShape::heightfield(
            Array2::new(rows, cols, data),
            rp::Vector::new(extent.x, 1.0, extent.z),
        );
        Ok((shape, extent))
    }
}

/// A shape for a shape cast or an overlap test.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum QueryShape {
    /// A sphere.
    Sphere {
        /// Radius.
        radius: f32,
    },
    /// A capsule along the Y axis.
    Capsule {
        /// Half the length of its axis segment, without the caps.
        half_height: f32,
        /// Radius.
        radius: f32,
    },
    /// A box.
    Box {
        /// Half the size along each axis.
        half_extents: Vec3,
    },
}

impl QueryShape {
    pub(crate) fn to_rapier(self) -> rp::SharedShape {
        match self {
            QueryShape::Sphere { radius } => rp::SharedShape::ball(radius),
            QueryShape::Capsule {
                half_height,
                radius,
            } => rp::SharedShape::capsule_y(half_height, radius),
            QueryShape::Box { half_extents: h } => rp::SharedShape::cuboid(h.x, h.y, h.z),
        }
    }

    /// Whether this shape placed at `pose` overlaps `other` placed at `at`. Like the tests
    /// below, it needs no physics world, for shapes that aren't bodies in one.
    pub fn overlaps(self, pose: Pose, other: QueryShape, at: Pose) -> bool {
        parry3d::query::intersection_test(
            &to_pose(pose),
            &*self.to_rapier().0,
            &to_pose(at),
            &*other.to_rapier().0,
        )
        .is_ok_and(|i| i.intersecting)
    }

    /// The first contact of this shape, placed at `pose` and moved along the unit vector
    /// `direction` for at most `max_distance`, with `other` placed at `at`. A shape that starts
    /// overlapping it touches at distance 0.
    pub fn cast_onto(
        self,
        pose: Pose,
        direction: Vec3,
        max_distance: f32,
        other: QueryShape,
        at: Pose,
    ) -> Option<Contact> {
        let options = parry3d::query::ShapeCastOptions {
            max_time_of_impact: max_distance,
            stop_at_penetration: true,
            ..Default::default()
        };
        let target = to_pose(at);
        let hit = parry3d::query::cast_shapes(
            &to_pose(pose),
            vector(direction),
            &*self.to_rapier().0,
            &target,
            vector(Vec3::ZERO),
            &*other.to_rapier().0,
            options,
        )
        .ok()??;
        Some(Contact {
            distance: hit.time_of_impact.clamp(0.0, max_distance),
            point: vec3(target * hit.witness2),
            normal: vec3(target.rotation * hit.normal2),
            local: vec3(hit.witness1),
        })
    }

    /// Where a ray from `origin` along the unit vector `direction` first touches this shape
    /// placed at `pose`, within `max_distance`: how far along the ray, and the surface normal
    /// there. A ray that starts inside it touches at distance 0.
    pub fn ray_hit(
        self,
        pose: Pose,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
    ) -> Option<(f32, Vec3)> {
        let ray = rp::Ray::new(vector(origin), vector(direction));
        let hit =
            self.to_rapier()
                .0
                .cast_ray_and_get_normal(&to_pose(pose), &ray, max_distance, true)?;
        Some((hit.time_of_impact, vec3(hit.normal)))
    }

    /// The point of this shape placed at `pose` nearest `point`: `point` itself if it lies
    /// inside.
    pub fn nearest_point(self, pose: Pose, point: Vec3) -> Vec3 {
        let p = self
            .to_rapier()
            .0
            .project_point(&to_pose(pose), vector(point), true);
        vec3(p.point)
    }
}

/// Where a cast shape first touched another ([`QueryShape::cast_onto`]).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Contact {
    /// How far the cast shape travelled to the contact, in meters.
    pub distance: f32,
    /// The contact point on the shape it touched, in region space.
    pub point: Vec3,
    /// That shape's surface normal at the point, pointing out of it.
    pub normal: Vec3,
    /// The contact point in the cast shape's own space.
    pub local: Vec3,
}

pub(crate) fn vector(v: Vec3) -> rp::Vector {
    rp::Vector::new(v.x, v.y, v.z)
}

pub(crate) fn vec3(v: rp::Vector) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

pub(crate) fn rotation(q: Quat) -> rp::Rotation {
    rp::Rotation::from_xyzw(q.x, q.y, q.z, q.w)
}

pub(crate) fn quat(q: rp::Rotation) -> Quat {
    Quat::from_xyzw(q.x, q.y, q.z, q.w)
}

pub(crate) fn to_pose(p: Pose) -> rp::Pose {
    rp::Pose::from_parts(vector(p.position), rotation(p.rotation))
}

pub(crate) fn from_pose(p: &rp::Pose) -> Pose {
    Pose {
        position: vec3(p.translation),
        rotation: quat(p.rotation),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A standing capsule 1.8 m tall with a 0.3 m radius, its lowest point at the origin.
    fn person() -> (QueryShape, Pose) {
        let shape = QueryShape::Capsule {
            half_height: 0.6,
            radius: 0.3,
        };
        (shape, Pose::at(Vec3::Y * 0.9))
    }

    #[test]
    fn shapes_overlap_only_where_they_touch() {
        let (capsule, at) = person();
        let ball = QueryShape::Sphere { radius: 0.2 };
        assert!(ball.overlaps(Pose::at(Vec3::new(0.45, 1.0, 0.0)), capsule, at));
        assert!(!ball.overlaps(Pose::at(Vec3::new(0.55, 1.0, 0.0)), capsule, at));
        let slab = QueryShape::Box {
            half_extents: Vec3::new(0.1, 0.1, 1.0),
        };
        let turned = Pose {
            position: Vec3::new(0.0, 2.0, 0.0),
            rotation: Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
        };
        assert!(slab.overlaps(turned, capsule, at));
        assert!(!slab.overlaps(Pose::at(Vec3::new(0.0, 2.2, 0.0)), capsule, at));
    }

    #[test]
    fn a_cast_finds_the_first_contact_on_the_other_shape() {
        let (capsule, at) = person();
        let ball = QueryShape::Sphere { radius: 0.1 };
        let from = Pose::at(Vec3::new(-5.0, 1.0, 0.0));
        let c = ball.cast_onto(from, Vec3::X, 10.0, capsule, at).unwrap();
        assert!((c.distance - 4.6).abs() < 1.0e-3, "{c:?}");
        assert!(
            c.point.distance(Vec3::new(-0.3, 1.0, 0.0)) < 1.0e-3,
            "{c:?}"
        );
        assert!(c.normal.distance(Vec3::NEG_X) < 1.0e-3, "{c:?}");
        assert!(c.local.distance(Vec3::X * 0.1) < 1.0e-3, "{c:?}");
        assert!(ball.cast_onto(from, Vec3::X, 4.5, capsule, at).is_none());
        let inside = Pose::at(Vec3::Y);
        let c = ball.cast_onto(inside, Vec3::X, 1.0, capsule, at).unwrap();
        assert_eq!(c.distance, 0.0);
    }

    #[test]
    fn a_ray_touches_the_surface_or_starts_inside() {
        let (capsule, at) = person();
        let origin = Vec3::new(0.0, 1.0, 5.0);
        let (d, n) = capsule.ray_hit(at, origin, Vec3::NEG_Z, 10.0).unwrap();
        assert!((d - 4.7).abs() < 1.0e-3);
        assert!(n.distance(Vec3::Z) < 1.0e-3);
        assert!(capsule.ray_hit(at, origin, Vec3::NEG_Z, 4.0).is_none());
        let beside = Vec3::new(1.0, 1.0, 5.0);
        assert!(capsule.ray_hit(at, beside, Vec3::NEG_Z, 10.0).is_none());
        let (d, _) = capsule.ray_hit(at, Vec3::Y, Vec3::X, 1.0).unwrap();
        assert_eq!(d, 0.0);
    }

    #[test]
    fn the_nearest_point_lies_on_the_surface_or_is_the_point_inside() {
        let (capsule, at) = person();
        let p = capsule.nearest_point(at, Vec3::new(2.0, 1.0, 0.0));
        assert!(p.distance(Vec3::new(0.3, 1.0, 0.0)) < 1.0e-4);
        let top = capsule.nearest_point(at, Vec3::new(0.0, 5.0, 0.0));
        assert!(top.distance(Vec3::new(0.0, 1.8, 0.0)) < 1.0e-4);
        assert_eq!(capsule.nearest_point(at, Vec3::Y), Vec3::Y);
    }
}
