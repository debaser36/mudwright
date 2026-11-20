//! The 2D pass (ENG-REN, Frame and passes, pass 14): draws the frame's 2D draw lists into the
//! output texture, over the upscaled 3D image, at the output size (ENG-REN-067).
//!
//! A frame's lists share one vertex and one index buffer, which grow as frames need. Each
//! batch binds its texture's group: a 2D image's is made with the image, a texture asset's
//! when it is first drawn and again after the texture changes. The batch's pipeline follows
//! what its texture holds: coverage, premultiplied sRGB, or an asset's straight-alpha color,
//! which sampling decodes to linear and the shader encodes again.

use std::collections::HashMap;

use crate::draw2d::{
    DrawList2d, Image2dFormat, Image2dHandle, Image2dKind, Texture2d, VERTEX_BYTES, scissor,
};
use crate::frame::MAX_PREVIEW_VIEWS;
use crate::gpu::{Gpu, GpuBuffer, GpuTexture};
use crate::opaque::OpaquePass;
use crate::passes::{OUTPUT_FORMAT, create_2d};
use crate::residency::TextureHandle;
use crate::scene::Slots;

const SHADER: &str = include_str!("../shaders/draw2d.wgsl");
/// The vertex and index buffers' first size in bytes; each doubles when a frame needs more.
const FIRST_BYTES: u64 = 64 * 1024;

/// What a batch's texture holds, which picks its pipeline.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Coverage,
    Rgba,
    Color,
}

impl Kind {
    const ALL: [Self; 3] = [Self::Coverage, Self::Rgba, Self::Color];

    /// The fragment entry point in `shaders/draw2d.wgsl`.
    fn entry(self) -> &'static str {
        match self {
            Self::Coverage => "coverage",
            Self::Rgba => "rgba",
            Self::Color => "color",
        }
    }
}

struct Image {
    texture: GpuTexture,
    format: Image2dFormat,
    size: (u32, u32),
    group: wgpu::BindGroup,
}

/// The 2D pass's pipelines, 2D images, and the draw lists submitted for the next frame.
pub(crate) struct Pass2d {
    texture_layout: wgpu::BindGroupLayout,
    pipelines: [wgpu::RenderPipeline; 3],
    sampler: wgpu::Sampler,
    screen: GpuBuffer,
    screen_group: wgpu::BindGroup,
    /// Bound by draws without a texture; kept alive with its group.
    _white: GpuTexture,
    white_group: wgpu::BindGroup,
    images: Slots<Image2dKind, Image>,
    textures: HashMap<TextureHandle, wgpu::BindGroup>,
    lists: Vec<DrawList2d>,
    vertices: GpuBuffer,
    indices: GpuBuffer,
}

