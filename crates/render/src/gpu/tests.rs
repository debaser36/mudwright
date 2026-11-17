use std::sync::{Mutex, Once};

use log::{Level, Log, Metadata, Record};

use super::*;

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

fn gpu() -> Gpu {
    capture_errors();
    Gpu::new(GpuOptions {
        validation: true,
        ..GpuOptions::default()
    })
    .unwrap()
}

fn assert_no_gpu_errors(gpu: &Gpu) {
    assert_eq!(gpu.validation_errors(), 0);
    assert_eq!(gpu.failure(), None);
    let errors = GPU_ERRORS.lock().unwrap();
    assert!(errors.is_empty(), "GPU errors: {errors:#?}");
}

fn texture_desc(
    size: (u32, u32, u32),
    mips: u32,
    samples: u32,
    dimension: wgpu::TextureDimension,
    format: wgpu::TextureFormat,
) -> wgpu::TextureDescriptor<'static> {
    wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: size.2,
        },
        mip_level_count: mips,
        sample_count: samples,
        dimension,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    }
}

fn buffer_desc(size: u64) -> wgpu::BufferDescriptor<'static> {
    wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    }
}

// req: ENG-REN-018
#[test]
fn texture_bytes_count_every_level_layer_and_sample() {
    use wgpu::TextureDimension::{D2, D3};
    use wgpu::TextureFormat as F;
    // 1024² RGBA8 with its 11 levels: 4 bytes × (4^11 − 1) / 3 texels.
    let full: u64 = (0..11).map(|l| (1024u64 >> l).pow(2) * 4).sum();
    assert_eq!(
        texture_bytes(&texture_desc((1024, 1024, 1), 11, 1, D2, F::Rgba8UnormSrgb)),
        full
    );
    // BC7: 16 bytes per 4×4 block; a 2×2 level still takes a whole block.
    assert_eq!(
        texture_bytes(&texture_desc((8, 8, 1), 3, 1, D2, F::Bc7RgbaUnormSrgb)),
        4 * 16 + 16 + 16
    );
    // A cubemap's 6 faces, a 4× multisampled depth target, depth with stencil, and a volume.
    assert_eq!(
        texture_bytes(&texture_desc((128, 128, 6), 1, 1, D2, F::Rgba16Float)),
        128 * 128 * 8 * 6
    );
    assert_eq!(
        texture_bytes(&texture_desc((1920, 1080, 1), 1, 4, D2, F::Depth32Float)),
        1920 * 1080 * 4 * 4
    );
    assert_eq!(
        texture_bytes(&texture_desc((16, 16, 1), 1, 1, D2, F::Depth24PlusStencil8)),
        16 * 16 * 5
    );
    assert_eq!(
        texture_bytes(&texture_desc((16, 16, 16), 2, 1, D3, F::R8Unorm)),
        16 * 16 * 16 + 8 * 8 * 8
    );
}

// The adapter hook fails before any device exists, with a message naming the problem.
#[test]
fn failed_adapter_selection_names_the_problem() {
    let err = Gpu::new(GpuOptions {
        fail_adapter: true,
        ..GpuOptions::default()
    })
    .unwrap_err();
    assert!(matches!(err, GpuError::NoAdapter(_)));
    assert!(err.to_string().starts_with("no Vulkan GPU found"));
}

// req: ENG-REN-018
#[test]
#[ignore = "device: GPU"]
fn memory_count_covers_every_resource_until_it_is_destroyed() {
    let mut gpu = gpu();
    let a = gpu.create_buffer(&buffer_desc(65_536));
    let b = gpu.create_buffer(&buffer_desc(256));
    let desc = texture_desc(
        (512, 512, 1),
        10,
        1,
        wgpu::TextureDimension::D2,
        wgpu::TextureFormat::Rgba8Unorm,
    );
    let t = gpu.create_texture(&desc);
    let t_bytes = texture_bytes(&desc);
    assert_eq!(
        gpu.memory(),
        GpuMemory {
            buffers: 65_536 + 256,
            textures: t_bytes
        }
    );

    // Released resources stay counted until their frame has finished.
    gpu.begin_frame();
    gpu.release_buffer(a);
    gpu.release_texture(t);
    assert_eq!(gpu.memory().total(), 65_536 + 256 + t_bytes);
    gpu.submit_frame([]);
    gpu.wait_idle();
    assert_eq!(
        gpu.memory(),
        GpuMemory {
            buffers: 256,
            textures: 0
        }
    );
    // A resource released in the frame being recorded waits for that frame's submission.
    gpu.release_buffer(b);
    gpu.wait_idle();
    assert_eq!(gpu.memory().buffers, 256);
    gpu.submit_frame([]);
    gpu.wait_idle();
    assert_eq!(gpu.memory().total(), 0);
    assert_no_gpu_errors(&gpu);
}

