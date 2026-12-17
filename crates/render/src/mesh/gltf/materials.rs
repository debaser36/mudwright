//! A glTF file's materials and embedded images, cooked to sub-assets of the material and
//! texture kinds (ENG-REN, Asset kinds; ENG-ASSET, Asset identity).
//!
//! Every material in the file becomes a material sub-asset named by the material's name, or
//! `material_<n>` for the n-th material when it has none. Its textures refer to external PNG
//! files by logical path, which cook with their own import settings; an embedded PNG becomes a
//! texture sub-asset named by its image's name, or `image_<n>`, cooked with the usage of the
//! first slot that uses it. Other image formats leave their slot empty, with a warning.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use mudwright_assets::{AssetRef, CookedPart, LogicalPath, normalize_name};
use mudwright_core::math::{Vec3, Vec4};
use mudwright_gltf::{Gltf, MAX_BYTES, Value, array, base64, floats, index, name, percent_decode};

use crate::material::{AlphaMode, MATERIAL_KIND, Material, MaterialAsset, TextureSlot};
use crate::texture::{DEFAULT_MAX_SIZE, TEXTURE_KIND, TextureUsage, png_size, texture_parts};

/// The most texels a file's embedded images may hold together, 8 images of 4,096×4,096, since
/// one cook job cooks them all; external images cook on their own (ENG-REN, Asset kinds).
pub const MAX_EMBEDDED_TEXELS: u64 = 1 << 27;

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// The cooked materials of a file.
#[derive(Debug, Default)]
pub(super) struct Materials {
    /// Per glTF material, the reference to its sub-asset.
    pub refs: Vec<AssetRef>,
    /// The material and embedded texture sub-assets.
    pub sub_assets: Vec<CookedPart>,
}

/// The usage a texture in a slot cooks with (ENG-REN, Asset kinds).
fn usage(slot: TextureSlot) -> TextureUsage {
    match slot {
        TextureSlot::BaseColor | TextureSlot::Emissive => TextureUsage::Color,
        TextureSlot::Normal => TextureUsage::Normal,
        TextureSlot::MetallicRoughness | TextureSlot::Occlusion => TextureUsage::Data,
    }
}

/// A material's texture info for a slot.
fn slot_info(material: &Value, slot: TextureSlot) -> Option<&Value> {
    let pbr = material.get("pbrMetallicRoughness");
    match slot {
        TextureSlot::BaseColor => pbr?.get("baseColorTexture"),
        TextureSlot::MetallicRoughness => pbr?.get("metallicRoughnessTexture"),
        TextureSlot::Normal => material.get("normalTexture"),
        TextureSlot::Occlusion => material.get("occlusionTexture"),
        TextureSlot::Emissive => material.get("emissiveTexture"),
    }
}

