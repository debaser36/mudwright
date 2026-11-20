//! The transparent pass (ENG-REN, Frame and passes, pass 11): blended surfaces, particles, and
//! ribbons, sorted back to front together and drawn over the shaded and fogged 3D image
//! (`shaders/transparent.wgsl`).
//!
//! A surface whose material is blended is lit by the engine's lighting function like an opaque
//! one, except that SSAO's occlusion, which belongs to the surface behind it, doesn't darken
//! it. A blended material with a custom material shader takes its color from that shader and
//! its alpha from its standard base color. A particle is a square facing the camera, covered by
//! its batch's material with the standard material's shading: the particle's color multiplies
//! the material's base color and emissive, it is lit with its normal toward the camera, and
//! decals don't change it (ENG-REN, Decals).
//!
//! A ribbon strip (ADR-0022) is a band through its points that faces the camera: at each point
//! it reaches half the point's width to either side, across the strip's direction there and the
//! line to the camera, so neighboring segments share their edge. A ribbon is covered and shaded
//! as a particle is, with its point colors blended along each segment; `u` runs along the strip
//! by length, from 0 at its first point to 1 at its last, and `v` across it.
//!
//! Each is fogged in its own shader as the fog pass fogs opaque geometry, toward the sky
//! cubemap's unfiltered level, which holds the sky without its discs, and blends its fogged
//! color over the image by its alpha. None writes depth or motion vectors. Each writes its
//! alpha to the reactive mask instead, keeping the greatest, so TAA's resolve leans on the
//! current frame where it is (ENG-REN-053, ENG-REN-080).
//!
//! Items sort by their distance from the camera, farthest first: a surface by the center of its
//! mesh's bounds, a particle by its own center, and a ribbon segment by its middle. Consecutive
//! particles with the same textures are one instanced draw, and so are consecutive segments.

use mudwright_core::math::{Affine3A, Mat4, Vec3, Vec4};

use super::{
    DEPTH_FORMAT, DRAW_BYTES, OpaquePass, REACTIVE_FORMAT, Recorded, Resolved, Targets,
    VERTEX_LAYOUT, buffer, push, push_material, push_u32,
};
use crate::frame::{Particle, RibbonPoint};
use crate::gpu::{Gpu, GpuBuffer};
use crate::maps::{TextureSet, texture_set};
use crate::material::Material;
use crate::passes::IMAGE_FORMAT;
use crate::prepare::{Prepared, world_sphere};
use crate::scene::Scene;

/// A particle in the particle buffer: center and side, color, and its batch's draw.
const PARTICLE_BYTES: u64 = 48;
/// The particle buffer's first capacity, in particles; it doubles when a frame needs more.
const FIRST_PARTICLES: u64 = 1024;
/// A ribbon segment in the segment buffer: its two edges, each a center and `u`, a side, and a
/// color, and its batch's draw.
const SEGMENT_BYTES: u64 = 2 * 48 + 16;
/// The segment buffer's first capacity, in segments; it doubles when a frame needs more.
const FIRST_SEGMENTS: u64 = 256;

/// What the transparent pass draws, in its order.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Run {
    /// A blended surface: its mesh level and material, and its index in the draw buffer.
    Surface { recorded: Recorded, draw: u32 },
    /// Consecutive particles in the particle buffer that share their textures.
    Particles {
        textures: TextureSet,
        first: u32,
        count: u32,
    },
    /// Consecutive ribbon segments in the segment buffer that share their textures.
    Ribbons {
        textures: TextureSet,
        first: u32,
        count: u32,
    },
}

impl Run {
    /// The textures its material binds.
    pub(crate) fn textures(&self) -> &TextureSet {
        match self {
            Self::Surface { recorded, .. } => &recorded.textures,
            Self::Particles { textures, .. } | Self::Ribbons { textures, .. } => textures,
        }
    }
}

/// One end of a ribbon segment: where the strip crosses one of its points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Edge {
    /// The point.
    pub(super) center: Vec3,
    /// From the point to one side of the strip: half the point's width long.
    pub(super) side: Vec3,
    /// The share of the strip's length before the point.
    pub(super) u: f32,
    /// The point's color.
    pub(super) color: Vec4,
}

