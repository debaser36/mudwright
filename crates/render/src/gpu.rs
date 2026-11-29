//! The GPU device and the lifetime of render's GPU resources (ENG-REN, Graphics API, GPU
//! resource lifetime and hot reload, Failures).
//!
//! [`Gpu`] owns the wgpu device on its Vulkan backend (ADR-0016). Every buffer and texture
//! render creates goes through it, so its memory count covers them all (ENG-REN-018). A
//! released resource waits until every frame in flight when it was released has finished on
//! the GPU, and only then is destroyed and leaves the count (ENG-REN-061). Up to
//! [`FRAMES_IN_FLIGHT`] frames are in flight (ENG-ARCH, Frame budget).
//!
//! wgpu types stay inside this crate: the GPU-facing methods are crate-private.

use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

pub(crate) use pipelines::Device;
pub use pipelines::PipelineCacheState;

mod pipelines;

/// The most frames the GPU works on at once while the CPU prepares the next.
pub const FRAMES_IN_FLIGHT: usize = 2;

/// How render creates its GPU device.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GpuOptions {
    /// Turns on wgpu's and Vulkan's validation; for development builds and tests.
    pub validation: bool,
    /// Test hook: adapter selection fails as if no Vulkan device were present.
    pub fail_adapter: bool,
    /// The directory of the pipeline cache file, in the cache directory (ADR-0016); `None`
    /// runs without a pipeline cache.
    pub pipeline_cache: Option<PathBuf>,
}

/// Why render has no GPU device: a fatal environment error (ENG-REN, Failures).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GpuError {
    /// No Vulkan adapter was found.
    NoAdapter(String),
    /// The adapter lacks render's minimum features or limits, or refused a device.
    NoDevice {
        /// The adapter's name.
        adapter: String,
        /// What the driver reported.
        reason: String,
    },
}

impl fmt::Display for GpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoAdapter(reason) => write!(f, "no Vulkan GPU found: {reason}"),
            Self::NoDevice { adapter, reason } => write!(
                f,
                "the GPU \"{adapter}\" lacks the Vulkan features this game needs: {reason}"
            ),
        }
    }
}

impl std::error::Error for GpuError {}

/// A GPU failure that ends drawing (ENG-REN, Failures: the device-lost row).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GpuFailure {
    /// The device was lost.
    DeviceLost(String),
    /// A GPU allocation failed.
    OutOfMemory(String),
}

impl fmt::Display for GpuFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DeviceLost(reason) => write!(f, "the GPU device was lost: {reason}"),
            Self::OutOfMemory(reason) => write!(f, "the GPU ran out of memory: {reason}"),
        }
    }
}

/// Render's memory count of its GPU resources, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GpuMemory {
    /// Buffers alive or waiting for their frames to finish.
    pub buffers: u64,
    /// Textures alive or waiting for their frames to finish.
    pub textures: u64,
}

impl GpuMemory {
    /// Buffers and textures together.
    pub fn total(&self) -> u64 {
        self.buffers + self.textures
    }
}

/// A buffer render created, with the bytes it counts.
#[derive(Debug)]
pub(crate) struct GpuBuffer {
    pub(crate) buffer: wgpu::Buffer,
    bytes: u64,
}

/// A texture render created, with the bytes it counts.
#[derive(Debug)]
pub(crate) struct GpuTexture {
    pub(crate) texture: wgpu::Texture,
    bytes: u64,
}

impl GpuTexture {
    /// The bytes it counts.
    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }
}

/// A resource released while frames that may use it are in flight.
#[derive(Debug)]
enum Released {
    Buffer(GpuBuffer),
    Texture(GpuTexture),
    /// An output texture, which the present thread may still hold: dropped, not destroyed, so
    /// wgpu frees it once the present thread lets go of it too.
    Output(GpuTexture),
}

