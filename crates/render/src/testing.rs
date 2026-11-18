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
    capture_errors();
    Gpu::new(GpuOptions {
        validation: true,
        ..GpuOptions::default()
    })
    .unwrap()
}

pub(crate) fn assert_no_gpu_errors(gpu: &Gpu) {
    assert_eq!(gpu.validation_errors(), 0);
    assert_eq!(gpu.failure(), None);
    let errors = GPU_ERRORS.lock().unwrap();
    assert!(errors.is_empty(), "GPU errors: {errors:#?}");
}

/// Reads back a 2D texture of 4 bytes per pixel, after every submitted frame finished.
pub(crate) fn read_rgba8(gpu: &mut Gpu, texture: &wgpu::Texture) -> Vec<[u8; 4]> {
    let (width, height) = (texture.width(), texture.height());
    let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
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
    let mut pixels = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        let start = (y * row) as usize;
        pixels.extend_from_slice(data[start..start + (width * 4) as usize].as_chunks::<4>().0);
    }
    pixels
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