/// Appends the edges of a strip that faces `camera` to `out`; nothing for a strip of fewer than
/// two points or of no length.
pub(super) fn strip_edges(points: &[RibbonPoint], camera: Vec3, out: &mut Vec<Edge>) {
    let length: f32 = points
        .windows(2)
        .map(|w| w[0].position.distance(w[1].position))
        .sum();
    if points.len() < 2 || length <= 0.0 {
        return;
    }
    let mut along = 0.0;
    let mut previous: Option<Vec3> = None;
    for (i, p) in points.iter().enumerate() {
        let before = i.checked_sub(1).map_or(Vec3::ZERO, |b| {
            along += p.position.distance(points[b].position);
            (p.position - points[b].position).normalize_or_zero()
        });
        let after = points.get(i + 1).map_or(Vec3::ZERO, |a| {
            (a.position - p.position).normalize_or_zero()
        });
        let tangent = before + after;
        // Across the strip and the line to the camera. Where that is undefined, such as where
        // the strip points at the camera, the previous point's side holds.
        let side = tangent
            .cross(camera - p.position)
            .try_normalize()
            .or(previous)
            .unwrap_or_else(|| {
                tangent
                    .try_normalize()
                    .map_or(Vec3::X, Vec3::any_orthonormal_vector)
            });
        previous = Some(side);
        out.push(Edge {
            center: p.position,
            side: side * (p.width * 0.5),
            u: along / length,
            color: p.color,
        });
    }
}

/// An item to sort.
enum Item<'a> {
    Surface {
        recorded: Recorded,
        draw: u32,
    },
    Particle {
        particle: &'a Particle,
        textures: TextureSet,
        draw: u32,
    },
    Segment {
        edges: [Edge; 2],
        textures: TextureSet,
        draw: u32,
    },
}

/// A per-frame storage buffer of the pass and the bytes the frame puts in it.
struct Stream {
    label: &'static str,
    buffer: GpuBuffer,
    bytes: Vec<u8>,
}

impl Stream {
    fn new(gpu: &mut Gpu, label: &'static str, size: u64) -> Self {
        Self {
            label,
            buffer: buffer(gpu, label, size, wgpu::BufferUsages::STORAGE),
            bytes: Vec::new(),
        }
    }

    /// Uploads the frame's bytes, growing the buffer when they don't fit; true when it grew.
    fn upload(&mut self, gpu: &mut Gpu) -> bool {
        let needed = self.bytes.len() as u64;
        let grew = self.buffer.buffer.size() < needed;
        if grew {
            let size = needed.next_power_of_two();
            let old = std::mem::replace(
                &mut self.buffer,
                buffer(gpu, self.label, size, wgpu::BufferUsages::STORAGE),
            );
            gpu.release_buffer(old);
        }
        if !self.bytes.is_empty() {
            gpu.queue()
                .write_buffer(&self.buffer.buffer, 0, &self.bytes);
        }
        grew
    }
}

/// The pipeline a run draws with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Bound {
    Particles,
    Ribbons,
    /// A material's pipelines: 0 for the standard material, else a custom material shader's
    /// index plus one.
    Material(u16),
}

/// The transparent pass's pipelines, particle and segment buffers, and the frame's runs.
pub(super) struct TransparentPass {
    layout: wgpu::PipelineLayout,
    stream_layout: wgpu::BindGroupLayout,
    particle_pipeline: wgpu::RenderPipeline,
    ribbon_pipeline: wgpu::RenderPipeline,
    particles: Stream,
    segments: Stream,
    stream_group: wgpu::BindGroup,
    /// The frame's runs, farthest first.
    pub(super) runs: Vec<Run>,
}

impl TransparentPass {
    /// Creates the particle and ribbon pipelines and buffers. `opaque` and `maps` are the
    /// layouts of the opaque pass's bind group and the material textures', which the pass shares.
    pub(super) fn new(
        gpu: &mut Gpu,
        opaque: &wgpu::BindGroupLayout,
        maps: &wgpu::BindGroupLayout,
        module: &wgpu::ShaderModule,
    ) -> Self {
        let particles = Stream::new(gpu, "particles", FIRST_PARTICLES * PARTICLE_BYTES);
        let segments = Stream::new(gpu, "ribbon segments", FIRST_SEGMENTS * SEGMENT_BYTES);
        let device = gpu.device();
        let entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let stream_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("particles and ribbons"),
            entries: &[entry(0), entry(1)],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("transparent"),
            bind_group_layouts: &[Some(opaque), Some(maps), Some(&stream_layout)],
            immediate_size: 0,
        });
        let particle_pipeline = pipeline(
            device,
            &layout,
            module,
            ("particles", "particle_vertex", "particle"),
            false,
        );
        let ribbon_pipeline = pipeline(
            device,
            &layout,
            module,
            ("ribbons", "ribbon_vertex", "particle"),
            false,
        );
        let stream_group = stream_group(device, &stream_layout, [&particles, &segments]);
        Self {
            layout,
            stream_layout,
            particle_pipeline,
            ribbon_pipeline,
            particles,
            segments,
            stream_group,
            runs: Vec::new(),
        }
    }

    /// A blended surface's pipeline with fragment entry point `fragment` of `module`.
    pub(super) fn surface_pipeline(
        &self,
        device: &crate::gpu::Device,
        module: &wgpu::ShaderModule,
        fragment: &str,
    ) -> wgpu::RenderPipeline {
        pipeline(
            device,
            &self.layout,
            module,
            (fragment, "vertex", fragment),
            true,
        )
    }

    /// Uploads the frame's particles and ribbon segments, growing a buffer when they don't fit.
    pub(super) fn upload(&mut self, gpu: &mut Gpu) {
        let grew = self.particles.upload(gpu);
        if self.segments.upload(gpu) || grew {
            self.stream_group = stream_group(
                gpu.device(),
                &self.stream_layout,
                [&self.particles, &self.segments],
            );
        }
    }
}