/// State that wgpu's callbacks write from whichever thread runs them.
#[derive(Debug, Default)]
struct Shared {
    /// One more than the number of the last frame the GPU finished; 0 before any.
    finished: AtomicU64,
    failure: Mutex<Option<GpuFailure>>,
    /// Held around every main-thread submission and around configuring or dropping a surface,
    /// whose wgpu call waits for the device to be idle: Vulkan needs that wait synchronized
    /// with every use of the queue, and wgpu doesn't do it.
    pub(crate) queue_lock: Arc<Mutex<()>>,
    validation_errors: AtomicU64,
    /// Set when render drops the device, which isn't a loss.
    closing: AtomicBool,
}

impl Shared {
    fn fail(&self, failure: GpuFailure) {
        log::error!("{failure}");
        let mut slot = self.failure.lock().unwrap_or_else(PoisonError::into_inner);
        slot.get_or_insert(failure);
    }
}

/// Render's GPU device, its memory count, and its frames in flight.
pub struct Gpu {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: Device,
    queue: wgpu::Queue,
    adapter_name: String,
    shared: Arc<Shared>,
    memory: GpuMemory,
    /// The number of the frame being recorded.
    frame: u64,
    /// Submitted frames that may not have finished, oldest first.
    in_flight: VecDeque<(u64, wgpu::SubmissionIndex)>,
    released: VecDeque<(u64, Released)>,
    max_in_flight: usize,
    /// Test hook: the next fallible texture allocation fails (ENG-REN-042).
    fail_next_texture: bool,
    /// Whether the device has timestamp queries, for per-pass GPU times.
    timestamps: bool,
}

impl fmt::Debug for Gpu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Gpu")
            .field("adapter", &self.adapter_name)
            .field("memory", &self.memory)
            .field("frame", &self.frame)
            .finish_non_exhaustive()
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        self.shared.closing.store(true, Ordering::Release);
    }
}

/// Render's minimum limits: wgpu's defaults, with room for the terrain's three binding arrays
/// of layer textures (ADR-0036), all of which the reference GPU (ENG-GOAL, a GTX 1650)
/// exceeds. Tests request these rather than the device's, so they fail here wherever the
/// reference card would.
pub(crate) fn minimum_limits() -> wgpu::Limits {
    wgpu::Limits {
        max_binding_array_elements_per_shader_stage: crate::terrain::LAYER_BINDINGS,
        ..wgpu::Limits::default()
    }
}

/// Render's minimum features: block-compressed textures (ENG-REN, Asset kinds), and texture
/// binding arrays indexed per pixel, which terrain shading reads its layers through
/// (ADR-0036); the reference GPU has all of them.
pub(crate) fn minimum_features() -> wgpu::Features {
    wgpu::Features::TEXTURE_COMPRESSION_BC
        | wgpu::Features::TEXTURE_BINDING_ARRAY
        | wgpu::Features::SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING
}

/// The features per-pass GPU times need: timestamps between passes (ENG-REN, GPU budget), and
/// inside them for terrain's shares (ENG-TER, Budget). Vulkan has all three or none.
fn timestamp_features() -> wgpu::Features {
    wgpu::Features::TIMESTAMP_QUERY
        | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS
        | wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES
}