fn buffer(gpu: &mut Gpu, label: &str, size: u64, usage: wgpu::BufferUsages) -> GpuBuffer {
    gpu.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Writes `bytes` into `target`, replacing it with a larger buffer when they don't fit.
fn upload(
    gpu: &mut Gpu,
    target: &mut GpuBuffer,
    label: &str,
    usage: wgpu::BufferUsages,
    bytes: &[u8],
) {
    let needed = bytes.len() as u64;
    if target.buffer.size() < needed {
        let grown = buffer(gpu, label, needed.next_power_of_two(), usage);
        gpu.release_buffer(std::mem::replace(target, grown));
    }
    gpu.queue().write_buffer(&target.buffer, 0, bytes);
}

impl Pass2d {
    /// Creates the pipelines, the sampler, and the first buffers.
    pub(crate) fn new(gpu: &mut Gpu) -> Self {
        let device = gpu.device();
        let screen_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("2D screen"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("2D texture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("2D"),
            bind_group_layouts: &[Some(&screen_layout), Some(&texture_layout)],
            immediate_size: 0,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("2D"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipelines = Kind::ALL.map(|kind| pipeline(device, &layout, &module, kind.entry()));
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("2D"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let screen = buffer(gpu, "2D screen", 16, wgpu::BufferUsages::UNIFORM);
        let screen_group = gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("2D screen"),
            layout: &screen_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: screen.buffer.as_entire_binding(),
            }],
        });
        let white = create_2d(
            gpu,
            "2D white",
            (1, 1),
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        gpu.queue().write_texture(
            white.texture.as_image_copy(),
            &[255; 4],
            wgpu::TexelCopyBufferLayout::default(),
            white.texture.size(),
        );
        let white_view = white
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let white_group = texture_group(gpu.device(), &texture_layout, &sampler, &white_view);
        let vertices = buffer(gpu, "2D vertices", FIRST_BYTES, wgpu::BufferUsages::VERTEX);
        let indices = buffer(gpu, "2D indices", FIRST_BYTES, wgpu::BufferUsages::INDEX);
        Self {
            texture_layout,
            pipelines,
            sampler,
            screen,
            screen_group,
            _white: white,
            white_group,
            images: Slots::new(),
            textures: HashMap::new(),
            lists: Vec::new(),
            vertices,
            indices,
        }
    }

    /// Creates a 2D image of zeros; `None` for a side of 0 or above the device's limit.
    pub(crate) fn create_image(
        &mut self,
        gpu: &mut Gpu,
        size: (u32, u32),
        format: Image2dFormat,
    ) -> Option<Image2dHandle> {
        let max = gpu.device().limits().max_texture_dimension_2d;
        if size.0 == 0 || size.1 == 0 || size.0 > max || size.1 > max {
            return None;
        }
        let wgpu_format = match format {
            Image2dFormat::Coverage => wgpu::TextureFormat::R8Unorm,
            Image2dFormat::Rgba => wgpu::TextureFormat::Rgba8Unorm,
        };
        let texture = create_2d(
            gpu,
            "2D image",
            size,
            wgpu_format,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        let view = texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let group = texture_group(gpu.device(), &self.texture_layout, &self.sampler, &view);
        Some(self.images.insert(Image {
            texture,
            format,
            size,
            group,
        }))
    }

    /// Writes `texels`, rows top to bottom, into the part of a 2D image at `origin` of `size`.
    /// False, writing nothing, for a removed image, a part outside it, or texels of the wrong
    /// length.
    pub(crate) fn write_image(
        &mut self,
        gpu: &mut Gpu,
        h: Image2dHandle,
        origin: (u32, u32),
        size: (u32, u32),
        texels: &[u8],
    ) -> bool {
        let Some(image) = self.images.get(h) else {
            return false;
        };
        let inside = |o: u32, s: u32, side: u32| o.checked_add(s).is_some_and(|end| end <= side);
        let texel = image.format.texel_bytes();
        let length = u64::from(size.0) * u64::from(size.1) * u64::from(texel);
        if !inside(origin.0, size.0, image.size.0)
            || !inside(origin.1, size.1, image.size.1)
            || texels.len() as u64 != length
        {
            return false;
        }
        if length == 0 {
            return true;
        }
        gpu.queue().write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &image.texture.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: origin.0,
                    y: origin.1,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            texels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size.0 * texel),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
        );
        true
    }

    /// Frees a 2D image once the frames in flight that draw it have finished; later draws of
    /// it draw nothing. False for a removed image.
    pub(crate) fn remove_image(&mut self, gpu: &mut Gpu, h: Image2dHandle) -> bool {
        let Some(image) = self.images.remove(h) else {
            return false;
        };
        gpu.release_texture(image.texture);
        true
    }

    /// Drops the bind group of a texture asset that was uploaded again or removed.
    pub(crate) fn forget_texture(&mut self, h: TextureHandle) {
        self.textures.remove(&h);
    }

    /// Adds a list to the next frame drawn.
    pub(crate) fn submit(&mut self, list: DrawList2d) {
        if !list.is_empty() {
            self.lists.push(list);
        }
    }

    /// The preview views that the submitted lists show, by index.
    pub(crate) fn shown_previews(&self) -> [bool; MAX_PREVIEW_VIEWS] {
        let mut shown = [false; MAX_PREVIEW_VIEWS];
        for batch in self.lists.iter().flat_map(DrawList2d::batches) {
            if let Texture2d::Preview(i) = batch.texture
                && let Some(s) = shown.get_mut(i)
            {
                *s = true;
            }
        }
        shown
    }

    /// Drops the lists submitted for a frame that isn't drawn.
    pub(crate) fn clear(&mut self) {
        self.lists.clear();
    }

    /// Records the submitted lists over `target`, in submission order, and takes them.
    /// `previews` holds the views of the preview textures drawn this frame.
    pub(crate) fn record(
        &mut self,
        gpu: &mut Gpu,
        encoder: &mut wgpu::CommandEncoder,
        target: &GpuTexture,
        opaque: &OpaquePass,
        previews: [Option<&wgpu::TextureView>; MAX_PREVIEW_VIEWS],
    ) {
        let lists = std::mem::take(&mut self.lists);
        if lists.is_empty() {
            return;
        }
        let size = (target.texture.width(), target.texture.height());
        for list in &lists {
            for batch in list.batches() {
                if let Texture2d::Texture(h) = batch.texture
                    && !self.textures.contains_key(&h)
                {
                    let group = texture_group(
                        gpu.device(),
                        &self.texture_layout,
                        &self.sampler,
                        opaque.texture_view(h),
                    );
                    self.textures.insert(h, group);
                }
            }
        }

        let previews = previews.map(|view| {
            view.map(|v| texture_group(gpu.device(), &self.texture_layout, &self.sampler, v))
        });

        let mut vertex_bytes = Vec::new();
        let mut index_bytes = Vec::new();
        let mut firsts = Vec::with_capacity(lists.len());
        for list in &lists {
            let first_vertex = (vertex_bytes.len() / VERTEX_BYTES) as i32;
            let first_index = (index_bytes.len() / 4) as u32;
            firsts.push((first_vertex, first_index));
            vertex_bytes.extend(list.vertices().iter().flat_map(|v| v.bytes()));
            index_bytes.extend(list.indices().iter().flat_map(|i| i.to_le_bytes()));
        }
        let usage = wgpu::BufferUsages::VERTEX;
        upload(gpu, &mut self.vertices, "2D vertices", usage, &vertex_bytes);
        let usage = wgpu::BufferUsages::INDEX;
        upload(gpu, &mut self.indices, "2D indices", usage, &index_bytes);
        let mut screen = [0u8; 16];
        screen[0..4].copy_from_slice(&(size.0 as f32).to_le_bytes());
        screen[4..8].copy_from_slice(&(size.1 as f32).to_le_bytes());
        gpu.queue().write_buffer(&self.screen.buffer, 0, &screen);

        let view = target
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("2D"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &self.screen_group, &[]);
        pass.set_vertex_buffer(0, self.vertices.buffer.slice(..));
        pass.set_index_buffer(self.indices.buffer.slice(..), wgpu::IndexFormat::Uint32);
        let mut bound = None;
        for (list, (first_vertex, first_index)) in lists.iter().zip(firsts) {
            for batch in list.batches() {
                let Some([x, y, width, height]) = scissor(batch.clip, size) else {
                    continue;
                };
                let (kind, group) = match batch.texture {
                    Texture2d::None => (Kind::Rgba, &self.white_group),
                    Texture2d::Image(h) => match self.images.get(h) {
                        Some(i) if i.format == Image2dFormat::Coverage => {
                            (Kind::Coverage, &i.group)
                        }
                        Some(i) => (Kind::Rgba, &i.group),
                        None => continue,
                    },
                    Texture2d::Texture(h) => match self.textures.get(&h) {
                        Some(group) => (Kind::Color, group),
                        None => continue,
                    },
                    Texture2d::Preview(i) => match previews.get(i) {
                        Some(Some(group)) => (Kind::Rgba, group),
                        _ => continue,
                    },
                };
                if bound != Some(kind) {
                    pass.set_pipeline(&self.pipelines[kind as usize]);
                    bound = Some(kind);
                }
                pass.set_bind_group(1, group, &[]);
                pass.set_scissor_rect(x, y, width, height);
                let indices = batch.indices.start + first_index..batch.indices.end + first_index;
                pass.draw_indexed(indices, first_vertex, 0..1);
            }
        }
    }
}

fn texture_group(
    device: &crate::gpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("2D texture"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

/// A pipeline blending premultiplied colors over the output, with fragment entry `fragment`.
fn pipeline(
    device: &crate::gpu::Device,
    layout: &wgpu::PipelineLayout,
    module: &wgpu::ShaderModule,
    fragment: &str,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("2D"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vertex"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: VERTEX_BYTES as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x2, 1 => Float32x2, 2 => Unorm8x4
                ],
            })],
        },
        // Either winding draws: egui's meshes don't keep one.
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(fragment),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: OUTPUT_FORMAT,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}
