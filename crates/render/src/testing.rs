//! Helpers for render's GPU tests: a validating device, captured GPU errors, and readbacks.

use std::sync::{Mutex, Once};

use log::{Level, Log, Metadata, Record};

use crate::gpu::{Gpu, GpuOptions};

/// Error lines that wgpu and the Vulkan validation layers log, from any thread.
static GPU_ERRORS: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Capture;

impl Log for Capture {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &Record<'_>) {
        if record.level() == Level::Error {
            GPU_ERRORS
                .lock()
                .unwrap()
                .push(format!("{}: {}", record.target(), record.args()));
        }
    }

    fn flush(&self) {}
}

fn capture_errors() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        log::set_logger(&Capture).unwrap();
        log::set_max_level(log::LevelFilter::Warn);
    });
    GPU_ERRORS.lock().unwrap().clear();
}

/// A device with validation on, its error lines captured.
pub(crate) fn gpu() -> Gpu {
    gpu_with(GpuOptions {
        validation: true,
        ..GpuOptions::default()
    })
}

/// A device created with `options`, its error lines captured.
pub(crate) fn gpu_with(options: GpuOptions) -> Gpu {
    capture_errors();
    Gpu::new(options).unwrap()
}

/// Removes and returns the captured error lines whose log target starts with `target`.
pub(crate) fn take_errors(target: &str) -> Vec<String> {
    let mut errors = GPU_ERRORS.lock().unwrap();
    let (taken, kept) = errors.drain(..).partition(|e| e.starts_with(target));
    *errors = kept;
    taken
}

pub(crate) fn assert_no_gpu_errors(gpu: &Gpu) {
    assert_eq!(gpu.validation_errors(), 0);
    assert_eq!(gpu.failure(), None);
    let errors = GPU_ERRORS.lock().unwrap();
    assert!(errors.is_empty(), "GPU errors: {errors:#?}");
}

/// Reads back a 2D texture of 4 bytes per pixel, after every submitted frame finished.
pub(crate) fn read_rgba8(gpu: &mut Gpu, texture: &wgpu::Texture) -> Vec<[u8; 4]> {
    read_texels(gpu, texture, 4).as_chunks::<4>().0.to_vec()
}

/// Reads back a 2D texture of `texel` bytes per pixel, rows top to bottom, after every
/// submitted frame finished.
pub(crate) fn read_texels(gpu: &mut Gpu, texture: &wgpu::Texture, texel: u32) -> Vec<u8> {
    let (width, height) = (texture.width(), texture.height());
    let row = (width * texel).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = gpu.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: u64::from(row * height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    gpu.queue().submit([encoder.finish()]);
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, |r| r.unwrap());
    gpu.wait_idle();
    let data = buffer.slice(..).get_mapped_range().unwrap();
    let mut texels = Vec::with_capacity((width * height * texel) as usize);
    for y in 0..height {
        let start = (y * row) as usize;
        texels.extend_from_slice(&data[start..start + (width * texel) as usize]);
    }
    texels
}

/// The value of IEEE half-precision bits.
pub(crate) fn f16_value(bits: u16) -> f32 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let mantissa = f32::from(bits & 0x3ff);
    sign * match exponent {
        0 => mantissa * 2f32.powi(-24),
        31 => f32::INFINITY,
        e => (1.0 + mantissa / 1024.0) * 2f32.powi(e - 15),
    }
}

/// Reads back a texture of half floats, `channels` per pixel.
pub(crate) fn read_f16(gpu: &mut Gpu, texture: &wgpu::Texture, channels: u32) -> Vec<f32> {
    read_texels(gpu, texture, channels * 2)
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f16_value(u16::from_le_bytes(*b)))
        .collect()
}

/// Reads back a buffer's first `floats` 32-bit floats, after every submitted frame finished.
pub(crate) fn read_f32(gpu: &mut Gpu, source: &wgpu::Buffer, floats: usize) -> Vec<f32> {
    let size = (floats as u64 * 4).next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT);
    let buffer = gpu.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_buffer_to_buffer(source, 0, &buffer, 0, size);
    gpu.queue().submit([encoder.finish()]);
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, |r| r.unwrap());
    gpu.wait_idle();
    let data = buffer.slice(..).get_mapped_range().unwrap();
    data.as_chunks::<4>().0[..floats]
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect()
}

/// Test hook for ENG-REN-061: a compute pass that keeps the GPU busy, so frames stay in flight.
pub(crate) struct Slow {
    pipeline: wgpu::ComputePipeline,
    bind_group: wgpu::BindGroup,
}

impl Slow {
    pub(crate) fn new(gpu: &mut Gpu, iterations: u32) -> Self {
        let device = gpu.device();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("slow"),
            size: 8,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.queue()
            .write_buffer(&buffer, 0, &[iterations.to_le_bytes(), [0; 4]].concat());
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("slow"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/slow.wgsl").into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("slow"),
            layout: None,
            module: &module,
            entry_point: Some("slow"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("slow"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        Self {
            pipeline,
            bind_group,
        }
    }

    pub(crate) fn record(&self, encoder: &mut wgpu::CommandEncoder) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
}
