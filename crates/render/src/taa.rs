//! Temporal anti-aliasing (ENG-REN, Anti-aliasing): the per-frame sub-pixel jitter, the
//! history of resolved frames, and the resolve pass that blends them (`shaders/taa.wgsl`).
//!
//! The history is discarded for the whole image, and the frame starts fresh with the jitter
//! sequence's first offset, on a camera cut, after a skipped frame, when the 3D image changes
//! size, and in the first frame drawn with TAA after one drawn without it (ENG-REN-054). An
//! instance teleported this frame resets it only where the reactive mask marks it (see
//! [`crate::opaque`]). The resolve also reads the previous frame's reactive mask where the
//! history comes from, so a transparent surface or particle that has moved on doesn't leave its
//! color in the history behind it (ENG-REN-053).

use mudwright_core::math::Vec2;

use crate::gpu::{Gpu, GpuBuffer, GpuTexture};
use crate::opaque::REACTIVE_FORMAT;
use crate::passes::{IMAGE_FORMAT, create_2d, fullscreen_pass, fullscreen_pipeline};

/// The jitter offsets that repeat, from the Halton sequence in bases 2 and 3.
pub const JITTER_SAMPLES: u32 = 16;

const SHADER: &str = concat!(
    include_str!("shaders/fullscreen.wgsl"),
    include_str!("shaders/taa.wgsl")
);

/// Element `index` (from 1) of the Halton sequence in `base`, in 0–1.
fn halton(mut index: u32, base: u32) -> f32 {
    let mut fraction = 1.0;
    let mut result = 0.0;
    while index > 0 {
        fraction /= base as f32;
        result += fraction * (index % base) as f32;
        index /= base;
    }
    result
}

/// The sub-pixel offset of frame `n` of the jitter sequence, in pixels, each axis in -0.5–0.5.
pub fn jitter_offset(n: u32) -> Vec2 {
    let i = n % JITTER_SAMPLES + 1;
    Vec2::new(halton(i, 2) - 0.5, halton(i, 3) - 0.5)
}

/// What the resolve reads besides the history.
pub(crate) struct Inputs<'a> {
    pub(crate) image: &'a wgpu::Texture,
    pub(crate) motion: &'a wgpu::Texture,
    pub(crate) depth: &'a wgpu::Texture,
    pub(crate) reactive: &'a wgpu::Texture,
    pub(crate) exposure: f32,
    pub(crate) near: f32,
    pub(crate) far: f32,
}

/// The resolve pipeline and the two history textures it writes in turn.
pub(crate) struct TaaPass {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    params: GpuBuffer,
    history: Option<[GpuTexture; 2]>,
    /// The reactive mask of the frame the history last resolved.
    previous_reactive: Option<GpuTexture>,
    /// The history texture this frame writes; the other holds the last frame's.
    write: usize,
    /// Whether the history holds the frame before this one.
    valid: bool,
    /// The jitter sequence's position.
    frame: u32,
}

