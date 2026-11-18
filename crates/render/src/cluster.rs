//! Light, decal, and interior volume clusters of the main view (ENG-REN, Lighting and Decals).
//!
//! The view is divided into [`CLUSTER_TILES_X`] × [`CLUSTER_TILES_Y`] tiles on screen and
//! [`CLUSTER_SLICES`] depth slices. A compute pass (ADR-0017) assigns each cluster the local
//! lights whose range reaches it, up to [`MAX_LIGHTS_PER_CLUSTER`] of the highest reach at its
//! center, and the decals and interior volumes whose boxes overlap it, up to
//! [`MAX_DECALS_PER_CLUSTER`] and [`MAX_VOLUMES_PER_CLUSTER`] with centers nearest its center
//! (ENG-REN-045, ENG-REN-084). In development builds the pass reads back each cluster's
//! overflow for render's statistics, a few frames late since it waits for the GPU.
//!
//! Geometry is in view space: the camera at the origin, looking down -Z with +Y up. Depth
//! slices divide the distance from the near to the far plane exponentially, so slices near the
//! camera are thin. Tile rows count from the top of the screen.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use mudwright_core::math::{Mat3, Quat, Vec3};

use crate::gpu::{FRAMES_IN_FLIGHT, Gpu, GpuBuffer};
use crate::prepare::{MAX_DECALS_IN_VIEW, MAX_LIGHTS_IN_VIEW, MAX_VOLUMES_IN_VIEW, Prepared};
use crate::scene::Scene;
use crate::view::Camera;

/// Tiles across the screen.
pub const CLUSTER_TILES_X: u32 = 16;
/// Tiles down the screen.
pub const CLUSTER_TILES_Y: u32 = 9;
/// Depth slices.
pub const CLUSTER_SLICES: u32 = 24;
/// The number of clusters.
pub const CLUSTERS: usize = (CLUSTER_TILES_X * CLUSTER_TILES_Y * CLUSTER_SLICES) as usize;
/// The most local lights a cluster holds (ENG-REN-045).
pub const MAX_LIGHTS_PER_CLUSTER: usize = 64;
/// The most decals a cluster applies (ENG-REN-084).
pub const MAX_DECALS_PER_CLUSTER: usize = 16;
/// The most interior volumes a cluster applies (ENG-REN-084).
pub const MAX_VOLUMES_PER_CLUSTER: usize = 4;

/// Index slots per cluster in the index buffer: lights, then decals, then volumes.
const STRIDE: usize = MAX_LIGHTS_PER_CLUSTER + MAX_DECALS_PER_CLUSTER + MAX_VOLUMES_PER_CLUSTER;
/// Bytes per cluster header: kept counts, then overflows, each 4 `u32`.
const HEADER_BYTES: u64 = 32;
const LIGHT_BYTES: u64 = 32;
const BOX_BYTES: u64 = 48;
const PARAMS_BYTES: u64 = 32;
const WORKGROUP: u32 = 64;

/// A cluster's coordinates: tile column, tile row from the top, depth slice.
pub type ClusterId = [u32; 3];

/// The cluster grid of a camera's view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClusterGrid {
    tan_x: f32,
    tan_y: f32,
    near: f32,
    far: f32,
}

impl ClusterGrid {
    /// The grid of `camera`'s view at this width-to-height ratio.
    pub fn new(camera: &Camera, aspect: f32) -> Self {
        let tan_y = (camera.fov_y * 0.5).tan();
        Self {
            tan_x: tan_y * aspect,
            tan_y,
            near: camera.near,
            far: camera.far,
        }
    }

    /// The view depth of slice boundary `k`, from the near plane at 0 to the far plane at
    /// [`CLUSTER_SLICES`].
    pub fn slice_depth(&self, k: u32) -> f32 {
        self.near * (self.far / self.near).powf(k as f32 / CLUSTER_SLICES as f32)
    }

    /// The tile's edges as tangents: left, right, bottom, top.
    fn tile(&self, c: ClusterId) -> [f32; 4] {
        let nx = |i: u32| -1.0 + 2.0 * i as f32 / CLUSTER_TILES_X as f32;
        let ny = |j: u32| 1.0 - 2.0 * j as f32 / CLUSTER_TILES_Y as f32;
        [
            nx(c[0]) * self.tan_x,
            nx(c[0] + 1) * self.tan_x,
            ny(c[1] + 1) * self.tan_y,
            ny(c[1]) * self.tan_y,
        ]
    }

