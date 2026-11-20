//! Materials' textures on the GPU (ENG-REN, Materials, Asset kinds): the uploaded textures,
//! the defaults of an empty slot, the checkerboard placeholder, and one bind group per set of
//! textures that draws use.
//!
//! A texture is uploaded with its base part, the levels from its base level down to 1×1, so
//! its GPU memory is what the residency policy counts for it. A compressed texture whose base
//! level isn't made of whole blocks is allocated with its full mip chain instead, and drawn
//! from its base level.
//!
//! A slot without a texture binds the default that makes its factor the whole value: white,
//! or for the normal slot a flat normal. A slot whose texture isn't uploaded binds the
//! checkerboard placeholder, as does the base color of the placeholder material, which a draw
//! without a material uses.

use std::collections::HashMap;

use crate::gpu::{Gpu, GpuTexture};
use crate::material::Material;
use crate::residency::TextureHandle;
use crate::texture::TextureData;

/// The texture slots a material binds, in [`crate::MaterialTextures`]' order.
pub(crate) const SLOTS: usize = 5;
/// The normal slot's index.
const NORMAL: usize = 2;

/// What one slot of a draw binds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Slot {
    /// The default that leaves the factor as it is.
    Default,
    /// A material's texture, or the placeholder while it isn't uploaded.
    Texture(TextureHandle),
    /// The checkerboard placeholder.
    Placeholder,
}

/// The textures a draw binds.
pub(crate) type TextureSet = [Slot; SLOTS];

/// The set of a material with only factors, which the teleport reset binds.
pub(crate) const DEFAULT_SET: TextureSet = [Slot::Default; SLOTS];

/// The textures a draw with `material` binds; `None` is the placeholder material, the
/// standard material with the checkerboard texture.
pub(crate) fn texture_set(material: Option<&Material>) -> TextureSet {
    let Some(m) = material else {
        let mut set = DEFAULT_SET;
        set[0] = Slot::Placeholder;
        return set;
    };
    let t = m.textures;
    [
        t.base_color,
        t.metallic_roughness,
        t.normal,
        t.occlusion,
        t.emissive,
    ]
    .map(|s| s.map_or(Slot::Default, Slot::Texture))
}

struct Uploaded {
    texture: GpuTexture,
    view: wgpu::TextureView,
}

/// The uploaded textures and the bind groups of the sets drawn with them.
pub(crate) struct MaterialMaps {
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    white: Uploaded,
    flat: Uploaded,
    placeholder: Uploaded,
    textures: HashMap<TextureHandle, Uploaded>,
    groups: HashMap<TextureSet, wgpu::BindGroup>,
}

impl std::fmt::Debug for MaterialMaps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MaterialMaps")
            .field("textures", &self.textures.len())
            .finish_non_exhaustive()
    }
}

/// A 1×1 texture of one texel.
fn single(gpu: &mut Gpu, label: &str, format: wgpu::TextureFormat, texel: &[u8]) -> Uploaded {
    let size = wgpu::Extent3d {
        width: 1,
        height: 1,
        depth_or_array_layers: 1,
    };
    let texture = gpu.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    gpu.queue().write_texture(
        texture.texture.as_image_copy(),
        texel,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: None,
            rows_per_image: None,
        },
        size,
    );
    let view = texture
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    Uploaded { texture, view }
}

/// Uploads a texture's base part.
fn upload(gpu: &mut Gpu, data: &TextureData) -> Uploaded {
    let format = data.format.wgpu();
    let (bw, bh) = format.block_dimensions();
    let (w, h) = data.level_size(data.base);
    // A base level of partial blocks can't start a texture; it starts at level 0 then.
    let first = if w % bw == 0 && h % bh == 0 {
        data.base
    } else {
        0
    };
    let (width, height) = data.level_size(first);
    let texture = gpu.create_texture(&wgpu::TextureDescriptor {
        label: Some("material texture"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: u32::from(data.level_count() - first),
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let block = format.block_copy_size(None).unwrap_or(4);
    for (level, bytes) in (data.base..).zip(&data.levels) {
        let (w, h) = data.level_size(level);
        let extent = wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        }
        .physical_size(format);
        gpu.queue().write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture.texture,
                mip_level: u32::from(level - first),
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(extent.width / bw * block),
                rows_per_image: Some(extent.height / bh),
            },
            extent,
        );
    }
    let view = texture.texture.create_view(&wgpu::TextureViewDescriptor {
        base_mip_level: u32::from(data.base - first),
        ..Default::default()
    });
    Uploaded { texture, view }
}

