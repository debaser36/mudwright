//! Custom material shaders (ENG-REN, Materials; ENG-REN-008).
//!
//! A game registers a custom material shader as WGSL source that defines two functions, which
//! the engine's prepass and opaque shading call for each pixel of a surface that uses it:
//!
//! ```text
//! fn material_normal(m: MaterialInput) -> vec3<f32>  // the world-space normal; may discard
//! fn material_color(m: MaterialInput) -> vec3<f32>   // the HDR color, from light_surface
//! ```
//!
//! The source is placed after the engine's shading code, so it can use the engine's types and
//! functions, and must not reuse their names. `MaterialInput` holds the pixel, its world
//! position, normal, texture coordinates, and the material's [`CUSTOM_PARAMS`] parameters.
//! `standard_surface(m)` gives the surface the material's standard factors and textures
//! describe (a `StandardSurface` built by hand must set its `occlusion`, 1 for none), and
//! `light_surface(m, surface)` is the engine's lighting function: it applies decals, interior
//! volumes, wetness, the directional light with its shadows, and the local lights, as for the
//! standard material. A pixel that `material_normal` discards must also be one that
//! `material_color` isn't asked for; the engine keeps the prepass's depth for shading.
//!
//! A blended material's shader draws in the transparent pass instead, where `material_color`
//! gives its color and the alpha of its standard base color, factor times texture, its
//! opacity; `material_normal` isn't called for it (see [`crate::opaque`]).
//!
//! The engine keeps the vertex shader, so sway and motion vectors work as for the standard
//! material. A shader that fails to compile is reported with its file, line, and column
//! ([`ShaderError`]); on reload the previous version stays (ENG-REN-068).
//!
//! [`CUSTOM_PARAMS`]: crate::material::CUSTOM_PARAMS

use wgpu::naga;

/// A registered custom material shader, as [`crate::Passes::register_material_shader`] gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CustomMaterialId(pub(crate) u16);

/// A custom material shader's source.
#[derive(Clone, Debug)]
pub struct MaterialShader {
    /// The file the source comes from, as errors name it.
    pub file: String,
    /// The WGSL source.
    pub source: String,
}

/// A shader that failed to compile, located in its own file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShaderError {
    /// The shader's file.
    pub file: String,
    /// The 1-based line in the file.
    pub line: u32,
    /// The 1-based column, in bytes.
    pub column: u32,
    /// What is wrong.
    pub message: String,
}

impl std::fmt::Display for ShaderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "shader {}:{}:{}: {}",
            self.file, self.line, self.column, self.message
        )
    }
}

impl std::error::Error for ShaderError {}

/// The entry points of a custom material's pipelines, after the material's source.
const SUFFIX: &str = include_str!("shaders/custom.wgsl");

/// A custom material's complete shader: the engine's shading code, the material's source,
/// and the entry points that call it.
pub(crate) fn compose(engine: &str, source: &str) -> String {
    format!("{engine}\n{source}\n{SUFFIX}")
}

/// Checks a custom material's complete shader, which [`compose`] made of `engine` and
/// `shader`, and locates an error in the material's own file. An error in the engine's part,
/// such as a name the material reuses or a function it lacks, is placed at the file's first
/// line, or after its last.
pub(crate) fn validate(engine: &str, shader: &MaterialShader) -> Result<(), ShaderError> {
    let composed = compose(engine, &shader.source);
    let (location, message) = match naga::front::wgsl::parse_str(&composed) {
        Err(e) => (e.location(&composed), e.message().to_owned()),
        Ok(module) => {
            let mut validator = naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            );
            match validator.validate(&module) {
                Ok(_) => return Ok(()),
                Err(e) => (e.location(&composed), e.as_inner().to_string()),
            }
        }
    };
    // The composed line before the material's first: the engine's last, ended by its newline,
    // and the empty line of the newline compose adds.
    let before = u32::try_from(engine.matches('\n').count() + 1).unwrap_or(u32::MAX);
    let lines = u32::try_from(shader.source.matches('\n').count() + 1).unwrap_or(u32::MAX);
    let (line, column) = match location {
        Some(at) if at.line_number > before && at.line_number - before <= lines => {
            (at.line_number - before, at.line_position)
        }
        Some(at) if at.line_number > before => (lines + 1, 1),
        _ => (1, 1),
    };
    Err(ShaderError {
        file: shader.file.clone(),
        line,
        column,
        message,
    })
}

#[cfg(test)]
pub(crate) mod tests;
