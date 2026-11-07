//! The engine's math types: glam's f32 vector, quaternion, matrix, and affine types
//! (ENG-CORE, Math; ADR-0034). Every engine and game crate uses them from here; only core
//! depends on glam (ENG-CORE-047).

pub use glam::{
    Affine2, Affine3A, EulerRot, Mat2, Mat3, Mat3A, Mat4, Quat, Vec2, Vec3, Vec3A, Vec4, mat2,
    mat3, mat3a, mat4, quat, vec2, vec3, vec3a, vec4,
};
