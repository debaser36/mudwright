//! The main view's frame targets and the passes that end a frame (ENG-REN, Frame and passes,
//! Post-processing, Presentation).
//!
//! The 3D image is an HDR texture at the render size: the output size times the render scale,
//! each dimension rounded down (ENG-REN-023). It follows the output size, the window's size in
//! physical pixels, from the first frame drawn at a new size (ENG-REN-026). Post-processing
//! tone-maps it with Khronos PBR Neutral and applies color grading, both always on and not
//! settings (ENG-REN-040, ENG-REN-070), into an 8-bit image at the render size that holds
//! sRGB-encoded values. That image is then scaled to one of the [`OUTPUT_TEXTURES`] at the
//! output size, which the present thread shows.
//!
//! The scaling filters bilinearly for now; FSR 1's sharpening (ENG-REN, Presentation) replaces
//! it in a later unit. Only the engine's neutral grading table exists until render uploads
//! textures, so a game's tables apply from then.

use crate::gpu::{Gpu, GpuBuffer, GpuTexture};
use crate::present::OUTPUT_TEXTURES;
use crate::settings::GraphicsSettings;

/// The side of a color grading table, in texels; the table is a cube of this side.
pub const GRADING_SIZE: u32 = 32;

/// The format of the 3D image before post-processing.
const IMAGE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The format of the post-processed image and the output textures: sRGB-encoded values.
const OUTPUT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

const POST_SHADER: &str = concat!(
    include_str!("shaders/fullscreen.wgsl"),
    include_str!("shaders/post.wgsl")
);
const UPSCALE_SHADER: &str = concat!(
    include_str!("shaders/fullscreen.wgsl"),
    include_str!("shaders/upscale.wgsl")
);

/// The sizes of the last frame drawn, as render's statistics report them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameStats {
    /// The 3D image's size in pixels.
    pub image: (u32, u32),
    /// The output size, which the 3D image is upscaled to.
    pub output: (u32, u32),
}

/// The textures sized by the output, recreated when the output or render size changes.
struct Targets {
    image: GpuTexture,
    graded: GpuTexture,
    outputs: [GpuTexture; OUTPUT_TEXTURES],
    post: wgpu::BindGroup,
    upscale: wgpu::BindGroup,
    stats: FrameStats,
}

/// The main view's frame targets and passes; created at Boot with every pipeline they use.
pub struct Passes {
    post_layout: wgpu::BindGroupLayout,
    post: wgpu::RenderPipeline,
    upscale_layout: wgpu::BindGroupLayout,
    upscale: wgpu::RenderPipeline,
    neutral: GpuTexture,
    lut_sampler: wgpu::Sampler,
    linear: wgpu::Sampler,
    params: GpuBuffer,
    targets: Option<Targets>,
    skip_grading: bool,
}

impl std::fmt::Debug for Passes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Passes")
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

impl Passes {
    /// Creates the pipelines, the neutral grading table, and the samplers.
    pub fn new(gpu: &mut Gpu) -> Self {
        let neutral = neutral_table(gpu);
        let params = gpu.create_buffer(&wgpu::BufferDescriptor {
            label: Some("post params"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let device = gpu.device();
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let texture = |binding, view_dimension| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension,
                multisampled: false,
            },
            count: None,
        };
        let sampler = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: fragment,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let post_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post"),
            entries: &[
                texture(0, wgpu::TextureViewDimension::D2),
                texture(1, wgpu::TextureViewDimension::D3),
                texture(2, wgpu::TextureViewDimension::D3),
                sampler(3),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: fragment,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let upscale_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("upscale"),
            entries: &[texture(0, wgpu::TextureViewDimension::D2), sampler(1)],
        });
        let post = fullscreen_pipeline(
            device,
            "post",
            POST_SHADER,
            "tone_map_and_grade",
            &post_layout,
        );
        let upscale = fullscreen_pipeline(
            device,
            "upscale",
            UPSCALE_SHADER,
            "upscale",
            &upscale_layout,
        );
        let clamped = |label| wgpu::SamplerDescriptor {
            label: Some(label),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        };
        let lut_sampler = device.create_sampler(&clamped("grading"));
        let linear = device.create_sampler(&clamped("upscale"));
        Self {
            post_layout,
            post,
            upscale_layout,
            upscale,
            neutral,
            lut_sampler,
            linear,
            params,
            targets: None,
            skip_grading: false,
        }
    }

    /// The sizes of the last frame drawn; zero before the first.
    pub fn stats(&self) -> FrameStats {
        self.targets.as_ref().map(|t| t.stats).unwrap_or_default()
    }

    /// Test hook for ENG-REN-040: skips color grading.
    pub fn skip_grading(&mut self, skip: bool) {
        self.skip_grading = skip;
    }

