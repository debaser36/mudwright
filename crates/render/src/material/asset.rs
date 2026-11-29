//! The material asset kind (ENG-REN, Asset kinds): a material's type, factors, alpha mode,
//! and texture references, cooked from a glTF file's materials (see [`crate::mesh::gltf`]).
//!
//! A cooked material names its textures by asset reference; whoever owns the loaded assets
//! turns them into scene handles with [`MaterialAsset::resolve`]. A material that fails to
//! load has a placeholder: an instance whose material list leaves it out draws the standard
//! material with the checkerboard texture.

use std::sync::Arc;

use mudwright_assets::{AssetKind, AssetRef, CookFn, LoadFn};
use mudwright_core::math::{Vec3, Vec4};

use super::{AlphaMode, Material, MaterialTextures};
use crate::residency::TextureHandle;

/// The material kind's name.
pub const MATERIAL_KIND: &str = "material";
/// The material cook version. Materials cook inside glTF files, whose mesh kind's version
/// covers this format too.
pub const MATERIAL_COOK_VERSION: u32 = 1;

const MAGIC: &[u8; 4] = b"MWMT";

/// A material's texture slots, in glTF's meaning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureSlot {
    /// Base color and alpha.
    BaseColor,
    /// Roughness in green, metallic in blue.
    MetallicRoughness,
    /// The tangent-space normal.
    Normal,
    /// Ambient occlusion in red.
    Occlusion,
    /// Emitted radiance.
    Emissive,
}

impl TextureSlot {
    /// Every slot, in the order [`MaterialAsset::textures`] holds them.
    pub const ALL: [Self; 5] = [
        Self::BaseColor,
        Self::MetallicRoughness,
        Self::Normal,
        Self::Occlusion,
        Self::Emissive,
    ];
}

/// A cooked material: the scene material without texture handles, and the textures it
/// references, one per [`TextureSlot`].
#[derive(Clone, Debug, PartialEq)]
pub struct MaterialAsset {
    /// The factors, alpha mode, and scales; its texture handles are all `None`.
    pub material: Material,
    /// Per [`TextureSlot`], in [`TextureSlot::ALL`]'s order, the texture asset it uses.
    pub textures: [Option<AssetRef>; 5],
}

impl MaterialAsset {
    /// The texture asset of one slot.
    pub fn texture(&self, slot: TextureSlot) -> Option<&AssetRef> {
        self.textures[slot as usize].as_ref()
    }

    /// The scene material, with each referenced texture's scene handle from `texture`. A
    /// texture that failed to load needs a handle that draws the checkerboard: one uploaded
    /// with the texture placeholder, or one that isn't uploaded (ENG-REN-033).
    pub fn resolve(&self, mut texture: impl FnMut(&AssetRef) -> TextureHandle) -> Material {
        let mut slot = |s: TextureSlot| self.texture(s).map(&mut texture);
        let textures = MaterialTextures {
            base_color: slot(TextureSlot::BaseColor),
            metallic_roughness: slot(TextureSlot::MetallicRoughness),
            normal: slot(TextureSlot::Normal),
            occlusion: slot(TextureSlot::Occlusion),
            emissive: slot(TextureSlot::Emissive),
        };
        Material {
            textures,
            ..self.material
        }
    }

    /// The cooked bytes.
    pub fn encode(&self) -> Vec<u8> {
        let m = &self.material;
        let mut out = MAGIC.to_vec();
        let mut f = |x: f32| out.extend_from_slice(&x.to_le_bytes());
        for x in m.base_color.to_array() {
            f(x);
        }
        f(m.metallic);
        f(m.roughness);
        for x in m.emissive.to_array() {
            f(x);
        }
        f(m.normal_scale);
        f(m.occlusion_strength);
        let (alpha, cutoff) = match m.alpha {
            AlphaMode::Opaque => (0, 0.0),
            AlphaMode::Mask { cutoff } => (1, cutoff),
            AlphaMode::Blend => (2, 0.0),
        };
        f(cutoff);
        out.push(alpha);
        out.push(u8::from(m.receives_decals));
        for t in &self.textures {
            let text = t.as_ref().map(AssetRef::to_string).unwrap_or_default();
            out.extend_from_slice(&(text.len() as u32).to_le_bytes());
            out.extend_from_slice(text.as_bytes());
        }
        out
    }

    /// Reads cooked bytes; an error for corrupt ones.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        let mut at = 0;
        let mut take = |n: usize| -> Result<&[u8], String> {
            let end = at + n;
            let out = bytes.get(at..end).ok_or("the cooked material ends early")?;
            at = end;
            Ok(out)
        };
        if take(4)? != MAGIC {
            return Err("not a cooked material".into());
        }
        let mut floats = [0.0f32; 12];
        for x in &mut floats {
            let b = take(4)?;
            *x = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        }
        let [
            r,
            g,
            b,
            a,
            metallic,
            roughness,
            er,
            eg,
            eb,
            normal_scale,
            occlusion,
            cutoff,
        ] = floats;
        let flags = take(2)?;
        let alpha = match flags[0] {
            0 => AlphaMode::Opaque,
            1 => AlphaMode::Mask { cutoff },
            2 => AlphaMode::Blend,
            n => return Err(format!("unknown alpha mode {n}")),
        };
        let receives_decals = match flags[1] {
            0 => false,
            1 => true,
            n => return Err(format!("bad decal flag {n}")),
        };
        let mut textures: [Option<AssetRef>; 5] = Default::default();
        for t in &mut textures {
            let n = take(4)?;
            let n = u32::from_le_bytes([n[0], n[1], n[2], n[3]]) as usize;
            let text = std::str::from_utf8(take(n)?).map_err(|_| "a texture name isn't UTF-8")?;
            if !text.is_empty() {
                *t = Some(AssetRef::parse(text).map_err(|e| e.to_string())?);
            }
        }
        if at != bytes.len() {
            return Err("trailing bytes after the material".into());
        }
        Ok(Self {
            material: Material {
                base_color: Vec4::new(r, g, b, a),
                metallic,
                roughness,
                emissive: Vec3::new(er, eg, eb),
                alpha,
                normal_scale,
                occlusion_strength: occlusion,
                receives_decals,
                ..Material::default()
            },
            textures,
        })
    }
}

/// The material asset kind, for registering with the assets crate. It cooks no files of its
/// own: materials are sub-assets of the glTF files that define them. A failed material has a
/// placeholder; the load function gives a [`MaterialAsset`].
pub fn material_kind() -> AssetKind {
    let cook: CookFn = Box::new(|_, _| Err("materials cook only inside glTF files".into()));
    let load: LoadFn = Arc::new(|_, bytes| {
        let bytes = bytes.into_vec();
        let value: Arc<dyn std::any::Any + Send + Sync> = Arc::new(MaterialAsset::decode(&bytes)?);
        Ok(value)
    });
    AssetKind {
        name: MATERIAL_KIND.to_owned(),
        extensions: Vec::new(),
        cook_version: MATERIAL_COOK_VERSION,
        settings: Default::default(),
        cook,
        load: Some(load),
        placeholder: true,
        adds_to: None,
    }
}
