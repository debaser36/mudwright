//! The sky cubemap of sky reflections (ENG-REN, Lighting): the procedural sky's radiance around
//! the world, which glossy and metallic surfaces reflect outdoors (ENG-REN-057).
//!
//! The cubemap is filled from the sky view table, after the table is computed for the frame,
//! one face per frame, so it is never more than 6 frames behind the sky; the first frame fills
//! all six faces, so reflections never show an empty sky. Each face is written with all its
//! mip levels at once: level 0 holds the sky's radiance, and each further level is prefiltered
//! for a roughness rising linearly to 1 at the last level, which shading picks by the
//! surface's roughness. The discs are left out, since the directional light's BRDF gives
//! their highlight.

use crate::gpu::{Gpu, GpuBuffer, GpuTexture};

/// The side of a cube face at level 0, in texels.
pub(crate) const CUBE_SIZE: u32 = 128;
/// The mip levels, down to a texel per face.
pub(crate) const CUBE_LEVELS: u32 = 8;
/// The GGX samples per texel of the prefiltered levels.
pub(crate) const SAMPLES: u32 = 64;
/// The stride between the levels' uniforms, the largest uniform offset alignment allowed.
pub(crate) const LEVEL_STRIDE: u64 = 256;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const WORKGROUP: u32 = 8;

/// The sky cubemap, its sampling view, and the pipeline that fills it.
pub(crate) struct SkyCube {
    #[expect(dead_code, reason = "held so that render's memory count includes it")]
    texture: GpuTexture,
    view: wgpu::TextureView,
    sampler: wgpu::Sampler,
    levels: GpuBuffer,
    pipeline: wgpu::ComputePipeline,
    /// Per level: the bind group with its storage view and uniform.
    groups: Vec<wgpu::BindGroup>,
    /// The face the next frame fills, or `None` before the first frame, which fills all six.
    next: Option<u32>,
}

/// The roughness a level is prefiltered for.
pub(crate) fn level_roughness(level: u32) -> f32 {
    level as f32 / (CUBE_LEVELS - 1) as f32
}

impl SkyCube {
    /// Creates the cubemap and its pipeline from the sky's shader `module`, with the sky's
    /// uniform, its view table, and the table's sampler.
    pub(crate) fn new(
        gpu: &mut Gpu,
        module: &wgpu::ShaderModule,
        sky: &wgpu::Buffer,
        table: &wgpu::TextureView,
        around: &wgpu::Sampler,
    ) -> Self {
        let texture = gpu.create_texture(&wgpu::TextureDescriptor {
            label: Some("sky cubemap"),
            size: wgpu::Extent3d {
                width: CUBE_SIZE,
                height: CUBE_SIZE,
                depth_or_array_layers: 6,
            },
            mip_level_count: CUBE_LEVELS,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let levels = gpu.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sky cubemap levels"),
            size: LEVEL_STRIDE * u64::from(CUBE_LEVELS),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let device = gpu.device();
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("sky cubemap"),
            layout: None,
            module,
            entry_point: Some("sky_cube"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let layout = pipeline.get_bind_group_layout(0);
        let groups = (0..CUBE_LEVELS)
            .map(|level| {
                let storage = texture.texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("sky cubemap level"),
                    dimension: Some(wgpu::TextureViewDimension::D2Array),
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..wgpu::TextureViewDescriptor::default()
                });
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("sky cubemap level"),
                    layout: &layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: sky.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 5,
                            resource: wgpu::BindingResource::TextureView(table),
                        },
                        wgpu::BindGroupEntry {
                            binding: 6,
                            resource: wgpu::BindingResource::Sampler(around),
                        },
                        wgpu::BindGroupEntry {
                            binding: 8,
                            resource: wgpu::BindingResource::TextureView(&storage),
                        },
                        wgpu::BindGroupEntry {
                            binding: 9,
                            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: &levels.buffer,
                                offset: LEVEL_STRIDE * u64::from(level),
                                size: wgpu::BufferSize::new(16),
                            }),
                        },
                    ],
                })
            })
            .collect();
        let view = texture.texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("sky cubemap"),
            dimension: Some(wgpu::TextureViewDimension::Cube),
            ..wgpu::TextureViewDescriptor::default()
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sky cubemap"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        Self {
            texture,
            view,
            sampler,
            levels,
            pipeline,
            groups,
            next: None,
        }
    }

    /// Fills this frame's face, or all six in the first frame, into `pass`, after the sky view
    /// table was computed in it.
    pub(crate) fn record(&mut self, gpu: &Gpu, pass: &mut wgpu::ComputePass<'_>) {
        let (first, faces) = match self.next {
            Some(face) => (face, 1),
            None => (0, 6),
        };
        self.next = Some((first + faces) % 6);
        let mut uniforms = vec![0u8; (LEVEL_STRIDE * u64::from(CUBE_LEVELS)) as usize];
        for level in 0..CUBE_LEVELS {
            let samples = if level == 0 { 1 } else { SAMPLES };
            let values = [first as f32, level_roughness(level), samples as f32, 0.0];
            let at = (LEVEL_STRIDE * u64::from(level)) as usize;
            for (i, v) in values.iter().enumerate() {
                uniforms[at + 4 * i..at + 4 * i + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        gpu.queue().write_buffer(&self.levels.buffer, 0, &uniforms);
        pass.set_pipeline(&self.pipeline);
        for (level, group) in (0..CUBE_LEVELS).zip(&self.groups) {
            let size = (CUBE_SIZE >> level).max(1);
            pass.set_bind_group(0, group, &[]);
            let groups = size.div_ceil(WORKGROUP);
            pass.dispatch_workgroups(groups, groups, faces);
        }
    }

    /// The bind group entries of the cubemap and its sampler, from binding `first`.
    pub(crate) fn bindings(&self, first: u32) -> [wgpu::BindGroupEntry<'_>; 2] {
        [
            wgpu::BindGroupEntry {
                binding: first,
                resource: wgpu::BindingResource::TextureView(&self.view),
            },
            wgpu::BindGroupEntry {
                binding: first + 1,
                resource: wgpu::BindingResource::Sampler(&self.sampler),
            },
        ]
    }

    /// The layout entries that [`SkyCube::bindings`] fills, from binding `first`.
    pub(crate) fn layout_entries(first: u32) -> [wgpu::BindGroupLayoutEntry; 2] {
        [
            wgpu::BindGroupLayoutEntry {
                binding: first,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::Cube,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: first + 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ]
    }
}
