//! The luminance histogram's compute pass and its read-back: each frame drawn with the world
//! bins the 3D image, and a later frame reads the bins back and adapts [`Exposure`] with the
//! real time passed since the last measurement.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use super::{Exposure, HISTOGRAM_BINS, LuminanceHistogram};
use crate::gpu::{FRAMES_IN_FLIGHT, Gpu, GpuBuffer, GpuTexture};

const IDLE: u8 = 0;
const MAPPING: u8 = 1;
const MAPPED: u8 = 2;

/// The side of the histogram's workgroup, in pixels.
const WORKGROUP: u32 = 16;
const HISTOGRAM_BYTES: u64 = HISTOGRAM_BINS as u64 * 4;

/// A buffer the histogram is copied into for reading back.
#[derive(Debug)]
struct Readback {
    buffer: GpuBuffer,
    state: Arc<AtomicU8>,
    /// The frame whose histogram it holds.
    frame: u64,
}

/// Automatic exposure on the GPU: the histogram pass, its read-backs, and the adapted state.
#[derive(Debug)]
pub(crate) struct ExposurePass {
    pipeline: wgpu::ComputePipeline,
    histogram: GpuBuffer,
    readbacks: Vec<Readback>,
    /// The newest frame whose histogram was read, plus one.
    measured_frame: u64,
    exposure: Exposure,
    /// Seconds passed since the last measurement adapted the exposure.
    unmeasured: f32,
    fixed: Option<f32>,
}

impl ExposurePass {
    /// Creates the pipeline and buffers, at Boot.
    pub(crate) fn new(gpu: &mut Gpu) -> Self {
        let histogram = gpu.create_buffer(&wgpu::BufferDescriptor {
            label: Some("luminance histogram"),
            size: HISTOGRAM_BYTES,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // One more than the frames in flight, so a frame finds one free while the two before
        // it wait to be read.
        let readbacks = (0..=FRAMES_IN_FLIGHT)
            .map(|_| Readback {
                buffer: gpu.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("luminance histogram readback"),
                    size: HISTOGRAM_BYTES,
                    usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                state: Arc::new(AtomicU8::new(IDLE)),
                frame: 0,
            })
            .collect();
        let device = gpu.device();
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("luminance histogram"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/exposure.wgsl").into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("luminance histogram"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        Self {
            pipeline,
            histogram,
            readbacks,
            measured_frame: 0,
            exposure: Exposure::default(),
            unmeasured: 0.0,
            fixed: None,
        }
    }

    /// The bind group that reads `image`; recreated with the frame targets.
    pub(crate) fn bind_group(&self, gpu: &Gpu, image: &GpuTexture) -> wgpu::BindGroup {
        let view = image
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("luminance histogram"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.histogram.buffer.as_entire_binding(),
                },
            ],
        })
    }

    /// Test hook: post-processing multiplies by `multiplier` instead of the adapted exposure;
    /// `None` returns to adaptation.
    pub(crate) fn fix(&mut self, multiplier: Option<f32>) {
        self.fixed = multiplier;
    }

    /// Adapts toward the newest histogram read back, over the `seconds` this frame adds, with
    /// the frame's exposure `bias` in stops; returns the multiplier this frame's
    /// post-processing uses.
    pub(crate) fn adapt(&mut self, seconds: f32, bias: f32) -> f32 {
        self.unmeasured += seconds.max(0.0);
        if let Some(histogram) = self.collect() {
            self.exposure
                .update(histogram.average_log2(), bias, self.unmeasured);
            self.unmeasured = 0.0;
        }
        self.current()
    }

    /// The multiplier post-processing uses, without adapting.
    pub(crate) fn current(&self) -> f32 {
        self.fixed.unwrap_or_else(|| self.exposure.multiplier())
    }

    /// Reads the histograms of the frames whose read-back buffers are mapped and returns the
    /// newest one not read before.
    fn collect(&mut self) -> Option<LuminanceHistogram> {
        let mut newest = None;
        for readback in &mut self.readbacks {
            if readback.state.load(Ordering::Acquire) != MAPPED {
                continue;
            }
            if readback.frame >= self.measured_frame
                && let Ok(view) = readback.buffer.buffer.get_mapped_range(..)
            {
                let mut h = LuminanceHistogram::default();
                for (bin, bytes) in h.bins.iter_mut().zip(view.as_chunks::<4>().0) {
                    *bin = u32::from_le_bytes(*bytes);
                }
                newest = Some(h);
                self.measured_frame = readback.frame + 1;
            }
            readback.buffer.buffer.unmap();
            readback.state.store(IDLE, Ordering::Release);
        }
        newest
    }

    /// Records the histogram of the 3D image that `bind_group` reads, of `size` pixels, and its
    /// copy to a free read-back buffer. With none free, the frame goes unmeasured.
    pub(crate) fn record(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        bind_group: &wgpu::BindGroup,
        size: (u32, u32),
    ) {
        let Some(readback) = self
            .readbacks
            .iter_mut()
            .find(|r| r.state.load(Ordering::Acquire) == IDLE)
        else {
            return;
        };
        encoder.clear_buffer(&self.histogram.buffer, 0, None);
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("luminance histogram"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, bind_group, &[]);
            pass.dispatch_workgroups(size.0.div_ceil(WORKGROUP), size.1.div_ceil(WORKGROUP), 1);
        }
        encoder.copy_buffer_to_buffer(
            &self.histogram.buffer,
            0,
            &readback.buffer.buffer,
            0,
            HISTOGRAM_BYTES,
        );
        readback.state.store(MAPPING, Ordering::Release);
        readback.frame = gpu.frame();
        let state = Arc::clone(&readback.state);
        encoder.map_buffer_on_submit(&readback.buffer.buffer, wgpu::MapMode::Read, .., move |r| {
            state.store(if r.is_ok() { MAPPED } else { IDLE }, Ordering::Release);
        });
    }
}

#[cfg(test)]
mod tests;
