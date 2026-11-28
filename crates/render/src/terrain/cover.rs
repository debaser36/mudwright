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
}

/// The scatter's pipelines, and the current terrain's buffers if it has ground cover.
pub(crate) struct CoverScatter {
    layout: wgpu::BindGroupLayout,
    count: wgpu::ComputePipeline,
    resolve: wgpu::ComputePipeline,
    emit: wgpu::ComputePipeline,
    buffers: Option<CoverBuffers>,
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
    /// Creates the pipelines, whose group 2 is the terrain's bind group, of `terrain` layout.
    pub(crate) fn new(device: &Device, terrain: &wgpu::BindGroupLayout) -> Self {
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
        });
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