    /// Draws the frame into output texture `texture` (from [`crate::Presenter`]) at `output`,
    /// the window's size in physical pixels, and submits it; call after
    /// [`Gpu::begin_frame`]. An output without area draws and submits nothing.
    pub fn draw(
        &mut self,
        gpu: &mut Gpu,
        output: (u32, u32),
        settings: &GraphicsSettings,
        texture: usize,
    ) -> FrameStats {
        if output.0 == 0 || output.1 == 0 || texture >= OUTPUT_TEXTURES {
            return self.stats();
        }
        let stats = FrameStats {
            image: settings.render_size(output),
            output,
        };
        if self.targets.as_ref().is_none_or(|t| t.stats != stats) {
            self.resize(gpu, stats);
        }
        let Some(targets) = &self.targets else {
            return stats;
        };

        let mut params = [0u8; 16];
        params[0..4].copy_from_slice(&1.0f32.to_le_bytes());
        params[8..12].copy_from_slice(&u32::from(!self.skip_grading).to_le_bytes());
        gpu.queue().write_buffer(&self.params.buffer, 0, &params);

        let mut encoder = gpu
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });
        fullscreen_pass(
            &mut encoder,
            "post",
            &targets.graded,
            &self.post,
            &targets.post,
        );
        fullscreen_pass(
            &mut encoder,
            "upscale",
            &targets.outputs[texture],
            &self.upscale,
            &targets.upscale,
        );
        gpu.submit_frame([encoder.finish()]);
        stats
    }

    /// Replaces the targets with ones of the new sizes; the old ones are freed once the frames
    /// in flight that use them have finished (ENG-REN-061).
    fn resize(&mut self, gpu: &mut Gpu, stats: FrameStats) {
        if let Some(old) = self.targets.take() {
            gpu.release_texture(old.image);
            gpu.release_texture(old.graded);
            for output in old.outputs {
                gpu.release_texture(output);
            }
        }
        let attachment =
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let image = create_2d(
            gpu,
            "3D image",
            stats.image,
            IMAGE_FORMAT,
            attachment | wgpu::TextureUsages::COPY_DST,
        );
        let graded = create_2d(
            gpu,
            "post-processed image",
            stats.image,
            OUTPUT_FORMAT,
            attachment | wgpu::TextureUsages::COPY_SRC,
        );
        let outputs = std::array::from_fn(|_| {
            create_2d(
                gpu,
                "output",
                stats.output,
                OUTPUT_FORMAT,
                attachment | wgpu::TextureUsages::COPY_SRC,
            )
        });
        let device = gpu.device();
        let view = |t: &GpuTexture| {
            t.texture
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let neutral = view(&self.neutral);
        let post = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("post"),
            layout: &self.post_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view(&image)),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&neutral),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&neutral),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.lut_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: self.params.buffer.as_entire_binding(),
                },
            ],
        });
        let upscale = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("upscale"),
            layout: &self.upscale_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view(&graded)),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.linear),
                },
            ],
        });
        self.targets = Some(Targets {
            image,
            graded,
            outputs,
            post,
            upscale,
            stats,
        });
    }
}

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the scene passes and the present thread, later in M11, use these"
    )
)]
impl Passes {
    /// The 3D image, before post-processing.
    pub(crate) fn image(&self) -> Option<&wgpu::Texture> {
        self.targets.as_ref().map(|t| &t.image.texture)
    }

    /// Output texture `index`.
    pub(crate) fn output(&self, index: usize) -> Option<&wgpu::Texture> {
        self.targets
            .as_ref()
            .and_then(|t| t.outputs.get(index))
            .map(|t| &t.texture)
    }
}

fn create_2d(
    gpu: &mut Gpu,
    label: &str,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> GpuTexture {
    gpu.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

/// The engine's neutral grading table: each texel holds its own coordinates, so grading with
/// it changes nothing.
fn neutral_table(gpu: &mut Gpu) -> GpuTexture {
    let side = GRADING_SIZE;
    let size = wgpu::Extent3d {
        width: side,
        height: side,
        depth_or_array_layers: side,
    };
    let table = gpu.create_texture(&wgpu::TextureDescriptor {
        label: Some("neutral grading table"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let step = |i: u32| f16_bits(i as f32 / (side - 1) as f32).to_le_bytes();
    let mut data = Vec::with_capacity((side * side * side * 8) as usize);
    for b in 0..side {
        for g in 0..side {
            for r in 0..side {
                for channel in [step(r), step(g), step(b), f16_bits(1.0).to_le_bytes()] {
                    data.extend_from_slice(&channel);
                }
            }
        }
    }
    gpu.queue().write_texture(
        table.texture.as_image_copy(),
        &data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(side * 8),
            rows_per_image: Some(side),
        },
        size,
    );
    table
}

fn fullscreen_pipeline(
    device: &wgpu::Device,
    label: &str,
    source: &str,
    fragment: &str,
    layout: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("fullscreen"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some(fragment),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: OUTPUT_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Records a pass that draws one full-screen triangle into `target`.
fn fullscreen_pass(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    target: &GpuTexture,
    pipeline: &wgpu::RenderPipeline,
    bind_group: &wgpu::BindGroup,
) {
    let view = target
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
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

/// The IEEE half-precision bits of `value`, rounded to nearest; values below half's normal
/// range become zero and values above it infinity.
pub(crate) fn f16_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    if exponent < 1 {
        return sign;
    }
    if exponent >= 31 {
        return sign | 0x7c00;
    }
    // A carry from rounding the mantissa moves into the exponent, which is still correct.
    let mantissa = (bits & 0x7f_ffff) + 0x1000;
    sign | (((exponent as u32) << 10) + (mantissa >> 13)).min(0x7c00) as u16
}

#[cfg(test)]
mod tests;