impl Gpu {
    /// Creates the device on the Vulkan backend, with render's minimum features and limits.
    pub fn new(options: GpuOptions) -> Result<Self, GpuError> {
        if options.fail_adapter {
            return Err(GpuError::NoAdapter(
                "adapter selection failed (test hook)".into(),
            ));
        }
        let mut flags = wgpu::InstanceFlags::empty();
        if options.validation {
            flags |= wgpu::InstanceFlags::VALIDATION | wgpu::InstanceFlags::DEBUG;
        }
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::VULKAN;
        desc.flags = flags;
        let instance = wgpu::Instance::new(desc);
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            apply_limit_buckets: false,
        }))
        .map_err(|e| GpuError::NoAdapter(e.to_string()))?;
        let info = adapter.get_info();
        let adapter_name = info.name.clone();
        // The pipeline cache isn't required: without it, Boot compiles every pipeline.
        let cache = adapter.features() & wgpu::Features::PIPELINE_CACHE;
        // Nor are timestamps: without them, the per-pass GPU times stay zero.
        let timestamps = adapter.features().contains(timestamp_features());
        if !timestamps {
            log::info!("{adapter_name} has no timestamp queries: per-pass GPU times stay zero");
        }
        let optional = cache
            | if timestamps {
                timestamp_features()
            } else {
                wgpu::Features::empty()
            };
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("render"),
            required_features: minimum_features() | optional,
            required_limits: minimum_limits(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        }))
        .map_err(|e| GpuError::NoDevice {
            adapter: adapter_name.clone(),
            reason: e.to_string(),
        })?;
        log::info!("GPU: {adapter_name} (Vulkan)");

        let shared = Arc::new(Shared::default());
        let lost = Arc::clone(&shared);
        device.set_device_lost_callback(move |reason, message| {
            if !lost.closing.load(Ordering::Acquire) {
                lost.fail(GpuFailure::DeviceLost(format!("{reason:?}: {message}")));
            }
        });
        let errors = Arc::clone(&shared);
        device.on_uncaptured_error(Arc::new(move |error| match error {
            wgpu::Error::OutOfMemory { source } => {
                errors.fail(GpuFailure::OutOfMemory(source.to_string()));
            }
            wgpu::Error::Validation { description, .. } => {
                errors.validation_errors.fetch_add(1, Ordering::Relaxed);
                log::error!("GPU validation: {description}");
            }
            wgpu::Error::Internal { description, .. } => {
                errors.fail(GpuFailure::DeviceLost(description));
            }
        }));

        Ok(Self {
            instance,
            adapter,
            device: Device::new(device, &info, options.pipeline_cache.as_deref()),
            queue,
            adapter_name,
            shared,
            memory: GpuMemory::default(),
            frame: 0,
            in_flight: VecDeque::new(),
            released: VecDeque::new(),
            max_in_flight: 0,
            fail_next_texture: false,
            timestamps,
        })
    }

    /// The GPU's name as the driver reports it.
    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    /// The memory of every buffer and texture render created and hasn't destroyed yet.
    pub fn memory(&self) -> GpuMemory {
        self.memory
    }

    /// The failure that ended drawing, once one happened.
    pub fn failure(&self) -> Option<GpuFailure> {
        self.shared
            .failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// wgpu validation errors so far; Vulkan's validation layers report theirs to the log.
    pub fn validation_errors(&self) -> u64 {
        self.shared.validation_errors.load(Ordering::Relaxed)
    }

    /// The number of the frame being recorded, counting from 0.
    pub fn frame(&self) -> u64 {
        self.frame
    }

    /// The most frames in flight at once: submitted and not yet seen finished.
    pub fn max_in_flight(&self) -> usize {
        self.max_in_flight
    }

    /// Resources released and not yet destroyed.
    pub fn pending_releases(&self) -> usize {
        self.released.len()
    }

    /// The pipelines render has created so far: at Boot, and for each reloaded shader
    /// (ENG-REN-030).
    pub fn pipelines_created(&self) -> u64 {
        self.device.pipelines_created()
    }

    /// The time spent so far creating pipelines and compiling their shaders; read at the end
    /// of Boot, it is Boot's pipeline creation time (ENG-REN-031).
    pub fn pipeline_time(&self) -> Duration {
        self.device.pipeline_time()
    }

    /// What became of the pipeline cache file when the device was created.
    pub fn pipeline_cache(&self) -> PipelineCacheState {
        self.device.cache_state()
    }

    /// Writes the pipeline cache to its file, for the next launch's Boot; call once Boot has
    /// created every pipeline. False, with a warning logged, if there is no cache or writing
    /// failed.
    pub fn save_pipeline_cache(&self) -> bool {
        self.device.save_cache()
    }

    /// Test hook for ENG-REN-034 and ENG-REN-069: loses the device.
    pub fn simulate_device_loss(&self) {
        self.device.destroy();
    }

    /// Test hook for ENG-REN-042: the next allocation for a texture detail part fails as if
    /// the GPU were out of memory.
    pub fn fail_next_texture_allocation(&mut self) {
        self.fail_next_texture = true;
    }

    /// Starts recording a frame: waits until fewer than [`FRAMES_IN_FLIGHT`] frames are in
    /// flight, then destroys the resources whose frames have all finished.
    pub fn begin_frame(&mut self) {
        // Runs the callbacks of finished submissions; a lost device is reported through
        // `failure`, so the result adds nothing.
        let _ = self.device.poll(wgpu::PollType::Poll);
        self.retire();
        while self.in_flight.len() >= FRAMES_IN_FLIGHT {
            let Some((_, index)) = self.in_flight.front().cloned() else {
                break;
            };
            if let Err(e) = self.device.poll(wgpu::PollType::Wait {
                submission_index: Some(index),
                timeout: None,
            }) {
                self.shared.fail(GpuFailure::DeviceLost(e.to_string()));
                // The device can't finish anything any more; nothing it held is read again.
                self.in_flight.clear();
                break;
            }
            self.retire();
        }
        self.destroy_finished();
    }

    /// Waits until the GPU has finished every frame, then destroys every released resource.
    pub fn wait_idle(&mut self) {
        if let Err(e) = self.device.poll(wgpu::PollType::wait_indefinitely()) {
            self.shared.fail(GpuFailure::DeviceLost(e.to_string()));
        }
        self.in_flight.clear();
        self.shared.finished.fetch_max(self.frame, Ordering::AcqRel);
        self.destroy_finished();
    }

    /// Drops the in-flight entries of frames the GPU has finished.
    fn retire(&mut self) {
        let finished = self.shared.finished.load(Ordering::Acquire);
        while self.in_flight.front().is_some_and(|(f, _)| *f < finished) {
            self.in_flight.pop_front();
        }
    }

    /// Destroys the released resources whose frame and every frame before it has finished.
    fn destroy_finished(&mut self) {
        let finished = self.shared.finished.load(Ordering::Acquire);
        while self.released.front().is_some_and(|(f, _)| *f < finished) {
            let Some((_, resource)) = self.released.pop_front() else {
                break;
            };
            match resource {
                Released::Buffer(b) => {
                    b.buffer.destroy();
                    self.memory.buffers -= b.bytes;
                }
                Released::Texture(t) => {
                    t.texture.destroy();
                    self.memory.textures -= t.bytes;
                }
                Released::Output(t) => self.memory.textures -= t.bytes,
            }
        }
    }
}

