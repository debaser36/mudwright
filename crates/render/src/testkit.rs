//! Helpers for other crates' GPU tests: readbacks of what the last frame drew.

use crate::gpu::Gpu;
use crate::passes::Passes;

/// Output texture `index` of the last frame drawn, four bytes per pixel, rows top to bottom;
/// `None` before a frame made it or when the readback fails.
pub fn read_output(gpu: &mut Gpu, passes: &Passes, index: usize) -> Option<Vec<[u8; 4]>> {
    let texture = passes.output(index)?.clone();
    let texels = read_texels(gpu, &texture, 4)?;
    Some(texels.as_chunks::<4>().0.to_vec())
}

/// The pixels where the depth prepass of the last frame drawn with the world found geometry,
/// rows top to bottom; `None` before such a frame or when the readback fails.
pub fn read_coverage(gpu: &mut Gpu, passes: &Passes) -> Option<Vec<bool>> {
    let depth = passes.depth()?.clone();
    let texels = read_texels(gpu, &depth, 4)?;
    // Reversed depth: the clear value 0 is the far plane.
    Some(
        texels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b) > 0.0)
            .collect(),
    )
}

/// Reads back a 2D texture of `texel` bytes per pixel, rows top to bottom, after every
/// submitted frame finished.
pub(crate) fn read_texels(gpu: &mut Gpu, texture: &wgpu::Texture, texel: u32) -> Option<Vec<u8>> {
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
    // A failed mapping shows as a failed `get_mapped_range` below.
    buffer.slice(..).map_async(wgpu::MapMode::Read, |_| ());
    gpu.wait_idle();
    let data = buffer.slice(..).get_mapped_range().ok()?;
    let mut texels = Vec::with_capacity((width * height * texel) as usize);
    for y in 0..height {
        let start = (y * row) as usize;
        texels.extend_from_slice(data.get(start..start + (width * texel) as usize)?);
    }
    Some(texels)
}