/// `path` with `.` and `..` resolved; `None` if it leaves the content root.
fn tidy(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

struct Cook<'a, 'w> {
    g: &'a Gltf<'a>,
    file: &'a Path,
    logical: &'a LogicalPath,
    warnings: &'w mut Vec<String>,
    /// Per glTF image used so far: its reference, and for an embedded one its usage.
    images: BTreeMap<usize, Option<(AssetRef, Option<TextureUsage>)>>,
}

/// Cooks the file's materials and the embedded images they use; `logical` is the file's
/// logical path.
pub(super) fn cook(
    g: &Gltf<'_>,
    file: &Path,
    logical: &LogicalPath,
    warnings: &mut Vec<String>,
) -> Result<Materials, String> {
    let mut c = Cook {
        g,
        file,
        logical,
        warnings,
        images: BTreeMap::new(),
    };
    let mut out = Materials::default();
    for (i, m) in array(g.doc, "materials").iter().enumerate() {
        let raw = match name(m) {
            "" => format!("material_{i}"),
            n => n.to_owned(),
        };
        let asset = c.material(m, &raw)?;
        let mut references: Vec<AssetRef> = asset.textures.iter().flatten().cloned().collect();
        references.sort();
        references.dedup();
        out.refs.push(c.sub_ref(&raw)?);
        out.sub_assets.push(CookedPart {
            sub_asset: Some(raw),
            parts: vec![asset.encode()],
            references,
            kind: Some(MATERIAL_KIND.to_owned()),
        });
    }
    let used: Vec<(usize, TextureUsage)> = c
        .images
        .iter()
        .filter_map(|(&i, r)| Some((i, r.as_ref()?.1?)))
        .collect();
    let (mut texels, mut bytes) = (0, 0);
    for &(i, _) in &used {
        let image = &array(g.doc, "images")[i];
        let png = c.embedded(image).unwrap_or_default();
        let (w, h) =
            png_size(&png).map_err(|e| format!("image `{}`: {e}", image_name(image, i)))?;
        texels += u64::from(w) * u64::from(h);
        bytes += png.len();
        // Images may share their bytes, so both totals are bounded.
        if texels > MAX_EMBEDDED_TEXELS || bytes > MAX_BYTES {
            return Err(format!(
                "its embedded images hold more than {MAX_EMBEDDED_TEXELS} texels or {MAX_BYTES} bytes together"
            ));
        }
    }
    for (i, usage) in used {
        let image = &array(g.doc, "images")[i];
        let raw = image_name(image, i);
        let png = c.embedded(image).unwrap_or_default();
        let (parts, warnings) = texture_parts(&png, usage, DEFAULT_MAX_SIZE)
            .map_err(|e| format!("image `{raw}`: {e}"))?;
        c.warnings
            .extend(warnings.into_iter().map(|w| format!("image `{raw}`: {w}")));
        out.sub_assets.push(CookedPart {
            sub_asset: Some(raw),
            parts,
            references: Vec::new(),
            kind: Some(TEXTURE_KIND.to_owned()),
        });
    }
    Ok(out)
}

fn image_name(image: &Value, i: usize) -> String {
    match name(image) {
        "" => format!("image_{i}"),
        n => n.to_owned(),
    }
}

impl Cook<'_, '_> {
    fn sub_ref(&self, raw: &str) -> Result<AssetRef, String> {
        AssetRef::parse(&format!("{}#{}", self.logical, normalize_name(raw)))
            .map_err(|e| format!("can't refer to `{raw}`: {e}"))
    }

    fn material(&mut self, m: &Value, raw: &str) -> Result<MaterialAsset, String> {
        let pbr = m.get("pbrMetallicRoughness").unwrap_or(&Value::Null);
        let factor = |v: &Value, key: &str, default: f32| {
            v.get(key)
                .and_then(Value::as_f64)
                .map_or(default, |x| x as f32)
        };
        let alpha = match m.get("alphaMode").and_then(Value::as_str) {
            None | Some("OPAQUE") => AlphaMode::Opaque,
            Some("MASK") => AlphaMode::Mask {
                cutoff: factor(m, "alphaCutoff", 0.5),
            },
            Some("BLEND") => AlphaMode::Blend,
            Some(other) => {
                return Err(format!(
                    "material `{raw}` has an unknown alpha mode `{other}`"
                ));
            }
        };
        let mut asset = MaterialAsset {
            material: Material {
                base_color: Vec4::from_array(floats(pbr, "baseColorFactor", [1.0; 4])),
                metallic: factor(pbr, "metallicFactor", 1.0),
                roughness: factor(pbr, "roughnessFactor", 1.0),
                emissive: Vec3::from_array(floats(m, "emissiveFactor", [0.0; 3])),
                alpha,
                normal_scale: m
                    .get("normalTexture")
                    .map_or(1.0, |t| factor(t, "scale", 1.0)),
                occlusion_strength: m
                    .get("occlusionTexture")
                    .map_or(1.0, |t| factor(t, "strength", 1.0)),
                ..Material::default()
            },
            textures: Default::default(),
        };
        for slot in TextureSlot::ALL {
            if let Some(info) = slot_info(m, slot) {
                asset.textures[slot as usize] = self.texture(info, slot, raw)?;
            }
        }
        Ok(asset)
    }

    /// The texture asset a texture info refers to, or `None`, with a warning, for an image
    /// that can't be one.
    fn texture(
        &mut self,
        info: &Value,
        slot: TextureSlot,
        material: &str,
    ) -> Result<Option<AssetRef>, String> {
        let t = index(info, "index")
            .and_then(|t| array(self.g.doc, "textures").get(t))
            .ok_or_else(|| format!("material `{material}` uses a texture that doesn't exist"))?;
        if index(info, "texCoord").unwrap_or(0) != 0 {
            self.warnings.push(format!(
                "material `{material}`'s {slot:?} texture uses a texture coordinate set other \
                 than the first; it is sampled with the first"
            ));
        }
        let Some(i) = index(t, "source") else {
            self.warnings.push(format!(
                "material `{material}`'s {slot:?} texture has no PNG source; the slot is left empty"
            ));
            return Ok(None);
        };
        let image = array(self.g.doc, "images")
            .get(i)
            .ok_or_else(|| format!("material `{material}` uses image {i}, which doesn't exist"))?;
        if !self.images.contains_key(&i) {
            let found = self.image(image, i, slot)?;
            self.images.insert(i, found);
        }
        match self.images.get_mut(&i) {
            Some(Some((r, embedded))) => {
                if let Some(first) = embedded
                    && *first != usage(slot)
                {
                    self.warnings.push(format!(
                        "image `{}` is used as {:?} and as {:?}; it cooks as {:?}",
                        image_name(image, i),
                        first,
                        usage(slot),
                        first
                    ));
                }
                Ok(Some(r.clone()))
            }
            _ => {
                self.warnings.push(format!(
                    "material `{material}`'s {slot:?} texture isn't a PNG image; the slot is left empty"
                ));
                Ok(None)
            }
        }
    }

    /// An image's reference, with the usage of an embedded one; `None` for an image that
    /// isn't PNG.
    fn image(
        &self,
        image: &Value,
        i: usize,
        slot: TextureSlot,
    ) -> Result<Option<(AssetRef, Option<TextureUsage>)>, String> {
        match image.get("uri").and_then(Value::as_str) {
            Some(uri) if !uri.starts_with("data:") => {
                let joined = self
                    .file
                    .parent()
                    .unwrap_or(Path::new(""))
                    .join(percent_decode(uri));
                let png = joined
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("png"));
                if !png {
                    return Ok(None);
                }
                let path = tidy(&joined)
                    .ok_or_else(|| format!("image `{uri}` lies outside the content root"))?;
                let logical = LogicalPath::of_source(&path)
                    .map_err(|e| format!("image `{uri}` has no valid logical path: {e}"))?;
                let r = AssetRef::parse(logical.as_str()).map_err(|e| e.to_string())?;
                Ok(Some((r, None)))
            }
            _ => match self.embedded(image) {
                Some(bytes) if bytes.starts_with(PNG_SIGNATURE) => Ok(Some((
                    self.sub_ref(&image_name(image, i))?,
                    Some(usage(slot)),
                ))),
                _ => Ok(None),
            },
        }
    }

    /// An embedded image's bytes, from a data URI or a buffer view.
    fn embedded(&self, image: &Value) -> Option<Cow<'_, [u8]>> {
        if let Some(uri) = image.get("uri").and_then(Value::as_str) {
            let (_, data) = uri.strip_prefix("data:")?.split_once(',')?;
            return base64(data).map(Cow::Owned);
        }
        let view = array(self.g.doc, "bufferViews").get(index(image, "bufferView")?)?;
        let buffer = self.g.buffers.get(index(view, "buffer")?)?;
        let start = index(view, "byteOffset").unwrap_or(0);
        buffer
            .get(start..start.checked_add(index(view, "byteLength")?)?)
            .map(Cow::Borrowed)
    }
}