impl MaterialMaps {
    /// Creates the layout, the sampler, the defaults, and the placeholder.
    pub(crate) fn new(gpu: &mut Gpu) -> Self {
        let entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let mut entries: Vec<_> = (0..SLOTS as u32).map(entry).collect();
        entries.push(wgpu::BindGroupLayoutEntry {
            binding: SLOTS as u32,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        });
        let device = gpu.device();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("material textures"),
            entries: &entries,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("material textures"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 16,
            ..Default::default()
        });
        let white = single(gpu, "white", wgpu::TextureFormat::Rgba8Unorm, &[255; 4]);
        // (0.5, 0.5, 1, 1) in half floats: a flat normal, exactly.
        let half = |bits: u16| bits.to_le_bytes();
        let flat_texel: Vec<u8> = [0x3800, 0x3800, 0x3c00, 0x3c00]
            .into_iter()
            .flat_map(half)
            .collect();
        let flat = single(
            gpu,
            "flat normal",
            wgpu::TextureFormat::Rgba16Float,
            &flat_texel,
        );
        let placeholder = upload(gpu, &TextureData::placeholder());
        Self {
            layout,
            sampler,
            white,
            flat,
            placeholder,
            textures: HashMap::new(),
            groups: HashMap::new(),
        }
    }

    /// The layout of a texture set's bind group.
    pub(crate) fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.layout
    }

    /// Uploads a texture's base part under `h`, replacing an earlier upload; the old texture
    /// is freed once the frames in flight have finished.
    pub(crate) fn upload(&mut self, gpu: &mut Gpu, h: TextureHandle, data: &TextureData) {
        let new = upload(gpu, data);
        if let Some(old) = self.textures.insert(h, new) {
            gpu.release_texture(old.texture);
        }
        self.groups.clear();
    }

    /// Frees a texture once the frames in flight that use it have finished.
    pub(crate) fn remove(&mut self, gpu: &mut Gpu, h: TextureHandle) {
        if let Some(old) = self.textures.remove(&h) {
            gpu.release_texture(old.texture);
            self.groups.clear();
        }
    }

    /// Creates the bind group of `set` unless it exists.
    pub(crate) fn prepare(&mut self, device: &crate::gpu::Device, set: &TextureSet) {
        if self.groups.contains_key(set) {
            return;
        }
        let views: Vec<&wgpu::TextureView> = set
            .iter()
            .enumerate()
            .map(|(i, slot)| match slot {
                Slot::Default if i == NORMAL => &self.flat.view,
                Slot::Default => &self.white.view,
                Slot::Texture(h) => self
                    .textures
                    .get(h)
                    .map_or(&self.placeholder.view, |t| &t.view),
                Slot::Placeholder => &self.placeholder.view,
            })
            .collect();
        let mut entries: Vec<_> = (0..)
            .zip(&views)
            .map(|(binding, view)| wgpu::BindGroupEntry {
                binding,
                resource: wgpu::BindingResource::TextureView(view),
            })
            .collect();
        entries.push(wgpu::BindGroupEntry {
            binding: SLOTS as u32,
            resource: wgpu::BindingResource::Sampler(&self.sampler),
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("material textures"),
            layout: &self.layout,
            entries: &entries,
        });
        self.groups.insert(*set, group);
    }

    /// The view of an uploaded texture, or of the checkerboard placeholder.
    pub(crate) fn view(&self, h: TextureHandle) -> &wgpu::TextureView {
        self.textures
            .get(&h)
            .map_or(&self.placeholder.view, |t| &t.view)
    }

    /// The bind group of `set`, once prepared.
    pub(crate) fn group(&self, set: &TextureSet) -> Option<&wgpu::BindGroup> {
        self.groups.get(set)
    }
}

#[cfg(test)]
mod tests;
