//! Debug captures of the terrain's draw, for tests: the region-space positions the GPU gives
//! the vertices of the main view's blocks (ENG-TER-009), and a top-down image of the block that
//! draws each point of the ground (ENG-TER-011). Both run the draw's own shader functions on
//! the last frame's terrain uniform and block buffer.

use std::ops::Range;

use mudwright_core::math::{Mat4, Vec3, Vec4};
use mudwright_terrain::{Block, MESH_QUADS};

use super::{COMMON, TerrainPass, layout_entry, texture_entry, uniform_entry};
use crate::gpu::Gpu;
use crate::testing::{read_f32, read_texels};

const SHADER: &str = include_str!("../shaders/terrain_capture.wgsl");
/// The vertices of the shared block mesh.
const VERTICES: u32 = (MESH_QUADS + 1) * (MESH_QUADS + 1);
/// The vertex capture's workgroup size.
const GROUP: u32 = 64;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Uint;

/// A top-down capture: which block draws the ground under each pixel's center.
pub(crate) struct TopDown {
    /// The pixels per side.
    pub(crate) size: u32,
    /// The region-space X and Z of the image's center.
    pub(crate) center: [f32; 2],
    /// Half the extent the image covers along each axis, in meters.
    pub(crate) half: f32,
    /// Each pixel's block, rows from the lowest Z, each from the lowest X.
    pub(crate) blocks: Vec<Option<Block>>,
}

impl TopDown {
    /// The region-space X and Z under pixel `i`'s center.
    pub(crate) fn point(&self, i: usize) -> [f32; 2] {
        let pixel = 2.0 * self.half / self.size as f32;
        let (px, py) = (i as u32 % self.size, i as u32 / self.size);
        [
            self.center[0] - self.half + (px as f32 + 0.5) * pixel,
            self.center[1] - self.half + (py as f32 + 0.5) * pixel,
        ]
    }
}

/// The captures' pipelines.
pub(crate) struct Capture {
    layout: wgpu::BindGroupLayout,
    vertices: wgpu::ComputePipeline,
    top_down: wgpu::RenderPipeline,
}

impl Capture {
    pub(crate) fn new(gpu: &Gpu) -> Self {
        use wgpu::ShaderStages as S;
        let device = gpu.device();
        let storage = |read_only| wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("terrain capture"),
            entries: &[
                uniform_entry(0, S::VERTEX | S::FRAGMENT | S::COMPUTE),
                texture_entry(1, S::VERTEX | S::COMPUTE),
                texture_entry(2, S::FRAGMENT),
                layout_entry(3, S::VERTEX | S::COMPUTE, storage(true)),
                layout_entry(4, S::COMPUTE, storage(false)),
                uniform_entry(5, S::VERTEX),
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("terrain capture"),
            source: wgpu::ShaderSource::Wgsl([COMMON, SHADER].concat().into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("terrain capture"),
            bind_group_layouts: &[None, None, Some(&layout)],
            immediate_size: 0,
        });
        let vertices = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("terrain vertex capture"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("capture_vertices"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let top_down = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("terrain top-down capture"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("capture_top_down_vertex"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            // As the draw: no back faces culled.
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("capture_top_down"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self {
            layout,
            vertices,
            top_down,
        }
    }

    /// The bind group of `pass`'s frame data, with `captured` and `matrix` for the captures.
    fn bind_group(
        &self,
        gpu: &Gpu,
        pass: &TerrainPass,
        captured: &wgpu::Buffer,
        matrix: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        let terrain = pass.terrain.as_ref().expect("a terrain was drawn");
        let view = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
        let (heights, holes) = (view(&terrain.heights.texture), view(&terrain.holes.texture));
        gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("terrain capture"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: pass.uniform.buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&heights),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&holes),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: pass.blocks.buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: captured.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: matrix.as_entire_binding(),
                },
            ],
        })
    }

    fn buffer(gpu: &Gpu, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        gpu.device().create_buffer(&wgpu::BufferDescriptor {
            label: Some("terrain capture"),
            size: size.max(64),
            usage: usage | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// The region-space positions of the last frame's main-view vertices: for each of its
    /// blocks in order, the block mesh's vertex (i, j) at index j × 33 + i.
    pub(crate) fn vertices(&self, gpu: &mut Gpu, pass: &TerrainPass) -> Vec<Vec3> {
        let (main, _) = pass.drawn();
        assert_eq!(main.start, 0, "the main view's blocks come first");
        if main.is_empty() {
            return Vec::new();
        }
        let floats = (main.len() * VERTICES as usize) * 4;
        let captured = Self::buffer(
            gpu,
            floats as u64 * 4,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        );
        let matrix = Self::buffer(gpu, 64, wgpu::BufferUsages::UNIFORM);
        let group = self.bind_group(gpu, pass, &captured, &matrix);
        let mut encoder = gpu
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut c = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            c.set_pipeline(&self.vertices);
            c.set_bind_group(2, &group, &[]);
            c.dispatch_workgroups(VERTICES.div_ceil(GROUP), main.end, 1);
        }
        gpu.queue().submit([encoder.finish()]);
        read_f32(gpu, &captured, floats)
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| Vec3::new(p[0], p[1], p[2]))
            .collect()
    }

    /// A top-down capture of the last frame's blocks `range` in the block buffer, with the
    /// vertices placed by that frame's camera: `size` pixels per side over the square of half
    /// extent `half` meters around region-space `center`.
    pub(crate) fn top_down(
        &self,
        gpu: &mut Gpu,
        pass: &TerrainPass,
        range: Range<u32>,
        center: [f32; 2],
        half: f32,
        size: u32,
    ) -> TopDown {
        let image = crate::passes::create_2d(
            gpu,
            "terrain top-down capture",
            (size, size),
            FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        // X onto the image's columns and Z onto its rows, the lowest Z at the top; Y dropped.
        let matrix = Mat4::from_cols(
            Vec4::new(1.0 / half, 0.0, 0.0, 0.0),
            Vec4::ZERO,
            Vec4::new(0.0, -1.0 / half, 0.0, 0.0),
            Vec4::new(-center[0] / half, center[1] / half, 0.5, 1.0),
        );
        let uniform = Self::buffer(gpu, 64, wgpu::BufferUsages::UNIFORM);
        let bytes: Vec<u8> = matrix
            .to_cols_array()
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        gpu.queue().write_buffer(&uniform, 0, &bytes);
        let captured = Self::buffer(gpu, 64, wgpu::BufferUsages::STORAGE);
        let group = self.bind_group(gpu, pass, &captured, &uniform);
        let view = image
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut p = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("terrain top-down capture"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if !range.is_empty() {
                let indices = u32::try_from(pass.indices.buffer.size() / 4).unwrap_or(0);
                p.set_pipeline(&self.top_down);
                p.set_bind_group(2, &group, &[]);
                p.set_index_buffer(pass.indices.buffer.slice(..), wgpu::IndexFormat::Uint32);
                p.draw_indexed(0..indices, 0, range);
            }
        }
        gpu.queue().submit([encoder.finish()]);
        let texels = read_texels(gpu, &image.texture, 16);
        gpu.release_texture(image);
        let blocks = texels
            .as_chunks::<16>()
            .0
            .iter()
            .map(|t| {
                let word = |k: usize| u32::from_le_bytes([t[k], t[k + 1], t[k + 2], t[k + 3]]);
                (word(12) == 1).then(|| Block {
                    level: word(0),
                    x: word(4),
                    z: word(8),
                })
            })
            .collect();
        TopDown {
            size,
            center,
            half,
            blocks,
        }
    }
}
