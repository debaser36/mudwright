//! The transparent pass (ENG-REN, Frame and passes, pass 11): blended surfaces and particles,
//! sorted back to front together and drawn over the shaded and fogged 3D image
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
//! Each is fogged in its own shader as the fog pass fogs opaque geometry, toward the sky
//! cubemap's unfiltered level, which holds the sky without its discs, and blends its fogged
//! color over the image by its alpha. None writes depth or motion vectors. Each writes its
//! alpha to the reactive mask instead, keeping the greatest, so TAA's resolve leans on the
//! current frame where it is (ENG-REN-053).
//!
//! Items sort by their distance from the camera, farthest first: a surface by the center of its
//! mesh's bounds, a particle by its own center. Consecutive particles with the same textures
//! are one instanced draw. Ribbons join the sort in a later unit.

use mudwright_core::math::{Affine3A, Mat4};

use super::{
    DEPTH_FORMAT, DRAW_BYTES, OpaquePass, REACTIVE_FORMAT, Recorded, Resolved, Targets,
    VERTEX_LAYOUT, buffer, push, push_material, push_u32,
};
use crate::frame::Particle;
use crate::gpu::{Gpu, GpuBuffer};
use crate::maps::{TextureSet, texture_set};
use crate::passes::IMAGE_FORMAT;
use crate::prepare::{Prepared, world_sphere};
use crate::scene::Scene;

/// A particle in the particle buffer: center and side, color, and its batch's draw.
const PARTICLE_BYTES: u64 = 48;
/// The particle buffer's first capacity, in particles; it doubles when a frame needs more.
const FIRST_PARTICLES: u64 = 1024;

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
}

impl Run {
    /// The textures its material binds.
    pub(crate) fn textures(&self) -> &TextureSet {
        match self {
            Self::Surface { recorded, .. } => &recorded.textures,
            Self::Particles { textures, .. } => textures,
        }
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
}

/// The transparent pass's pipelines and particle buffer, and the frame's runs.
pub(super) struct TransparentPass {
    layout: wgpu::PipelineLayout,
    particle_layout: wgpu::BindGroupLayout,
    particle_pipeline: wgpu::RenderPipeline,
    particles: GpuBuffer,
    particle_group: wgpu::BindGroup,
    particle_bytes: Vec<u8>,
    /// The frame's runs, farthest first.
    pub(super) runs: Vec<Run>,
}

impl TransparentPass {
    /// Creates the particle pipeline and buffer. `opaque` and `maps` are the layouts of the
    /// opaque pass's bind group and the material textures', which the pass shares.
    pub(super) fn new(
        gpu: &mut Gpu,
        opaque: &wgpu::BindGroupLayout,
        maps: &wgpu::BindGroupLayout,
        module: &wgpu::ShaderModule,
    ) -> Self {
        let particles = buffer(
            gpu,
            "particles",
            FIRST_PARTICLES * PARTICLE_BYTES,
            wgpu::BufferUsages::STORAGE,
        );
        let device = gpu.device();
        let particle_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("particles"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("transparent"),
            bind_group_layouts: &[Some(opaque), Some(maps), Some(&particle_layout)],
            immediate_size: 0,
        });
        let particle_pipeline = pipeline(
            device,
            &layout,
            module,
            ("particles", "particle_vertex", "particle"),
            false,
        );
        let particle_group = particle_group(device, &particle_layout, &particles);
        Self {
            layout,
            particle_layout,
            particle_pipeline,
            particles,
            particle_group,
            particle_bytes: Vec::new(),
            runs: Vec::new(),
        }
    }

    /// A blended surface's pipeline with fragment entry point `fragment` of `module`.
    pub(super) fn surface_pipeline(
        &self,
        device: &wgpu::Device,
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

    /// Uploads the frame's particles, growing the buffer when they don't fit.
    pub(super) fn upload(&mut self, gpu: &mut Gpu) {
        let needed = self.particle_bytes.len() as u64;
        if self.particles.buffer.size() < needed {
            let size = needed.next_power_of_two();
            let old = std::mem::replace(
                &mut self.particles,
                buffer(gpu, "particles", size, wgpu::BufferUsages::STORAGE),
            );
            gpu.release_buffer(old);
            self.particle_group =
                particle_group(gpu.device(), &self.particle_layout, &self.particles);
        }
        if !self.particle_bytes.is_empty() {
            gpu.queue()
                .write_buffer(&self.particles.buffer, 0, &self.particle_bytes);
        }
    }
}

fn particle_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    particles: &GpuBuffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("particles"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: particles.buffer.as_entire_binding(),
        }],
    })
}

/// A transparent pipeline: it tests depth without writing it, blends premultiplied color over
/// the 3D image, and keeps the greatest value in the reactive mask. A `mesh` pipeline reads the
/// mesh's vertex buffer and culls back faces; a particle pipeline reads neither.
fn pipeline(
    device: &wgpu::Device,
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

impl OpaquePass {
    /// Appends the draw data of the frame's blended surfaces and particle batches to `draws`,
    /// and sorts them, farthest first, into the transparent pass's runs and particle buffer.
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
            let identity = Mat4::from(Affine3A::IDENTITY);
            for m in [identity; 3] {
                push(draws, &m.to_cols_array());
            }
            push_material(draws, material, -1.0, true);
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
        items.sort_by(|a, b| b.0.total_cmp(&a.0));

        let t = &mut self.transparent;
        t.runs.clear();
        t.particle_bytes.clear();
        let mut count = 0u32;
        for (_, item) in items {
            match item {
                Item::Surface { recorded, draw } => t.runs.push(Run::Surface { recorded, draw }),
                Item::Particle {
                    particle,
                    textures,
                    draw,
                } => {
                    push(
                        &mut t.particle_bytes,
                        &particle.position.extend(particle.size).to_array(),
                    );
                    push(&mut t.particle_bytes, &particle.color.to_array());
                    push_u32(&mut t.particle_bytes, &[draw, 0, 0, 0]);
                    match t.runs.last_mut() {
                        Some(Run::Particles {
                            textures: same,
                            count: n,
                            ..
                        }) if *same == textures => *n += 1,
                        _ => t.runs.push(Run::Particles {
                            textures,
                            first: count,
                            count: 1,
                        }),
                    }
                    count = count.saturating_add(1);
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
        pass.set_bind_group(2, &self.transparent.particle_group, &[]);
        // The pipeline bound: `None` for particles, else the material pipelines' index.
        let mut pipeline: Option<Option<u16>> = None;
        let mut textures = None;
        let mut mesh = None;
        for run in &self.transparent.runs {
            let wanted = match run {
                Run::Surface { recorded, .. } => Some(recorded.pipelines),
                Run::Particles { .. } => None,
            };
            if pipeline != Some(wanted) {
                let p = match wanted {
                    None => Some(&self.transparent.particle_pipeline),
                    Some(0) => Some(&self.standard.transparent),
                    Some(n) => self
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
                Run::Particles { first, count, .. } => pass.draw(0..6, first..first + count),
            }
        }
    }
}
