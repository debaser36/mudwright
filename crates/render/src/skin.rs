//! Skinning (ENG-REN, Render API, Frame and passes): tick poses, worn meshes bound to their
//! wearer's skeleton by bone name, and the skinning pass that blends the poses and deforms the
//! skinned meshes on the GPU (`pass`), which the frame records as its step 2.
//!
//! The functions here compute on the CPU what the skinning pass computes on the GPU. Render
//! uses them to bind worn meshes; tests use them as the pass's reference.

use std::fmt;
use std::sync::Arc;

use mudwright_core::math::{Mat4, Quat, Vec3, Vec4};

use crate::mesh::{Bone, Socket, Vertex};

mod pass;

pub(crate) use pass::{MeshSkin, SkinInput, Skinning};

/// A bone's transform relative to its parent in one tick's pose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BonePose {
    /// The translation.
    pub translation: Vec3,
    /// The rotation.
    pub rotation: Quat,
    /// The scale.
    pub scale: Vec3,
}

impl BonePose {
    /// The bone's bind pose.
    pub fn bind(bone: &Bone) -> Self {
        Self {
            translation: bone.translation,
            rotation: bone.rotation,
            scale: bone.scale,
        }
    }

    /// The pose a fraction `t` of the way from `a` to `b`; rotations along the shortest arc.
    pub fn blend(a: &Self, b: &Self, t: f32) -> Self {
        Self {
            translation: a.translation.lerp(b.translation, t),
            rotation: slerp_shortest(a.rotation, b.rotation, t),
            scale: a.scale.lerp(b.scale, t),
        }
    }

    /// The transform as a matrix.
    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }
}

/// Spherical interpolation along the shortest arc, as the skinning pass computes it.
pub fn slerp_shortest(a: Quat, b: Quat, t: f32) -> Quat {
    let (a, mut b) = (Vec4::from(a), Vec4::from(b));
    let mut d = a.dot(b);
    if d < 0.0 {
        b = -b;
        d = -d;
    }
    if d > 0.9995 {
        return Quat::from_vec4(a.lerp(b, t).normalize());
    }
    let theta = d.acos();
    let s = theta.sin();
    Quat::from_vec4(a * (((1.0 - t) * theta).sin() / s) + b * ((t * theta).sin() / s))
}

/// A skinned instance's previous and current tick poses, one per bone of its skeleton.
#[derive(Clone, Debug, PartialEq)]
pub struct TickPoses {
    /// The pose of the tick before the current one.
    pub previous: Arc<[BonePose]>,
    /// The pose of the last tick.
    pub current: Arc<[BonePose]>,
    /// Set with the poses of the tick that teleported the instance: frames until the next
    /// tick's poses show the current pose only.
    pub teleported: bool,
}

impl TickPoses {
    /// The fraction from the previous to the current pose that a frame with interpolation
    /// factor `alpha` shows: `alpha` clamped to 0–1, or 1 for a teleported instance.
    pub fn fraction(&self, alpha: f32) -> f32 {
        if self.teleported || self.previous.len() != self.current.len() {
            1.0
        } else {
            alpha.clamp(0.0, 1.0)
        }
    }

    /// The pose a frame with interpolation factor `alpha` shows.
    pub fn blended(&self, alpha: f32) -> Vec<BonePose> {
        let t = self.fraction(alpha);
        if t >= 1.0 {
            return self.current.to_vec();
        }
        self.previous
            .iter()
            .zip(self.current.iter())
            .map(|(a, b)| BonePose::blend(a, b, t))
            .collect()
    }
}

/// A skinned mesh's skeleton, as the scene knows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Skeleton {
    /// The mesh's asset name, which errors name.
    pub mesh: Arc<str>,
    /// The bones, parents first.
    pub bones: Arc<[Bone]>,
    /// The sockets on its bones (ENG-ANIM, Worn items).
    pub sockets: Arc<[Socket]>,
}

/// A worn mesh's bone that its wearer's skeleton lacks (ENG-REN-047).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingBone {
    /// The worn mesh.
    pub mesh: Arc<str>,
    /// The bone.
    pub bone: String,
    /// The wearer's mesh.
    pub wearer: Arc<str>,
}

impl fmt::Display for MissingBone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "worn mesh {} has bone {:?}, which the skeleton of its wearer {} lacks; it isn't drawn",
            self.mesh, self.bone, self.wearer
        )
    }
}

impl std::error::Error for MissingBone {}

/// Matches a worn mesh's bones to its wearer's by name: for each bone of `worn`, the index of
/// the wearer's bone of that name.
pub fn bind_worn(worn: &Skeleton, wearer: &Skeleton) -> Result<Arc<[u16]>, MissingBone> {
    worn.bones
        .iter()
        .map(|b| {
            wearer
                .bones
                .iter()
                .position(|w| w.name == b.name)
                .and_then(|i| u16::try_from(i).ok())
                .ok_or_else(|| MissingBone {
                    mesh: Arc::clone(&worn.mesh),
                    bone: b.name.clone(),
                    wearer: Arc::clone(&wearer.mesh),
                })
        })
        .collect()
}

/// Each bone's transform in mesh space under a pose; a bone without a pose keeps its bind pose.
pub fn bone_globals(bones: &[Bone], pose: &[BonePose]) -> Vec<Mat4> {
    let mut globals: Vec<Mat4> = Vec::with_capacity(bones.len());
    for (i, bone) in bones.iter().enumerate() {
        let local = pose
            .get(i)
            .copied()
            .unwrap_or(BonePose::bind(bone))
            .matrix();
        let parent = bone
            .parent
            .and_then(|p| globals.get(usize::from(p)))
            .copied();
        globals.push(parent.map_or(local, |p| p * local));
    }
    globals
}

/// The skinning matrix of each bone of a mesh: its wearer's bone transform times the mesh's
/// inverse bind matrix. `map` gives each of the mesh's bones the wearer's bone index; without
/// it the mesh is its own wearer.
pub fn skin_matrices(globals: &[Mat4], bones: &[Bone], map: Option<&[u16]>) -> Vec<Mat4> {
    bones
        .iter()
        .enumerate()
        .map(|(j, b)| {
            let g = map.map_or(Some(j), |m| m.get(j).map(|&i| usize::from(i)));
            g.and_then(|g| globals.get(g))
                .copied()
                .unwrap_or(Mat4::IDENTITY)
                * b.inverse_bind
        })
        .collect()
}

/// A vertex's skinned position and unit normal.
pub fn skin_vertex(v: &Vertex, skin: &[Mat4]) -> (Vec3, Vec3) {
    let mut m = Mat4::ZERO;
    for (&j, &w) in v.joints.iter().zip(&v.weights) {
        if w > 0.0 {
            m += skin.get(usize::from(j)).copied().unwrap_or(Mat4::IDENTITY) * w;
        }
    }
    (
        m.transform_point3(v.position),
        m.transform_vector3(v.normal).normalize_or_zero(),
    )
}

#[cfg(test)]
mod gpu_tests;
#[cfg(test)]
mod tests;