    /// The box around a cluster in view space: its minimum and maximum corners.
    pub fn bounds(&self, c: ClusterId) -> (Vec3, Vec3) {
        let [x0, x1, y0, y1] = self.tile(c);
        let (z0, z1) = (self.slice_depth(c[2]), self.slice_depth(c[2] + 1));
        let lo = |a: f32, b: f32| (a * z0).min(a * z1).min(b * z0).min(b * z1);
        let hi = |a: f32, b: f32| (a * z0).max(a * z1).max(b * z0).max(b * z1);
        (
            Vec3::new(lo(x0, x1), lo(y0, y1), -z1),
            Vec3::new(hi(x0, x1), hi(y0, y1), -z0),
        )
    }

    /// A cluster's center in view space: on its tile's central ray, halfway between its
    /// slice's depths.
    pub fn center(&self, c: ClusterId) -> Vec3 {
        let [x0, x1, y0, y1] = self.tile(c);
        let zm = 0.5 * (self.slice_depth(c[2]) + self.slice_depth(c[2] + 1));
        Vec3::new(0.5 * (x0 + x1) * zm, 0.5 * (y0 + y1) * zm, -zm)
    }

    /// The cluster holding a point in view space, if it lies in the view.
    pub fn cluster_of(&self, p: Vec3) -> Option<ClusterId> {
        let z = -p.z;
        if !(self.near..self.far).contains(&z) {
            return None;
        }
        let nx = p.x / (z * self.tan_x);
        let ny = p.y / (z * self.tan_y);
        if !(-1.0..1.0).contains(&nx) || !(-1.0..1.0).contains(&ny) {
            return None;
        }
        let i = ((nx + 1.0) * 0.5 * CLUSTER_TILES_X as f32) as u32;
        let j = ((1.0 - ny) * 0.5 * CLUSTER_TILES_Y as f32) as u32;
        let k = ((z / self.near).ln() / (self.far / self.near).ln() * CLUSTER_SLICES as f32) as u32;
        Some([
            i.min(CLUSTER_TILES_X - 1),
            j.min(CLUSTER_TILES_Y - 1),
            k.min(CLUSTER_SLICES - 1),
        ])
    }
}

/// The cluster at a linear index.
fn from_linear(n: usize) -> ClusterId {
    let n = n as u32;
    [
        n % CLUSTER_TILES_X,
        (n / CLUSTER_TILES_X) % CLUSTER_TILES_Y,
        n / (CLUSTER_TILES_X * CLUSTER_TILES_Y),
    ]
}

/// A cluster that had more lights, decals, or interior volumes than it holds, and how many
/// of each it left out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClusterOverflow {
    /// The cluster.
    pub cluster: ClusterId,
    /// Local lights left out.
    pub lights: u32,
    /// Decals left out.
    pub decals: u32,
    /// Interior volumes left out.
    pub volumes: u32,
}

/// A local light as the assignment sees it, in view space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CullLight {
    pub(crate) center: Vec3,
    pub(crate) range: f32,
    pub(crate) intensity: f32,
}

/// A decal's or volume's box as the assignment sees it: the view-space box around it, and
/// its center.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CullBox {
    pub(crate) min: Vec3,
    pub(crate) max: Vec3,
    pub(crate) center: Vec3,
}

/// The frame's input to the assignment, in the order of [`Prepared`]'s lights, decals, and
/// volumes, so a cluster's indices point into those lists.
#[derive(Clone, Debug)]
pub(crate) struct ClusterInputs {
    pub(crate) grid: ClusterGrid,
    pub(crate) lights: Vec<CullLight>,
    pub(crate) decals: Vec<CullBox>,
    pub(crate) volumes: Vec<CullBox>,
}

/// The view-space box around a rotated box.
fn view_box(to_view: Quat, eye: Vec3, position: Vec3, rotation: Quat, size: Vec3) -> CullBox {
    let center = to_view * (position - eye);
    let m = Mat3::from_quat(to_view * rotation);
    let h = size * 0.5;
    let extent = m.x_axis.abs() * h.x + m.y_axis.abs() * h.y + m.z_axis.abs() * h.z;
    CullBox {
        min: center - extent,
        max: center + extent,
        center,
    }
}

impl ClusterInputs {
    /// Gathers the lights, decals, and volumes in view that `prepared` lists.
    pub(crate) fn gather(scene: &Scene, prepared: &Prepared, aspect: f32) -> Self {
        let camera = &scene.camera;
        let to_view = camera.rotation.inverse();
        let eye = camera.position;
        let lights = prepared
            .lights
            .iter()
            .filter_map(|&h| scene.lights.get(h))
            .map(|l| CullLight {
                center: to_view * (l.position - eye),
                range: l.range,
                intensity: l.intensity,
            })
            .collect();
        let decals = prepared
            .decals
            .iter()
            .filter_map(|&h| scene.decals.get(h))
            .map(|d| {
                let d = &d.decal;
                view_box(to_view, eye, d.position, d.rotation, d.size)
            })
            .collect();
        let volumes = prepared
            .volumes
            .iter()
            .filter_map(|&h| scene.volumes.get(h))
            .map(|v| view_box(to_view, eye, v.position, v.rotation, v.size))
            .collect();
        Self {
            grid: ClusterGrid::new(camera, aspect),
            lights,
            decals,
            volumes,
        }
    }
}

