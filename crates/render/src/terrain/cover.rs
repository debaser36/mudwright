//! Ground cover's scatter on the GPU (ENG-TER, Ground cover): a compute pass after skinning and
//! before the shadow pass, which places the frame's instances around the camera from the
//! terrain's heights, holes, and layer weights, as `mudwright_terrain::cover` places them on the
//! CPU (`shaders/cover.wgsl`).
//!
//! It runs as three dispatches. The first evaluates every kind's candidates around the camera
//! and counts those that grow within the frame's cover distance, the terrain's scaled by the
//! draw distance scale, into each kind's bins by key. The second, one workgroup, finds the bins
//! that keep the count within [`MAX_INSTANCES`], so the effective cover distance, and each
//! kind's count and first instance. The third evaluates the candidates again and writes those
//! below the kept bins, each kind's together, so a kind's instances are one range of the
//! instance buffer. Nothing carries over from a frame to the next: the bins are cleared first.
//!
//! Each primitive of a kind's mesh draws its instances with one indexed indirect draw, whose
//! instance count a copy takes from the state after the scatter. Its slot in the slot buffer
//! names its kind and its draw data, which the cover vertex shader reads (`shaders/opaque.wgsl`)
//! to find the kind's first instance.

use mudwright_terrain::Terrain;
use mudwright_terrain::cover::{BINS, CoverKind, MAX_INSTANCES, MAX_KINDS, THIN_FRACTION, kinds};

use super::{COMMON, layout_entry, uniform_entry};
use crate::gpu::{Device, Gpu, GpuBuffer};

const SHADER: &str = include_str!("../shaders/cover.wgsl");
/// The uniform: the frame vector, the counts, each kind's vector, and the kinds' layers.
const PARAMS_BYTES: u64 = 16 + 16 + 16 * MAX_KINDS as u64 + 4 * MAX_KINDS as u64;
/// The bytes of the frame vector and the counts, which every frame writes.
const FRAME_BYTES: usize = 32;
/// The state's words: the kept bins, the instances, the effective distance, an unused word,
/// then each kind's first instance, instances, and instances written.
const STATE_WORDS: u64 = 4 + 3 * MAX_KINDS as u64;
/// An instance in the instance buffer: two 16-byte vectors.
pub(crate) const INSTANCE_BYTES: u64 = 32;
/// The scatter dispatches' workgroup side, in candidate cells.
const GROUP: u32 = 8;
/// A draw's slot in the slot buffer, at the dynamic offset alignment: its draw data's index in
/// the opaque draw buffer and its kind.
const SLOT_BYTES: u64 = 256;
/// The bytes of a slot that the vertex shader reads.
const SLOT_USED: u64 = 16;
/// An indexed indirect draw's arguments: indices, instances, first index, base vertex, first
/// instance.
const ARGS_BYTES: u64 = 20;
/// The draw buffers' first capacity, in draws; it doubles when a frame needs more.
const FIRST_DRAWS: u64 = 16;

/// One draw of ground cover: one primitive of a kind's mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CoverDraw {
    /// The kind whose instances it draws.
    pub(crate) kind: u32,
    /// Its draw data's index in the opaque draw buffer.
    pub(crate) draw: u32,
    /// The primitive's first index, its indices, and its base vertex in its mesh's buffers.
    pub(crate) first_index: u32,
    pub(crate) indices: u32,
    pub(crate) base_vertex: i32,
}

/// The frame's draws' buffers: their indirect arguments and their slots.
struct DrawBuffers {
    args: GpuBuffer,
    slots: GpuBuffer,
    /// The draw pipelines' group 2: the instances, the state, and a slot.
    group: wgpu::BindGroup,
    /// Draws they have room for.
    capacity: u64,
}

/// The GPU data of a terrain with ground cover.
struct CoverBuffers {
    kinds: Vec<CoverKind>,
    cover_distance: f32,
    spacing: f32,
    params: GpuBuffer,
    histogram: GpuBuffer,
    state: GpuBuffer,
    instances: GpuBuffer,
    group: wgpu::BindGroup,
    draws: Option<DrawBuffers>,
    /// The frame's draws.
    drawn: Vec<CoverDraw>,
}

/// The scatter's pipelines, the layout of the draw pipelines' group 2, and the current
/// terrain's buffers if it has ground cover.
pub(crate) struct CoverScatter {
    layout: wgpu::BindGroupLayout,
    draw_layout: wgpu::BindGroupLayout,
    count: wgpu::ComputePipeline,
    resolve: wgpu::ComputePipeline,
    emit: wgpu::ComputePipeline,
    buffers: Option<CoverBuffers>,
}

/// The layout of the cover draw pipelines' group 2 (`shaders/opaque.wgsl`): the scatter's
/// instances and state, and a draw's slot at a dynamic offset.
pub(crate) fn draw_layout(device: &Device) -> wgpu::BindGroupLayout {
    let read = |binding| {
        layout_entry(
            binding,
            wgpu::ShaderStages::VERTEX,
            wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
        )
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ground cover draws"),
        entries: &[
            read(0),
            read(1),
            layout_entry(
                2,
                wgpu::ShaderStages::VERTEX,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(SLOT_USED),
                },
            ),
        ],
    })
}