impl Gpu {
    /// Submits the frame's command buffers and moves on to the next frame.
    pub(crate) fn submit_frame(&mut self, commands: impl IntoIterator<Item = wgpu::CommandBuffer>) {
        let index = self.submit(commands);
        let frame = self.frame;
        let shared = Arc::clone(&self.shared);
        self.queue.on_submitted_work_done(move || {
            shared.finished.fetch_max(frame + 1, Ordering::AcqRel);
        });
        self.in_flight.push_back((frame, index));
        self.max_in_flight = self.max_in_flight.max(self.in_flight.len());
        self.frame += 1;
    }

    /// Submits command buffers outside a frame's own submission.
    pub(crate) fn submit(
        &self,
        commands: impl IntoIterator<Item = wgpu::CommandBuffer>,
    ) -> wgpu::SubmissionIndex {
        let _queue = self.queue_lock();
        self.queue.submit(commands)
    }

    /// Holds the queue against surface configuration on the present thread.
    pub(crate) fn queue_lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.shared
            .queue_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The lock [`Self::queue_lock`] takes, for the present thread.
    pub(crate) fn shared_queue_lock(&self) -> Arc<Mutex<()>> {
        Arc::clone(&self.shared.queue_lock)
    }

    /// The device, for recording commands and creating views, samplers, and pipelines.
    pub(crate) fn device(&self) -> &Device {
        &self.device
    }

    /// Whether the device has timestamp queries.
    pub(crate) fn has_timestamps(&self) -> bool {
        self.timestamps
    }

    /// The queue, for writing buffers and textures.
    pub(crate) fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Creates a buffer and counts its memory.
    pub(crate) fn create_buffer(&mut self, desc: &wgpu::BufferDescriptor<'_>) -> GpuBuffer {
        let buffer = self.device.create_buffer(desc);
        self.memory.buffers += desc.size;
        GpuBuffer {
            buffer,
            bytes: desc.size,
        }
    }

