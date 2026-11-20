//! Bloom, part of post-processing (ENG-REN, Post-processing).
//!
//! The 3D image, after TAA's resolve where it runs, is filtered into a chain of up to
//! [`BLOOM_LEVELS`] levels, the first at half the render size and each next one half the size
//! of the one before. The chain is then walked back up, each level adding its coarser
//! neighbor, so the first level holds the sum of every level's blur. Post-processing blends it
//! into the image before exposure and tone mapping, by [`BLOOM_STRENGTH`] divided by the
//! number of levels. With bloom off in the frame's settings, nothing is filtered and the blend
//! is skipped, so the setting takes effect in the next frame drawn (ENG-REN-009).

use crate::gpu::{Gpu, GpuTexture};
use crate::passes::{IMAGE_FORMAT, fullscreen_pipeline_blended};

/// The most levels in the bloom chain.
pub const BLOOM_LEVELS: u32 = 6;

/// The share of the image that bloom's blur replaces.
pub const BLOOM_STRENGTH: f32 = 0.04;

const SHADER: &str = concat!(
    include_str!("shaders/fullscreen.wgsl"),
    include_str!("shaders/bloom.wgsl")
);

/// The pipelines and sampler of the bloom chain.
pub(crate) struct BloomPass {
    layout: wgpu::BindGroupLayout,
    first: wgpu::RenderPipeline,
    down: wgpu::RenderPipeline,
    up: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
}

/// The chain for one render size: one texture with a mip level per level of the chain.
pub(crate) struct BloomTargets {
    chain: GpuTexture,
    /// One view per level, for drawing into it.
    levels: Vec<wgpu::TextureView>,
    /// Level `n` reads level `n - 1` while going down, for `n` from 1.
    down: Vec<wgpu::BindGroup>,
    /// Level `n` reads level `n + 1` while going up.
    up: Vec<wgpu::BindGroup>,
}

impl BloomTargets {
    /// Frees the chain once the frames in flight that use it have finished.
    pub(crate) fn release(self, gpu: &mut Gpu) {
        gpu.release_texture(self.chain);
    }

    /// The first level, which holds the finished blur.
    pub(crate) fn result(&self) -> &wgpu::TextureView {
        &self.levels[0]
    }

    /// How many levels the chain has.
    pub(crate) fn count(&self) -> usize {
        self.levels.len()
    }
}

/// The number of levels for a 3D image of `size`: each at least 1 pixel on its shorter side.
pub(crate) fn chain_levels(size: (u32, u32)) -> u32 {
    let mut side = size.0.min(size.1) / 2;
    let mut levels = 0;
    while side >= 1 && levels < BLOOM_LEVELS {
        levels += 1;
        side /= 2;
    }
    levels.max(1)
}

impl BloomPass {
    /// Creates the three pipelines at Boot.
    pub(crate) fn new(gpu: &mut Gpu) -> Self {
        let device = gpu.device();
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bloom"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: fragment,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: fragment,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline = |label, entry, blend| {
            fullscreen_pipeline_blended(device, label, SHADER, entry, &layout, IMAGE_FORMAT, blend)
        };
        let add = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let first = pipeline("bloom first downsample", "downsample_first", None);
        let down = pipeline("bloom downsample", "downsample", None);
        let up = pipeline(
            "bloom upsample",
            "upsample",
            Some(wgpu::BlendState {
                color: add,
                alpha: add,
            }),
        );
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("bloom"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        Self {
            layout,
            first,
            down,
            up,
            sampler,
        }
    }

    /// Creates the chain for a 3D image of `size`.
    pub(crate) fn targets(&self, gpu: &mut Gpu, size: (u32, u32)) -> BloomTargets {
        let count = chain_levels(size);
        let chain = gpu.create_texture(&wgpu::TextureDescriptor {
            label: Some("bloom chain"),
            size: wgpu::Extent3d {
                width: (size.0 / 2).max(1),
                height: (size.1 / 2).max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: IMAGE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let levels: Vec<_> = (0..count)
            .map(|level| {
                chain.texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("bloom level"),
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..wgpu::TextureViewDescriptor::default()
                })
            })
            .collect();
        let device = gpu.device();
        let down = levels
            .iter()
            .take(levels.len().saturating_sub(1))
            .map(|v| self.bind_group(device, v))
            .collect();
        let up = levels
            .iter()
            .skip(1)
            .map(|v| self.bind_group(device, v))
            .collect();
        BloomTargets {
            chain,
            levels,
            down,
            up,
        }
    }

    fn bind_group(
        &self,
        device: &crate::gpu::Device,
        source: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bloom"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    /// Records the chain down from `image`, the 3D image post-processing reads, and back up.
    pub(crate) fn record(
        &self,
        device: &crate::gpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        targets: &BloomTargets,
        image: &wgpu::Texture,
    ) {
        let source = image.create_view(&wgpu::TextureViewDescriptor::default());
        let first = self.bind_group(device, &source);
        draw(encoder, &targets.levels[0], &self.first, &first, false);
        for (n, bind_group) in targets.down.iter().enumerate() {
            draw(
                encoder,
                &targets.levels[n + 1],
                &self.down,
                bind_group,
                false,
            );
        }
        for (n, bind_group) in targets.up.iter().enumerate().rev() {
            draw(encoder, &targets.levels[n], &self.up, bind_group, true);
        }
    }
}

/// Draws one full-screen triangle into `target`, adding to its contents with `keep`.
fn draw(
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    bind_group: &wgpu::BindGroup,
    keep: bool,
) {
    let load = if keep {
        wgpu::LoadOp::Load
    } else {
        wgpu::LoadOp::Clear(wgpu::Color::BLACK)
    };
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("bloom"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[]);
    pass.draw(0..3, 0..1);
}

#[cfg(test)]
mod gpu_tests;