/// The test hook that slows the GPU: a compute pass that spins one invocation for a while.
struct SlowPass {
    pipeline: wgpu::ComputePipeline,
    bind_group: wgpu::BindGroup,
    _sink: GpuBuffer,
}

const SLOW_SHADER: &str = "
@group(0) @binding(0) var<storage, read_write> sink: array<u32, 2>;

@compute @workgroup_size(1)
fn main() {
    var x = sink[0];
    for (var i = 0u; i < sink[1]; i++) {
        x = x * 1664525u + 1013904223u;
    }
    sink[0] = x;
}
";

impl SlowPass {
    fn new(gpu: &mut Gpu, iterations: u32) -> Self {
        let sink = gpu.create_buffer(&wgpu::BufferDescriptor {
            label: Some("slow pass"),
            size: 8,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut init = [0u8; 8];
        init[4..].copy_from_slice(&iterations.to_le_bytes());
        gpu.queue().write_buffer(&sink.buffer, 0, &init);
        let device = gpu.device();
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("slow pass"),
            source: wgpu::ShaderSource::Wgsl(SLOW_SHADER.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("slow pass"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: sink.buffer.as_entire_binding(),
            }],
        });
        Self {
            pipeline,
            bind_group,
            _sink: sink,
        }
    }

    fn record(&self, encoder: &mut wgpu::CommandEncoder) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
}

// ENG-REN-061, untagged until render's GPU scene unloads a test area through the retained scene.
#[test]
#[ignore = "device: GPU"]
fn resources_released_every_frame_outlive_their_frames_in_flight() {
    let mut gpu = gpu();
    let slow = SlowPass::new(&mut gpu, 200_000);
    let baseline = gpu.memory();
    let desc = texture_desc(
        (64, 64, 1),
        1,
        1,
        wgpu::TextureDimension::D2,
        wgpu::TextureFormat::Rgba8Unorm,
    );
    for frame in 0..600u32 {
        gpu.begin_frame();
        // An area's worth of resources, created, drawn from, and unloaded within the frame.
        let pixels = gpu.create_buffer(&buffer_desc(64 * 64 * 4));
        let texture = gpu.create_texture(&desc);
        gpu.queue()
            .write_buffer(&pixels.buffer, 0, &frame.to_le_bytes().repeat(64 * 64));
        let mut encoder = gpu
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        slow.record(&mut encoder);
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: &pixels.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(64 * 4),
                    rows_per_image: None,
                },
            },
            texture.texture.as_image_copy(),
            desc.size,
        );
        gpu.release_buffer(pixels);
        gpu.release_texture(texture);
        gpu.submit_frame([encoder.finish()]);
        // At most the frames in flight hold resources back.
        assert!(gpu.pending_releases() <= 2 * (FRAMES_IN_FLIGHT + 1));
    }
    assert_eq!(gpu.max_in_flight(), FRAMES_IN_FLIGHT);
    gpu.wait_idle();
    assert_eq!(gpu.pending_releases(), 0);
    assert_eq!(gpu.memory(), baseline);
    assert_no_gpu_errors(&gpu);
}

#[test]
#[ignore = "device: GPU"]
fn device_loss_hook_reports_a_lost_device() {
    let mut gpu = gpu();
    gpu.simulate_device_loss();
    gpu.begin_frame();
    assert!(matches!(gpu.failure(), Some(GpuFailure::DeviceLost(_))));
}
