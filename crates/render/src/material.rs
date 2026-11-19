//! Materials of the retained scene: glTF 2.0's metallic-roughness model (ENG-REN, Materials).
//!
//! A material holds glTF's core factors and alpha mode. Textures join it once render uploads
//! them; until then a material is its factors only. A material can instead draw with a custom
//! material shader that a game registered (see [`crate::custom`]); it keeps the standard
//! factors, which that shader can start from.

use mudwright_core::Handle;
use mudwright_core::math::{Vec3, Vec4};

use crate::custom::CustomMaterialId;
use crate::scene::Scene;

/// How many parameters, each four floats, a custom material passes to its shader.
pub const CUSTOM_PARAMS: usize = 4;

/// Kind marker of [`MaterialHandle`].
pub enum MaterialKind {}

/// A material in the retained scene.
pub type MaterialHandle = Handle<MaterialKind>;

/// How a material's alpha is used, as glTF's `alphaMode` defines it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AlphaMode {
    /// Alpha is ignored and the surface is fully opaque.
    Opaque,
    /// The surface is drawn where alpha is at least the cutoff, and nowhere else.
    Mask {
        /// glTF's `alphaCutoff`.
        cutoff: f32,
    },
    /// The surface is blended over what lies behind it, in the transparent pass.
    Blend,
}

/// The standard material, with glTF's factors and their defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Material {
    /// The linear base color and alpha.
    pub base_color: Vec4,
    /// How metallic the surface is, in `[0, 1]`.
    pub metallic: f32,
    /// The perceptual roughness, in `[0, 1]`.
    pub roughness: f32,
    /// The linear emitted radiance.
    pub emissive: Vec3,
    /// The alpha mode.
    pub alpha: AlphaMode,
    /// Whether decals change it; skin, for example, opts out (ENG-REN, Decals).
    pub receives_decals: bool,
    /// The custom material shader it draws with, or `None` for the standard material.
    pub custom: Option<CustomMaterial>,
}

/// A material's custom material shader and the parameters it passes to it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CustomMaterial {
    /// The registered shader.
    pub shader: CustomMaterialId,
    /// The shader's `MaterialInput.params`.
    pub params: [Vec4; CUSTOM_PARAMS],
}

impl Default for Material {
    fn default() -> Self {
        Self {
            base_color: Vec4::ONE,
            metallic: 1.0,
            roughness: 1.0,
            emissive: Vec3::ZERO,
            alpha: AlphaMode::Opaque,
            receives_decals: true,
            custom: None,
        }
    }
}

impl Scene {
    /// Adds a material.
    pub fn add_material(&mut self, material: Material) -> MaterialHandle {
        self.materials.insert(material)
    }

    /// Replaces a material in place, so every instance using it draws the new version. False
    /// for a stale handle.
    pub fn update_material(&mut self, h: MaterialHandle, material: Material) -> bool {
        self.materials.get_mut(h).map(|m| *m = material).is_some()
    }

    /// Removes a material; instances still using it draw the placeholder material. False for a
    /// stale handle.
    pub fn remove_material(&mut self, h: MaterialHandle) -> bool {
        self.materials.remove(h).is_some()
    }

    /// The material that primitive `part` of instance data `materials` uses: the list's entry
    /// for the part, else its last. `None` for an empty list or a stale handle, which draws
    /// the placeholder material (ENG-REN, Asset kinds).
    pub(crate) fn material_of(&self, materials: &[MaterialHandle], part: u16) -> Option<&Material> {
        let h = materials
            .get(usize::from(part))
            .or_else(|| materials.last())?;
        self.materials.get(*h)
    }
}
