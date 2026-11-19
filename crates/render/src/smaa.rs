//! SMAA (ENG-REN, Anti-aliasing): a filter that finds edges in the post-processed image and
//! blends the pixels beside them by how much of each lies on the other side of the silhouette
//! the edge's stairs stand for (`shaders/smaa.wgsl`). It reads and writes the 8-bit image at
//! the render size, before upscaling.
//!
//! It follows SMAA 1x's three passes with orthogonal patterns only: edges, blending weights,
//! and neighborhood blending. The weights pass follows edges pixel by pixel and computes the
//! areas directly, instead of SMAA's bilinear search and precomputed area texture, which keeps
//! it to one shader and no lookup tables.

use crate::gpu::{Gpu, GpuTexture};
use crate::passes::{OUTPUT_FORMAT, create_2d, fullscreen_pass, fullscreen_pipeline};

const SHADER: &str = concat!(
    include_str!("shaders/fullscreen.wgsl"),
    include_str!("shaders/smaa.wgsl")
);

const EDGES_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg8Unorm;
const WEIGHTS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// The three pipelines, created at Boot.
pub(crate) struct SmaaPass {
    layout: wgpu::BindGroupLayout,
    edges: wgpu::RenderPipeline,
    weights: wgpu::RenderPipeline,
    blend: wgpu::RenderPipeline,
}

/// The textures at the render size that SMAA writes, and its bind groups over them.
pub(crate) struct SmaaTargets {
    edges: GpuTexture,
    weights: GpuTexture,
    /// The smoothed image, which upscaling reads instead of the post-processed one.
    pub(crate) smoothed: GpuTexture,
    edges_input: wgpu::BindGroup,
    weights_input: wgpu::BindGroup,
    blend_input: wgpu::BindGroup,
}

impl SmaaTargets {
    /// Frees the textures once the frames in flight that use them have finished.
    pub(crate) fn release(self, gpu: &mut Gpu) {
        gpu.release_texture(self.edges);
        gpu.release_texture(self.weights);
        gpu.release_texture(self.smoothed);
    }
}

impl SmaaPass {
    pub(crate) fn new(gpu: &Gpu) -> Self {
        let device = gpu.device();
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("smaa"),
            entries: &[texture(0), texture(1)],
        });
        let pipeline = |label, entry, format| {
            fullscreen_pipeline(device, label, SHADER, entry, &layout, format)
        };
        let edges = pipeline("smaa edges", "smaa_edges", EDGES_FORMAT);
        let weights = pipeline("smaa weights", "smaa_weights", WEIGHTS_FORMAT);
        let blend = pipeline("smaa blend", "smaa_blend", OUTPUT_FORMAT);
        Self {
            layout,
            edges,
            weights,
            blend,
        }
    }

    /// Creates the targets for a post-processed image `image` of `size`.
    pub(crate) fn targets(
        &self,
        gpu: &mut Gpu,
        image: &GpuTexture,
        size: (u32, u32),
    ) -> SmaaTargets {
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let edges = create_2d(gpu, "smaa edges", size, EDGES_FORMAT, usage);
        let weights = create_2d(gpu, "smaa weights", size, WEIGHTS_FORMAT, usage);
        let smoothed = create_2d(
            gpu,
            "smaa image",
            size,
            OUTPUT_FORMAT,
            usage | wgpu::TextureUsages::COPY_SRC,
        );
        let bind = |label, a: &GpuTexture, b: &GpuTexture| {
            let view = |t: &GpuTexture| {
                t.texture
                    .create_view(&wgpu::TextureViewDescriptor::default())
            };
            let (a, b) = (view(a), view(b));
            gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&a),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&b),
                    },
                ],
            })
        };
        let edges_input = bind("smaa edges", image, image);
        let weights_input = bind("smaa weights", &edges, &edges);
        let blend_input = bind("smaa blend", image, &weights);
        SmaaTargets {
            edges,
            weights,
            smoothed,
            edges_input,
            weights_input,
            blend_input,
        }
    }

    /// Records the three passes, from the image the targets were created for into
    /// [`SmaaTargets::smoothed`].
    pub(crate) fn record(&self, encoder: &mut wgpu::CommandEncoder, targets: &SmaaTargets) {
        fullscreen_pass(
            encoder,
            "smaa edges",
            &targets.edges,
            &self.edges,
            &targets.edges_input,
        );
        fullscreen_pass(
            encoder,
            "smaa weights",
            &targets.weights,
            &self.weights,
            &targets.weights_input,
        );
        fullscreen_pass(
            encoder,
            "smaa blend",
            &targets.smoothed,
            &self.blend,
            &targets.blend_input,
        );
    }
}

#[cfg(test)]
mod gpu_tests;
