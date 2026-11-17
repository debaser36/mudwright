//! Cameras, bounding spheres, and the view frustum (ENG-REN, Cameras and views).

use mudwright_core::math::{Quat, Vec3, Vec4};

/// A bounding sphere.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sphere {
    /// The center.
    pub center: Vec3,
    /// The radius in meters.
    pub radius: f32,
}

/// The main view's camera as render-extract hands it over: an interpolated transform and a
/// projection. It looks down its local -Z axis with +Y up, as glTF cameras do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// The position in world space.
    pub position: Vec3,
    /// The orientation in world space.
    pub rotation: Quat,
    /// The vertical field of view in radians.
    pub fov_y: f32,
    /// The near plane's distance in meters.
    pub near: f32,
    /// The far plane's distance in meters.
    pub far: f32,
    /// Set by the game for a frame in which the camera jumps.
    pub cut: bool,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            fov_y: 60f32.to_radians(),
            near: 0.1,
            far: 5_000.0,
            cut: false,
        }
    }
}

/// The six planes of a camera's view volume in view space, each pointing inward.
#[derive(Clone, Copy, Debug)]
pub struct Frustum {
    to_view: Quat,
    eye: Vec3,
    planes: [Vec4; 6],
}

impl Frustum {
    /// The frustum of `camera` for a view of this width-to-height ratio.
    pub fn new(camera: &Camera, aspect: f32) -> Self {
        let ty = (camera.fov_y * 0.5).tan();
        let tx = ty * aspect;
        let side = |x: f32, y: f32, t: f32| Vec3::new(x, y, -t).normalize().extend(0.0);
        let planes = [
            side(1.0, 0.0, tx),
            side(-1.0, 0.0, tx),
            side(0.0, 1.0, ty),
            side(0.0, -1.0, ty),
            Vec4::new(0.0, 0.0, -1.0, -camera.near),
            Vec4::new(0.0, 0.0, 1.0, camera.far),
        ];
        Self {
            to_view: camera.rotation.inverse(),
            eye: camera.position,
            planes,
        }
    }

    /// Whether any part of the sphere lies inside the frustum. Conservative near corners: a
    /// sphere outside the frustum but inside every plane counts as intersecting.
    pub fn intersects(&self, sphere: Sphere) -> bool {
        let c = self.to_view * (sphere.center - self.eye);
        self.planes
            .iter()
            .all(|p| p.truncate().dot(c) + p.w >= -sphere.radius)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spheres_in_front_intersect_and_behind_do_not() {
        let f = Frustum::new(&Camera::default(), 16.0 / 9.0);
        let at = |z: f32, r: f32| {
            f.intersects(Sphere {
                center: Vec3::new(0.0, 0.0, z),
                radius: r,
            })
        };
        assert!(at(-10.0, 1.0));
        assert!(!at(10.0, 1.0));
        assert!(at(0.5, 1.0), "a sphere reaching past the camera intersects");
        assert!(!at(-6_000.0, 1.0), "beyond the far plane");
        assert!(!f.intersects(Sphere {
            center: Vec3::new(100.0, 0.0, -10.0),
            radius: 1.0
        }));
    }
}