impl TaaPass {
    pub(crate) fn new(gpu: &mut Gpu) -> Self {
        let params = gpu.create_buffer(&wgpu::BufferDescriptor {
            label: Some("taa params"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let device = gpu.device();
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let texture = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let float = wgpu::TextureSampleType::Float { filterable: true };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("taa"),
            entries: &[
                texture(0, float),
                texture(1, float),
                texture(2, float),
                texture(3, wgpu::TextureSampleType::Depth),
                texture(4, float),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: fragment,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: fragment,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture(7, float),
            ],
        });
        let pipeline = fullscreen_pipeline(device, "taa", SHADER, "resolve", &layout, IMAGE_FORMAT);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("taa history"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        Self {
            layout,
            pipeline,
            sampler,
            params,
            history: None,
            previous_reactive: None,
            write: 0,
            valid: false,
            frame: 0,
        }
    }

    /// Discards the history: the next frame drawn with TAA starts fresh.
    pub(crate) fn discard(&mut self) {
        self.valid = false;
    }

    /// Test hook: the next frame takes offset `n` of the jitter sequence.
    #[cfg(test)]
    pub(crate) fn set_jitter_frame(&mut self, n: u32) {
        self.frame = n;
    }

    /// The jitter sequence's position for the next frame, unless it starts fresh.
    #[cfg(test)]
    pub(crate) fn jitter_frame(&self) -> u32 {
        self.frame
    }

    /// Starts a frame drawn with TAA into a 3D image of `size`, which a camera `cut` starts
    /// fresh, and returns its jitter in normalized device coordinates.
    pub(crate) fn begin(&mut self, gpu: &mut Gpu, size: (u32, u32), cut: bool) -> Vec2 {
        let sized = self
            .history
            .as_ref()
            .is_some_and(|h| (h[0].texture.width(), h[0].texture.height()) == size);
        if !sized {
            if let Some(old) = self.history.take() {
                for t in old {
                    gpu.release_texture(t);
                }
            }
            if let Some(old) = self.previous_reactive.take() {
                gpu.release_texture(old);
            }
            let usage =
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
            self.history = Some(std::array::from_fn(|_| {
                create_2d(gpu, "taa history", size, IMAGE_FORMAT, usage)
            }));
            let usage = wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING;
            self.previous_reactive = Some(create_2d(
                gpu,
                "taa previous reactive mask",
                size,
                REACTIVE_FORMAT,
                usage,
            ));
            self.valid = false;
        }
        if cut {
            self.valid = false;
        }
        if !self.valid {
            self.frame = 0;
        }
        let offset = jitter_offset(self.frame);
        self.frame = (self.frame + 1) % JITTER_SAMPLES;
        Vec2::new(
            2.0 * offset.x / size.0 as f32,
            -2.0 * offset.y / size.1 as f32,
        )
    }

    /// Records the resolve into the history texture of this frame, which it returns for
    /// post-processing; `None` before [`TaaPass::begin`].
    pub(crate) fn record(
        &mut self,
        gpu: &mut Gpu,
        encoder: &mut wgpu::CommandEncoder,
        inputs: &Inputs<'_>,
    ) -> Option<&wgpu::Texture> {
        let history = self.history.as_ref()?;
        let previous_reactive = self.previous_reactive.as_ref()?;
        let (read, write) = (&history[1 - self.write], &history[self.write]);
        let mut params = [0u8; 16];
        params[0..4].copy_from_slice(&inputs.exposure.to_le_bytes());
        params[4..8].copy_from_slice(&u32::from(!self.valid).to_le_bytes());
        params[8..12].copy_from_slice(&inputs.near.to_le_bytes());
        params[12..16].copy_from_slice(&inputs.far.to_le_bytes());
        gpu.queue().write_buffer(&self.params.buffer, 0, &params);
        let view = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
        let views = [
            view(inputs.image),
            view(&read.texture),
            view(inputs.motion),
            view(inputs.depth),
            view(inputs.reactive),
        ];
        let previous = view(&previous_reactive.texture);
        let mut entries: Vec<_> = (0..)
            .zip(&views)
            .map(|(binding, v)| wgpu::BindGroupEntry {
                binding,
                resource: wgpu::BindingResource::TextureView(v),
            })
            .collect();
        entries.push(wgpu::BindGroupEntry {
            binding: 5,
            resource: wgpu::BindingResource::Sampler(&self.sampler),
        });
        entries.push(wgpu::BindGroupEntry {
            binding: 6,
            resource: self.params.buffer.as_entire_binding(),
        });
        entries.push(wgpu::BindGroupEntry {
            binding: 7,
            resource: wgpu::BindingResource::TextureView(&previous),
        });
        let bind_group = gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("taa"),
            layout: &self.layout,
            entries: &entries,
        });
        fullscreen_pass(encoder, "taa resolve", write, &self.pipeline, &bind_group);
        encoder.copy_texture_to_texture(
            inputs.reactive.as_image_copy(),
            previous_reactive.texture.as_image_copy(),
            inputs.reactive.size(),
        );
        self.valid = true;
        let written = self.write;
        self.write = 1 - self.write;
        self.history.as_ref().map(|h| &h[written].texture)
    }
}

#[cfg(test)]
pub(crate) mod gpu_tests;
#[cfg(test)]
mod tests;
