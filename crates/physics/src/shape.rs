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