fn push(out: &mut Vec<u8>, values: &[f32]) {
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

fn push_box(out: &mut Vec<u8>, b: &CullBox) {
    push(out, &[b.min.x, b.min.y, b.min.z, 0.0]);
    push(out, &[b.max.x, b.max.y, b.max.z, 0.0]);
    push(out, &[b.center.x, b.center.y, b.center.z, 0.0]);
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn read_u32(bytes: &[u8], at: usize) -> u32 {
    bytes
        .get(at..at + 4)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u32::from_le_bytes)
}

/// The overflowing clusters in a copy of the header buffer.
fn overflows(headers: &[u8]) -> Vec<ClusterOverflow> {
    (0..CLUSTERS)
        .filter_map(|n| {
            let at = n * HEADER_BYTES as usize + 16;
            let o = ClusterOverflow {
                cluster: from_linear(n),
                lights: read_u32(headers, at),
                decals: read_u32(headers, at + 4),
                volumes: read_u32(headers, at + 8),
            };
            (o.lights + o.decals + o.volumes > 0).then_some(o)
        })
        .collect()
}

const IDLE: u8 = 0;
const MAPPING: u8 = 1;
const MAPPED: u8 = 2;

/// A buffer the header buffer is copied into for reading back overflows.
#[derive(Debug)]
struct Readback {
    buffer: GpuBuffer,
    state: Arc<AtomicU8>,
    /// The frame whose headers it holds.
    frame: u64,
}

/// The cluster assignment pass and its buffers.
#[derive(Debug)]
pub(crate) struct ClusterPass {
    pipeline: wgpu::ComputePipeline,
    bind_group: wgpu::BindGroup,
    params: GpuBuffer,
    lights: GpuBuffer,
    decals: GpuBuffer,
    volumes: GpuBuffer,
    headers: GpuBuffer,
    indices: GpuBuffer,
    readbacks: Vec<Readback>,
    /// The overflowing clusters of the latest frame read back.
    overflow: Vec<ClusterOverflow>,
    /// That frame, plus 1; 0 before any.
    overflow_frame: u64,
}

impl ClusterPass {
    /// Creates the pass. With `count_overflow`, it reads back each cluster's overflow, as
    /// development builds do (`crate::warn::DEVELOPMENT`).
    pub(crate) fn new(gpu: &mut Gpu, count_overflow: bool) -> Self {
        let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let mut buffer = |label: &'static str, size: u64, usage: wgpu::BufferUsages| {
            gpu.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let params = buffer(
            "cluster params",
            PARAMS_BYTES,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let lights = buffer(
            "cluster lights",
            MAX_LIGHTS_IN_VIEW as u64 * LIGHT_BYTES,
            storage,
        );
        let decals = buffer(
            "cluster decals",
            MAX_DECALS_IN_VIEW as u64 * BOX_BYTES,
            storage,
        );
        let volumes = buffer(
            "cluster volumes",
            MAX_VOLUMES_IN_VIEW as u64 * BOX_BYTES,
            storage,
        );
        let headers_bytes = CLUSTERS as u64 * HEADER_BYTES;
        let headers = buffer(
            "cluster headers",
            headers_bytes,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        );
        let indices = buffer(
            "cluster indices",
            (CLUSTERS * STRIDE * 4) as u64,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        );
        let readbacks = if count_overflow {
            (0..FRAMES_IN_FLIGHT)
                .map(|_| Readback {
                    buffer: buffer(
                        "cluster overflow readback",
                        headers_bytes,
                        wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                    ),
                    state: Arc::new(AtomicU8::new(IDLE)),
                    frame: 0,
                })
                .collect()
        } else {
            Vec::new()
        };

        let device = gpu.device();
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cluster assignment"),
            source: wgpu::ShaderSource::Wgsl(include_str!("cluster.wgsl").into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("cluster assignment"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cluster assignment"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                (0, &params),
                (1, &lights),
                (2, &decals),
                (3, &volumes),
                (4, &headers),
                (5, &indices),
            ]
            .map(|(binding, b)| wgpu::BindGroupEntry {
                binding,
                resource: b.buffer.as_entire_binding(),
            }),
        });
        Self {
            pipeline,
            bind_group,
            params,
            lights,
            decals,
            volumes,
            headers,
            indices,
            readbacks,
            overflow: Vec::new(),
            overflow_frame: 0,
        }
    }

    /// The buffers shading reads the assignment from: each cluster's header, and its indices.
    pub(crate) fn assignment(&self) -> (&wgpu::Buffer, &wgpu::Buffer) {
        (&self.headers.buffer, &self.indices.buffer)
    }

    /// The overflowing clusters of the latest frame read back; empty without overflow
    /// counting.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "render's statistics report it later in M11")
    )]
    pub(crate) fn overflow(&self) -> &[ClusterOverflow] {
        &self.overflow
    }

    /// Uploads the frame's inputs and records the assignment, and in development builds the
    /// copy that reads back its overflows.
    pub(crate) fn record(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        inputs: &ClusterInputs,
    ) {
        self.collect();
        let queue = gpu.queue();
        let lights = &inputs.lights[..inputs.lights.len().min(MAX_LIGHTS_IN_VIEW)];
        let decals = &inputs.decals[..inputs.decals.len().min(MAX_DECALS_IN_VIEW)];
        let volumes = &inputs.volumes[..inputs.volumes.len().min(MAX_VOLUMES_IN_VIEW)];

        let g = &inputs.grid;
        let mut params = Vec::with_capacity(PARAMS_BYTES as usize);
        push(&mut params, &[g.tan_x, g.tan_y, g.near, g.far]);
        for n in [lights.len(), decals.len(), volumes.len(), 0] {
            params.extend_from_slice(&count(n).to_le_bytes());
        }
        queue.write_buffer(&self.params.buffer, 0, &params);

        let mut bytes = Vec::with_capacity(lights.len() * LIGHT_BYTES as usize);
        for l in lights {
            push(&mut bytes, &[l.center.x, l.center.y, l.center.z, l.range]);
            push(&mut bytes, &[l.intensity, 0.0, 0.0, 0.0]);
        }
        if !bytes.is_empty() {
            queue.write_buffer(&self.lights.buffer, 0, &bytes);
        }
        for (list, target) in [(decals, &self.decals), (volumes, &self.volumes)] {
            let mut bytes = Vec::with_capacity(list.len() * BOX_BYTES as usize);
            for b in list {
                push_box(&mut bytes, b);
            }
            if !bytes.is_empty() {
                queue.write_buffer(&target.buffer, 0, &bytes);
            }
        }

        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("cluster assignment"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.dispatch_workgroups(count(CLUSTERS).div_ceil(WORKGROUP), 1, 1);
        }

        // A read-back buffer still being mapped or read skips this frame's overflows.
        let slot = (gpu.frame() % FRAMES_IN_FLIGHT as u64) as usize;
        let Some(readback) = self.readbacks.get_mut(slot) else {
            return;
        };
        if readback.state.load(Ordering::Acquire) != IDLE {
            return;
        }
        encoder.copy_buffer_to_buffer(
            &self.headers.buffer,
            0,
            &readback.buffer.buffer,
            0,
            CLUSTERS as u64 * HEADER_BYTES,
        );
        readback.state.store(MAPPING, Ordering::Release);
        readback.frame = gpu.frame();
        let state = Arc::clone(&readback.state);
        encoder.map_buffer_on_submit(&readback.buffer.buffer, wgpu::MapMode::Read, .., move |r| {
            state.store(if r.is_ok() { MAPPED } else { IDLE }, Ordering::Release);
        });
    }

    /// Reads the overflows of the frames whose read-back buffers are mapped.
    fn collect(&mut self) {
        for readback in &self.readbacks {
            if readback.state.load(Ordering::Acquire) != MAPPED {
                continue;
            }
            if readback.frame >= self.overflow_frame
                && let Ok(view) = readback.buffer.buffer.get_mapped_range(..)
            {
                self.overflow = overflows(&view);
                self.overflow_frame = readback.frame + 1;
            }
            readback.buffer.buffer.unmap();
            readback.state.store(IDLE, Ordering::Release);
        }
    }

    /// Releases the pass's buffers; they are destroyed once their frames have finished.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "Passes keeps its cluster pass for the device's lifetime"
        )
    )]
    pub(crate) fn release(self, gpu: &mut Gpu) {
        for b in [
            self.params,
            self.lights,
            self.decals,
            self.volumes,
            self.headers,
            self.indices,
        ] {
            gpu.release_buffer(b);
        }
        for r in self.readbacks {
            if r.state.load(Ordering::Acquire) == MAPPED {
                r.buffer.buffer.unmap();
            }
            gpu.release_buffer(r.buffer);
        }
    }
}

#[cfg(test)]
mod tests;