fn storage_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    layout_entry(
        binding,
        wgpu::ShaderStages::COMPUTE,
        wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: false },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
    )
}

impl CoverScatter {
    /// Creates the pipelines, whose group 2 is the terrain's bind group, of `terrain` layout;
    /// `draw_layout` is the draw pipelines' group 2 (see [`draw_layout`]).
    pub(crate) fn new(
        device: &Device,
        terrain: &wgpu::BindGroupLayout,
        draw_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ground cover"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::COMPUTE),
                storage_entry(1),
                storage_entry(2),
                storage_entry(3),
            ],
        });
        let constants = format!(
            "const COVER_BINS: u32 = {BINS}u;\nconst THIN_FRACTION: f32 = {THIN_FRACTION};\n"
        );
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ground cover"),
            source: wgpu::ShaderSource::Wgsl([&constants, COMMON, SHADER].concat().into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ground cover"),
            bind_group_layouts: &[None, None, Some(terrain), Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            })
        };
        Self {
            count: pipeline("cover_count"),
            resolve: pipeline("cover_resolve"),
            emit: pipeline("cover_emit"),
            layout,
            draw_layout: draw_layout.clone(),
            buffers: None,
        }
    }

    /// Follows a newly uploaded terrain: releases the last one's buffers, once the frames in
    /// flight are done with them, and creates the new one's if it has ground cover.
    pub(crate) fn set_terrain(&mut self, gpu: &mut Gpu, terrain: Option<&Terrain>) {
        if let Some(old) = self.buffers.take() {
            for b in [old.params, old.histogram, old.state, old.instances] {
                gpu.release_buffer(b);
            }
            if let Some(d) = old.draws {
                gpu.release_buffer(d.args);
                gpu.release_buffer(d.slots);
            }
        }
        let Some(terrain) = terrain else {
            return;
        };
        let kinds = kinds(terrain);
        if kinds.is_empty() {
            return;
        }
        let storage = wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC;
        let mut buffer = |label, size, usage| {
            gpu.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let params = buffer(
            "ground cover params",
            PARAMS_BYTES,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let histogram = buffer(
            "ground cover bins",
            kinds.len() as u64 * u64::from(BINS) * 4,
            storage,
        );
        let state = buffer("ground cover state", STATE_WORDS * 4, storage);
        let instances = buffer(
            "ground cover instances",
            u64::from(MAX_INSTANCES) * INSTANCE_BYTES,
            storage,
        );
        let mut bytes = vec![0u8; FRAME_BYTES];
        for n in 0..MAX_KINDS {
            let k = kinds.get(n).map_or([1.0, 1.0, 1.0, 1.0], |k| {
                [k.cell, k.size.0, k.size.1, k.min_weight]
            });
            bytes.extend(k.iter().flat_map(|v| v.to_le_bytes()));
        }
        for n in 0..MAX_KINDS {
            let layer = kinds.get(n).map_or(0, |k| u32::from(k.layer));
            bytes.extend(layer.to_le_bytes());
        }
        gpu.queue().write_buffer(&params.buffer, 0, &bytes);
        fn entry(binding: u32, b: &GpuBuffer) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry {
                binding,
                resource: b.buffer.as_entire_binding(),
            }
        }
        let group = gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ground cover"),
            layout: &self.layout,
            entries: &[
                entry(0, &params),
                entry(1, &histogram),
                entry(2, &state),
                entry(3, &instances),
            ],
        });
        self.buffers = Some(CoverBuffers {
            kinds,
            cover_distance: terrain.cover_distance,
            spacing: terrain.spacing,
            params,
            histogram,
            state,
            instances,
            group,
            draws: None,
            drawn: Vec::new(),
        });
    }

    /// The kinds of ground cover of the current terrain; none without ground cover.
    pub(crate) fn kinds(&self) -> usize {
        self.buffers.as_ref().map_or(0, |b| b.kinds.len())
    }

    /// Sets the frame's draws: writes their indirect arguments, without their instance counts,
    /// which [`Self::copy_counts`] adds after the scatter, and their slots.
    pub(crate) fn set_draws(&mut self, gpu: &mut Gpu, draws: &[CoverDraw]) {
        let Some(b) = &mut self.buffers else {
            return;
        };
        b.drawn.clear();
        if draws.is_empty() {
            return;
        }
        let needed = draws.len() as u64;
        if b.draws.as_ref().is_none_or(|d| d.capacity < needed) {
            let capacity = needed.next_power_of_two().max(FIRST_DRAWS);
            let mut buffer = |label, size, usage| {
                gpu.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size,
                    usage: usage | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            };
            let args = buffer(
                "ground cover draws",
                capacity * ARGS_BYTES,
                wgpu::BufferUsages::INDIRECT,
            );
            let slots = buffer(
                "ground cover slots",
                capacity * SLOT_BYTES,
                wgpu::BufferUsages::UNIFORM,
            );
            let group = gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ground cover draws"),
                layout: &self.draw_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: b.instances.buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: b.state.buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &slots.buffer,
                            offset: 0,
                            size: wgpu::BufferSize::new(SLOT_USED),
                        }),
                    },
                ],
            });
            let new = DrawBuffers {
                args,
                slots,
                group,
                capacity,
            };
            if let Some(old) = b.draws.replace(new) {
                gpu.release_buffer(old.args);
                gpu.release_buffer(old.slots);
            }
        }
        let Some(d) = &b.draws else {
            return;
        };
        let mut args = Vec::with_capacity(draws.len() * ARGS_BYTES as usize);
        let mut slots = vec![0u8; draws.len() * SLOT_BYTES as usize];
        for (n, c) in draws.iter().enumerate() {
            let base = u32::from_le_bytes(c.base_vertex.to_le_bytes());
            for v in [c.indices, 0, c.first_index, base, 0] {
                args.extend(v.to_le_bytes());
            }
            let at = n * SLOT_BYTES as usize;
            slots[at..at + 4].copy_from_slice(&c.draw.to_le_bytes());
            slots[at + 4..at + 8].copy_from_slice(&c.kind.to_le_bytes());
        }
        gpu.queue().write_buffer(&d.args.buffer, 0, &args);
        gpu.queue().write_buffer(&d.slots.buffer, 0, &slots);
        b.drawn.extend_from_slice(draws);
    }

    /// Copies each draw's instance count, its kind's in the scatter's state, into its indirect
    /// arguments; recorded after the scatter and before the passes that draw ground cover.
    pub(crate) fn copy_counts(&self, encoder: &mut wgpu::CommandEncoder) {
        let Some((b, d)) = self
            .buffers
            .as_ref()
            .and_then(|b| Some((b, b.draws.as_ref()?)))
        else {
            return;
        };
        for (n, c) in (0u64..).zip(&b.drawn) {
            let count = (5 + 3 * u64::from(c.kind)) * 4;
            encoder.copy_buffer_to_buffer(
                &b.state.buffer,
                count,
                &d.args.buffer,
                n * ARGS_BYTES + 4,
                4,
            );
        }
    }

    /// Draws draw `n` of the frame's draws, in a pass with a cover draw pipeline set and its
    /// mesh's buffers bound.
    pub(crate) fn draw(&self, pass: &mut wgpu::RenderPass<'_>, n: usize) {
        let Some(d) = self.buffers.as_ref().and_then(|b| b.draws.as_ref()) else {
            return;
        };
        let n = n as u64;
        let offset = u32::try_from(n * SLOT_BYTES).unwrap_or(u32::MAX);
        pass.set_bind_group(2, &d.group, &[offset]);
        pass.draw_indexed_indirect(&d.args.buffer, n * ARGS_BYTES);
    }

    /// Records the frame's scatter around the camera that the terrain uniform holds, with the
    /// draw distance scale `scale`, reading the terrain through its bind group `terrain`.
    pub(crate) fn record(
        &self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        terrain: &wgpu::BindGroup,
        scale: f32,
    ) {
        let Some(b) = &self.buffers else {
            return;
        };
        encoder.clear_buffer(&b.histogram.buffer, 0, None);
        encoder.clear_buffer(&b.state.buffer, 0, None);
        let distance = b.cover_distance * scale;
        if distance <= 0.0 {
            return;
        }
        let kinds = u32::try_from(b.kinds.len()).unwrap_or(0);
        let mut frame = Vec::with_capacity(FRAME_BYTES);
        for v in [distance, BINS as f32 / distance, 1.0 / b.spacing, 0.0] {
            frame.extend(v.to_le_bytes());
        }
        for v in [kinds, MAX_INSTANCES, 0, 0] {
            frame.extend(v.to_le_bytes());
        }
        gpu.queue().write_buffer(&b.params.buffer, 0, &frame);
        // The widest window of candidate cells along an axis, a cell of margin on each side.
        let side = b
            .kinds
            .iter()
            .map(|k| (2.0 * distance / k.cell).floor() as u32 + 4)
            .max()
            .unwrap_or(0);
        let groups = side.div_ceil(GROUP);
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ground cover"),
            timestamp_writes: None,
        });
        pass.set_bind_group(2, terrain, &[]);
        pass.set_bind_group(3, &b.group, &[]);
        pass.set_pipeline(&self.count);
        pass.dispatch_workgroups(groups, groups, kinds);
        pass.set_pipeline(&self.resolve);
        pass.dispatch_workgroups(1, 1, 1);
        pass.set_pipeline(&self.emit);
        pass.dispatch_workgroups(groups, groups, kinds);
    }

    /// The buffers the scatter writes: the state and the instances.
    #[cfg(test)]
    pub(crate) fn buffers(&self) -> Option<(&wgpu::Buffer, &wgpu::Buffer)> {
        self.buffers
            .as_ref()
            .map(|b| (&b.state.buffer, &b.instances.buffer))
    }
}
