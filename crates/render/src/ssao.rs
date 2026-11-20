//! Screen-space ambient occlusion, pass 8 of the frame (ENG-REN, Frame and passes,
//! Post-processing).
//!
//! The pass reads the prepass's depth and view-space normals at the render size and writes an
//! occlusion factor per pixel, which opaque shading multiplies ambient light by: 1 leaves it
//! as it is, 0 removes it. The raw occlusion is noisy, each pixel testing 16 points rotated by
//! a per-pixel angle, so a depth-aware 5×5 blur follows it. With SSAO off in the frame's
//! settings, the occlusion target is cleared to 1 instead, so the setting takes effect in the
//! next frame drawn (ENG-REN-009).

use crate::gpu::{Gpu, GpuBuffer, GpuTexture};
use crate::passes::{create_2d, fullscreen_pipeline};
use crate::view::Camera;

/// The format of the occlusion targets.
pub(crate) const AO_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

/// How far from a pixel, in meters, geometry occludes it.
pub const SSAO_RADIUS: f32 = 0.5;

/// How far, in meters, a point must lie behind the depth buffer to count as occluded, so a
/// flat surface doesn't occlude itself.
const SSAO_BIAS: f32 = 0.025;

const SHADER: &str = concat!(
    include_str!("shaders/fullscreen.wgsl"),
    include_str!("shaders/ssao.wgsl")
);

/// The pipelines of the occlusion and its blur.
pub(crate) struct SsaoPass {
    layout: wgpu::BindGroupLayout,
    occlusion: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    params: GpuBuffer,
}

/// The occlusion targets at the render size, with the bind groups that read the prepass.
pub(crate) struct SsaoTargets {
    raw: GpuTexture,
    /// The blurred occlusion that shading reads.
    pub(crate) ao: GpuTexture,
    occlusion: wgpu::BindGroup,
    blur: wgpu::BindGroup,
}

impl SsaoTargets {
    /// Frees the targets once the frames in flight that use them have finished.
    pub(crate) fn release(self, gpu: &mut Gpu) {
        gpu.release_texture(self.raw);
        gpu.release_texture(self.ao);
    }
}

impl SsaoPass {
    /// Creates the two pipelines at Boot.
    pub(crate) fn new(gpu: &mut Gpu) -> Self {
        let params = gpu.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ssao params"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let device = gpu.device();
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ssao"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: fragment,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: fragment,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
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
        let occlusion =
            fullscreen_pipeline(device, "ssao", SHADER, "occlusion", &layout, AO_FORMAT);
        let blur = fullscreen_pipeline(device, "ssao blur", SHADER, "blur", &layout, AO_FORMAT);
        Self {
            layout,
            occlusion,
            blur,
            params,
        }
    }

    /// Creates the targets for a 3D image of `size`, reading the prepass's `depth` and
    /// `normals`.
    pub(crate) fn targets(
        &self,
        gpu: &mut Gpu,
        depth: &wgpu::Texture,
        normals: &wgpu::Texture,
        size: (u32, u32),
    ) -> SsaoTargets {
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let raw = create_2d(gpu, "raw ambient occlusion", size, AO_FORMAT, usage);
        let ao = create_2d(
            gpu,
            "ambient occlusion",
            size,
            AO_FORMAT,
            usage | wgpu::TextureUsages::COPY_SRC,
        );
        let occlusion = self.bind_group(gpu.device(), depth, normals);
        let blur = self.bind_group(gpu.device(), depth, &raw.texture);
        SsaoTargets {
            raw,
            ao,
            occlusion,
            blur,
        }
    }

    fn bind_group(
        &self,
        device: &crate::gpu::Device,
        depth: &wgpu::Texture,
        input: &wgpu::Texture,
    ) -> wgpu::BindGroup {
        let view = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
        let (depth, input) = (view(depth), view(input));
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ssao"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&depth),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&input),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.params.buffer.as_entire_binding(),
                },
            ],
        })
    }

    /// Records the occlusion and its blur for `camera`, after the prepass; with `on` false,
    /// clears the occlusion to 1 instead.
    pub(crate) fn record(
        &self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        targets: &SsaoTargets,
        camera: &Camera,
        on: bool,
    ) {
        let (width, height) = (targets.ao.texture.width(), targets.ao.texture.height());
        if !on {
            clear(encoder, &targets.ao, wgpu::Color::WHITE);
            return;
        }
        let tan = (camera.fov_y * 0.5).tan();
        let aspect = width as f32 / height.max(1) as f32;
        let a = camera.near / (camera.far - camera.near);
        let params = [
            tan * aspect,
            tan,
            a,
            a * camera.far,
            width as f32,
            height as f32,
            SSAO_RADIUS,
            SSAO_BIAS,
        ];
        let bytes: Vec<u8> = params.iter().flat_map(|x| x.to_le_bytes()).collect();
        gpu.queue().write_buffer(&self.params.buffer, 0, &bytes);
        crate::passes::fullscreen_pass(
            encoder,
            "ssao",
            &targets.raw,
            &self.occlusion,
            &targets.occlusion,
        );
        crate::passes::fullscreen_pass(
            encoder,
            "ssao blur",
            &targets.ao,
            &self.blur,
            &targets.blur,
        );
    }
}

/// Records a pass that only clears `target` to `color`.
pub(crate) fn clear(encoder: &mut wgpu::CommandEncoder, target: &GpuTexture, color: wgpu::Color) {
    let view = target
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("clear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(color),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
}

#[cfg(test)]
mod gpu_tests;