    /// Creates a texture and counts its memory.
    pub(crate) fn create_texture(&mut self, desc: &wgpu::TextureDescriptor<'_>) -> GpuTexture {
        let texture = self.device.create_texture(desc);
        let bytes = texture_bytes(desc);
        self.memory.textures += bytes;
        GpuTexture { texture, bytes }
    }

    /// Creates a texture whose failed allocation isn't a GPU failure, for a texture detail
    /// part (ENG-REN, Failures): `None` when the GPU is out of memory, and nothing is counted.
    pub(crate) fn try_create_texture(
        &mut self,
        desc: &wgpu::TextureDescriptor<'_>,
    ) -> Option<GpuTexture> {
        if std::mem::take(&mut self.fail_next_texture) {
            return None;
        }
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let texture = self.device.create_texture(desc);
        if block_on(scope.pop()).is_some() {
            texture.destroy();
            return None;
        }
        let bytes = texture_bytes(desc);
        self.memory.textures += bytes;
        Some(GpuTexture { texture, bytes })
    }

    /// The bytes of the released textures not yet destroyed.
    pub(crate) fn released_texture_bytes(&self) -> u64 {
        self.released
            .iter()
            .map(|(_, r)| match r {
                Released::Texture(t) | Released::Output(t) => t.bytes,
                Released::Buffer(_) => 0,
            })
            .sum()
    }

    /// Releases a buffer: it is destroyed once the frame being recorded has finished.
    pub(crate) fn release_buffer(&mut self, buffer: GpuBuffer) {
        self.released
            .push_back((self.frame, Released::Buffer(buffer)));
    }

    /// Releases a texture: it is destroyed once the frame being recorded has finished.
    pub(crate) fn release_texture(&mut self, texture: GpuTexture) {
        self.released
            .push_back((self.frame, Released::Texture(texture)));
    }

    /// Releases an output texture: it stops counting once the frame being recorded has
    /// finished, and is freed once the present thread no longer holds it either.
    pub(crate) fn release_output_texture(&mut self, texture: GpuTexture) {
        self.released
            .push_back((self.frame, Released::Output(texture)));
    }

    /// The instance and adapter, for creating and configuring a surface.
    pub(crate) fn instance_and_adapter(&self) -> (&wgpu::Instance, &wgpu::Adapter) {
        (&self.instance, &self.adapter)
    }
}

/// The bytes a texture occupies: every mip level of every layer and sample, at its format's
/// block size. Depth and stencil formats without a copy size count their aspects' sizes,
/// a 24-bit depth as 4 bytes.
pub(crate) fn texture_bytes(desc: &wgpu::TextureDescriptor<'_>) -> u64 {
    let format = desc.format;
    let block = format.block_copy_size(None).unwrap_or_else(|| {
        let depth = format
            .block_copy_size(Some(wgpu::TextureAspect::DepthOnly))
            .unwrap_or(if format.has_depth_aspect() { 4 } else { 0 });
        let stencil = format
            .block_copy_size(Some(wgpu::TextureAspect::StencilOnly))
            .unwrap_or(0);
        depth + stencil
    });
    let (bw, bh) = format.block_dimensions();
    let layers = match desc.dimension {
        wgpu::TextureDimension::D3 => 1,
        _ => desc.size.depth_or_array_layers,
    };
    (0..desc.mip_level_count)
        .map(|level| {
            let size = desc.size.mip_level_size(level, desc.dimension);
            let blocks_x = u64::from(size.width.div_ceil(bw));
            let blocks_y = u64::from(size.height.div_ceil(bh));
            let depth = match desc.dimension {
                wgpu::TextureDimension::D3 => u64::from(size.depth_or_array_layers),
                _ => 1,
            };
            blocks_x * blocks_y * depth * u64::from(block)
        })
        .sum::<u64>()
        * u64::from(layers)
        * u64::from(desc.sample_count)
}

/// Runs a future that wgpu's native backends resolve at once or on the calling thread.
pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(out) = future.as_mut().poll(&mut cx) {
            return out;
        }
        std::thread::yield_now();
    }
}

#[cfg(test)]
mod tests;
