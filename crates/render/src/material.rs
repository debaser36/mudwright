//! Materials of the retained scene: glTF 2.0's metallic-roughness model (ENG-REN, Materials).
//!
//! A material holds glTF's core factors, textures, and alpha mode. Each texture multiplies its
//! factor, as glTF defines; a material without a texture in a slot uses the factor alone. A
//! texture that isn't uploaded, or whose handle is stale, draws as the checkerboard
//! placeholder (ENG-REN, Asset kinds). A material can instead draw with a custom
//! material shader that a game registered (see [`crate::custom`]); it keeps the standard
//! factors, which that shader can start from.

mod asset;

pub use asset::{MATERIAL_COOK_VERSION, MATERIAL_KIND, MaterialAsset, TextureSlot, material_kind};

use mudwright_core::Handle;
use mudwright_core::math::{Vec3, Vec4};

use crate::custom::CustomMaterialId;
use crate::residency::TextureHandle;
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
    /// The textures that multiply the factors.
    pub textures: MaterialTextures,
    /// glTF's `normalTexture.scale`: how strongly the normal texture tilts the normal.
    pub normal_scale: f32,
    /// glTF's `occlusionTexture.strength`: how much the occlusion texture darkens ambient light.
    pub occlusion_strength: f32,
    /// Whether decals change it; skin, for example, opts out (ENG-REN, Decals).
    pub receives_decals: bool,
    /// The custom material shader it draws with, or `None` for the standard material.
    pub custom: Option<CustomMaterial>,
}

/// A material's textures, each in glTF's meaning and sampled with the mesh's texture
/// coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MaterialTextures {
    /// Base color and alpha, in sRGB (usage `color`).
    pub base_color: Option<TextureHandle>,
    /// Roughness in green, metallic in blue, linear (usage `data`).
    pub metallic_roughness: Option<TextureHandle>,
    /// The tangent-space normal (usage `normal`).
    pub normal: Option<TextureHandle>,
    /// Ambient occlusion in red, linear (usage `mask` or `data`).
    pub occlusion: Option<TextureHandle>,
    /// Emitted radiance, in sRGB (usage `color`).
    pub emissive: Option<TextureHandle>,
}

impl MaterialTextures {
    /// The textures it sets.
    pub fn iter(&self) -> impl Iterator<Item = TextureHandle> {
        [
            self.base_color,
            self.metallic_roughness,
            self.normal,
            self.occlusion,
            self.emissive,
        ]
        .into_iter()
        .flatten()
    }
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
            textures: MaterialTextures::default(),
            normal_scale: 1.0,
            occlusion_strength: 1.0,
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

    /// The material, or `None` for a stale handle.
    pub fn material(&self, h: MaterialHandle) -> Option<&Material> {
        self.materials.get(h)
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