fn stream_group(
    device: &crate::gpu::Device,
    layout: &wgpu::BindGroupLayout,
    streams: [&Stream; 2],
) -> wgpu::BindGroup {
    let [particles, segments] = streams.map(|s| s.buffer.buffer.as_entire_binding());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("particles and ribbons"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: particles,
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: segments,
            },
        ],
    })
}

/// A transparent pipeline: it tests depth without writing it, blends premultiplied color over
/// the 3D image, and keeps the greatest value in the reactive mask. A `mesh` pipeline reads the
/// mesh's vertex buffer and culls back faces; a particle or ribbon pipeline reads neither.
fn pipeline(
    device: &crate::gpu::Device,
    layout: &wgpu::PipelineLayout,
    module: &wgpu::ShaderModule,
    (label, vertex, fragment): (&str, &str, &str),
    mesh: bool,
) -> wgpu::RenderPipeline {
    let over = wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
        // The image's alpha stays.
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        },
    };
    let greatest = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Max,
    };
    let targets = [
        Some(wgpu::ColorTargetState {
            format: IMAGE_FORMAT,
            blend: Some(over),
            write_mask: wgpu::ColorWrites::ALL,
        }),
        Some(wgpu::ColorTargetState {
            format: REACTIVE_FORMAT,
            blend: Some(wgpu::BlendState {
                color: greatest,
                alpha: greatest,
            }),
            write_mask: wgpu::ColorWrites::ALL,
        }),
    ];
    let buffers = if mesh {
        &[Some(VERTEX_LAYOUT)][..]
    } else {
        &[]
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some(vertex),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers,
        },
        primitive: wgpu::PrimitiveState {
            cull_mode: mesh.then_some(wgpu::Face::Back),
            ..wgpu::PrimitiveState::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(fragment),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Appends the draw data of a batch's material, drawn without a transform, to `draws`.
fn push_batch(draws: &mut Vec<u8>, material: Option<&Material>) {
    let identity = Mat4::from(Affine3A::IDENTITY);
    for m in [identity; 3] {
        push(draws, &m.to_cols_array());
    }
    push_material(draws, material, -1.0, true);
}

impl OpaquePass {
    /// Appends the draw data of the frame's blended surfaces, particle batches, and ribbon
    /// batches to `draws`, and sorts them, farthest first, into the transparent pass's runs and
    /// its particle and segment buffers.
    pub(super) fn gather_transparent(
        &mut self,
        scene: &Scene,
        prepared: &Prepared,
        draws: &mut Vec<u8>,
    ) {
        let mut next = u32::try_from(draws.len() as u64 / DRAW_BYTES).unwrap_or(u32::MAX);
        let camera = scene.camera.position;
        let mut items: Vec<(f32, Item<'_>)> = Vec::new();
        for d in &prepared.main {
            let Some((r, true)) = self.resolve_any(scene, d) else {
                continue;
            };
            let Resolved {
                recorded,
                transform,
                node,
                material,
                cutoff,
            } = r;
            let model = transform * node;
            let normal = Mat4::from_mat3a(model.matrix3.inverse().transpose());
            for m in [Mat4::from(model), Mat4::from(model), normal] {
                push(draws, &m.to_cols_array());
            }
            push_material(draws, material, cutoff, true);
            let center = scene
                .meshes
                .get(recorded.mesh)
                .map_or(transform.translation.into(), |info| {
                    world_sphere(info.bounds, &transform).center
                });
            items.push((
                center.distance_squared(camera),
                Item::Surface {
                    recorded,
                    draw: next,
                },
            ));
            next = next.saturating_add(1);
        }
        for batch in prepared
            .particles
            .iter()
            .filter(|b| !b.particles.is_empty())
        {
            let material = batch.material.and_then(|h| scene.materials.get(h));
            push_batch(draws, material);
            let textures = texture_set(material);
            for particle in &batch.particles {
                let item = Item::Particle {
                    particle,
                    textures,
                    draw: next,
                };
                items.push((particle.position.distance_squared(camera), item));
            }
            next = next.saturating_add(1);
        }
        let mut edges = Vec::new();
        for batch in &prepared.ribbons {
            let material = batch.material.and_then(|h| scene.materials.get(h));
            let textures = texture_set(material);
            let before = items.len();
            for strip in &batch.strips {
                edges.clear();
                strip_edges(strip, camera, &mut edges);
                for pair in edges.windows(2) {
                    let edges = [pair[0], pair[1]];
                    let middle = (edges[0].center + edges[1].center) * 0.5;
                    let item = Item::Segment {
                        edges,
                        textures,
                        draw: next,
                    };
                    items.push((middle.distance_squared(camera), item));
                }
            }
            if items.len() > before {
                push_batch(draws, material);
                next = next.saturating_add(1);
            }
        }
        items.sort_by(|a, b| b.0.total_cmp(&a.0));

        let t = &mut self.transparent;
        t.runs.clear();
        t.particles.bytes.clear();
        t.segments.bytes.clear();
        let (mut particles, mut segments) = (0u32, 0u32);
        for (_, item) in items {
            match item {
                Item::Surface { recorded, draw } => t.runs.push(Run::Surface { recorded, draw }),
                Item::Particle {
                    particle,
                    textures,
                    draw,
                } => {
                    let bytes = &mut t.particles.bytes;
                    push(bytes, &particle.position.extend(particle.size).to_array());
                    push(bytes, &particle.color.to_array());
                    push_u32(bytes, &[draw, 0, 0, 0]);
                    match t.runs.last_mut() {
                        Some(Run::Particles {
                            textures: same,
                            count: n,
                            ..
                        }) if *same == textures => *n += 1,
                        _ => t.runs.push(Run::Particles {
                            textures,
                            first: particles,
                            count: 1,
                        }),
                    }
                    particles = particles.saturating_add(1);
                }
                Item::Segment {
                    edges,
                    textures,
                    draw,
                } => {
                    let bytes = &mut t.segments.bytes;
                    for e in edges {
                        push(bytes, &e.center.extend(e.u).to_array());
                        push(bytes, &e.side.extend(0.0).to_array());
                        push(bytes, &e.color.to_array());
                    }
                    push_u32(bytes, &[draw, 0, 0, 0]);
                    match t.runs.last_mut() {
                        Some(Run::Ribbons {
                            textures: same,
                            count: n,
                            ..
                        }) if *same == textures => *n += 1,
                        _ => t.runs.push(Run::Ribbons {
                            textures,
                            first: segments,
                            count: 1,
                        }),
                    }
                    segments = segments.saturating_add(1);
                }
            }
        }
    }

    /// Records the transparent pass over the 3D image, after the sky and the fog.
    pub(crate) fn record_transparent(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &Targets<'_>,
    ) {
        let Some(bind_group) = self.bind_group.take() else {
            return;
        };
        if self.transparent.runs.is_empty() {
            return;
        }
        let view = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
        let (image, reactive, depth) = (
            view(targets.image),
            view(targets.reactive),
            view(targets.depth),
        );
        let load = |view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("transparent"),
            color_attachments: &[load(&image), load(&reactive)],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &bind_group, &[]);
        pass.set_bind_group(2, &self.transparent.stream_group, &[]);
        let mut pipeline = None;
        let mut textures = None;
        let mut mesh = None;
        for run in &self.transparent.runs {
            let wanted = match run {
                Run::Surface { recorded, .. } => Bound::Material(recorded.pipelines),
                Run::Particles { .. } => Bound::Particles,
                Run::Ribbons { .. } => Bound::Ribbons,
            };
            if pipeline != Some(wanted) {
                let p = match wanted {
                    Bound::Particles => Some(&self.transparent.particle_pipeline),
                    Bound::Ribbons => Some(&self.transparent.ribbon_pipeline),
                    Bound::Material(0) => Some(&self.standard.transparent),
                    Bound::Material(n) => self
                        .custom
                        .get(usize::from(n - 1))
                        .map(|c| &c.pipelines.transparent),
                };
                let Some(p) = p else {
                    continue;
                };
                pass.set_pipeline(p);
                pipeline = Some(wanted);
            }
            if textures != Some(run.textures()) {
                let Some(group) = self.maps.group(run.textures()) else {
                    continue;
                };
                pass.set_bind_group(1, group, &[]);
                textures = Some(run.textures());
            }
            match *run {
                Run::Surface { recorded, draw } => {
                    let Some(m) = self.meshes.get(&recorded.mesh) else {
                        continue;
                    };
                    if mesh != Some(recorded.mesh) {
                        pass.set_vertex_buffer(0, m.vertices.buffer.slice(..));
                        pass.set_index_buffer(
                            m.indices.buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        mesh = Some(recorded.mesh);
                    }
                    let first = recorded.range.first_index;
                    pass.draw_indexed(
                        first..first + recorded.range.indices,
                        recorded.range.base_vertex,
                        draw..draw + 1,
                    );
                }
                Run::Particles { first, count, .. } | Run::Ribbons { first, count, .. } => {
                    pass.draw(0..6, first..first + count);
                }
            }
        }
    }
}
