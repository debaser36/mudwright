//! Save thumbnails (ENG-REN, Presentation): the world layer requests a thumbnail when it
//! serializes a save, and the next frame drawn with the world copies its finished 3D image,
//! after post-processing and before the 2D pass, crops it to its centered 16:9 part, downscales
//! it on the GPU, and reads it back without waiting. The save's write job waits for the image,
//! at most until [`THUMBNAIL_TIMEOUT`] after the request, and encodes it as PNG.
//!
//! A frame that draws no 3D image, because it is skipped or drawn without the world, ends the
//! requests it finds pending without an image.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::gpu::{Gpu, GpuTexture};
use crate::passes::{OUTPUT_FORMAT, fullscreen_pass, fullscreen_pipeline};

/// A thumbnail's size in pixels.
pub const THUMBNAIL_SIZE: (u32, u32) = (320, 180);
/// How long after its request a thumbnail's readback may complete; a later one is dropped.
pub const THUMBNAIL_TIMEOUT: Duration = Duration::from_millis(100);
/// The format tag a save's listing stores with a thumbnail's bytes.
pub const THUMBNAIL_FORMAT: &str = "png";

const SHADER: &str = concat!(
    include_str!("shaders/fullscreen.wgsl"),
    include_str!("shaders/thumbnail.wgsl")
);
/// Bytes per row of the readback: 320 RGBA pixels, already a multiple of 256.
const ROW: u32 = THUMBNAIL_SIZE.0 * 4;

/// What became of one request.
enum State {
    Pending,
    /// The RGBA pixels, which a waiter sees from `available_at`.
    Ready {
        rgba: Arc<[u8]>,
        available_at: Instant,
    },
    Dropped,
}

struct Slot {
    state: Mutex<State>,
    changed: Condvar,
    requested_at: Instant,
    /// Past it, the readback is dropped.
    deadline: Instant,
}

impl Slot {
    fn set(&self, state: State) {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = state;
        self.changed.notify_all();
    }
}

struct Shared {
    pending: Vec<Arc<Slot>>,
    /// Test hook: the delay from a request until its readback counts as complete.
    delay: Duration,
    /// [`THUMBNAIL_TIMEOUT`], lengthened by device tests on the slow simulated GPU.
    timeout: Duration,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            pending: Vec::new(),
            delay: Duration::ZERO,
            timeout: THUMBNAIL_TIMEOUT,
        }
    }
}

/// The requests for save thumbnails, shared between the world layer, which requests them, and
/// render's [`crate::Passes`], which serves them; clones share one queue.
#[derive(Clone, Default)]
pub struct ThumbnailRequests {
    shared: Arc<Mutex<Shared>>,
}

impl std::fmt::Debug for ThumbnailRequests {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThumbnailRequests").finish_non_exhaustive()
    }
}

impl ThumbnailRequests {
    /// Requests a thumbnail of the next frame drawn.
    pub fn request(&self) -> ThumbnailTicket {
        let mut shared = self.lock();
        let now = Instant::now();
        let slot = Arc::new(Slot {
            state: Mutex::new(State::Pending),
            changed: Condvar::new(),
            requested_at: now,
            deadline: now + shared.timeout,
        });
        shared.pending.push(slot.clone());
        ThumbnailTicket { slot }
    }

    /// Test hook for ENG-REN-081: a readback completes no earlier than `delay` after its
    /// request.
    pub fn delay_readback(&self, delay: Duration) {
        self.lock().delay = delay;
    }

    /// Test hook: serves the pending requests with `rgba`, 320 × 180 RGBA pixels, as a drawn
    /// frame's readback would, for tests without a GPU.
    pub fn serve_without_gpu(&self, rgba: &[u8]) {
        let (slots, delay) = self.take();
        complete(&slots, delay, Some(Arc::from(rgba)));
    }

    /// Test hook: device tests on the slow simulated GPU check behavior, not timing.
    #[cfg(test)]
    pub(crate) fn set_timeout(&self, timeout: Duration) {
        self.lock().timeout = timeout;
    }

    /// Requests waiting for a frame.
    pub fn pending(&self) -> usize {
        self.lock().pending.len()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn take(&self) -> (Vec<Arc<Slot>>, Duration) {
        let mut shared = self.lock();
        (std::mem::take(&mut shared.pending), shared.delay)
    }

    /// Ends the pending requests without an image: the frame draws no 3D image.
    pub(crate) fn drop_pending(&self) {
        complete(&self.take().0, Duration::ZERO, None);
    }
}

/// Ends `slots`: with `rgba`, available from now or `delay` after each request, whichever is
/// later; without it, dropped.
fn complete(slots: &[Arc<Slot>], delay: Duration, rgba: Option<Arc<[u8]>>) {
    let now = Instant::now();
    for slot in slots {
        slot.set(match &rgba {
            Some(rgba) => State::Ready {
                rgba: rgba.clone(),
                available_at: now.max(slot.requested_at + delay),
            },
            None => State::Dropped,
        });
    }
}

/// One requested thumbnail; the save's write job waits for it.
pub struct ThumbnailTicket {
    slot: Arc<Slot>,
}

impl std::fmt::Debug for ThumbnailTicket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThumbnailTicket").finish_non_exhaustive()
    }
}

impl ThumbnailTicket {
    /// Whether the readback has completed, with or without an image.
    pub fn is_done(&self) -> bool {
        let now = Instant::now();
        match &*self
            .slot
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
        {
            State::Pending => false,
            State::Ready { available_at, .. } => *available_at <= now,
            State::Dropped => true,
        }
    }

    /// The thumbnail's 320 × 180 RGBA pixels, waiting at most until [`THUMBNAIL_TIMEOUT`] after
    /// the request; `None` if the frame drew no 3D image or the readback came later.
    pub fn wait(self) -> Option<Arc<[u8]>> {
        let deadline = self.slot.deadline;
        let mut state = self
            .slot
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        loop {
            let now = Instant::now();
            let wake = match &*state {
                State::Dropped => return None,
                State::Ready { available_at, .. } if *available_at > deadline => return None,
                State::Ready { rgba, available_at } if *available_at <= now => {
                    return Some(rgba.clone());
                }
                State::Ready { available_at, .. } => *available_at,
                State::Pending if now >= deadline => return None,
                State::Pending => deadline,
            };
            state = self
                .slot
                .changed
                .wait_timeout(state, wake.saturating_duration_since(now))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// [`Self::wait`], encoded as an 8-bit RGB PNG; for the save's write job.
    pub fn wait_png(self) -> Option<Vec<u8>> {
        let rgba = self.wait()?;
        encode_png(&rgba)
    }
}

/// Encodes 320 × 180 RGBA pixels as an 8-bit RGB PNG.
fn encode_png(rgba: &[u8]) -> Option<Vec<u8>> {
    let rgb: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, THUMBNAIL_SIZE.0, THUMBNAIL_SIZE.1);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let result = encoder
        .write_header()
        .and_then(|mut w| w.write_image_data(&rgb).and_then(|()| w.finish()));
    match result {
        Ok(()) => Some(out),
        Err(e) => {
            log::warn!("the save's thumbnail couldn't be encoded: {e}");
            None
        }
    }
}

/// The thumbnail's pipeline and target, created at Boot.
pub(crate) struct ThumbnailPass {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    target: GpuTexture,
    requests: ThumbnailRequests,
}

impl ThumbnailPass {
    pub(crate) fn new(gpu: &mut Gpu) -> Self {
        let target = gpu.create_texture(&wgpu::TextureDescriptor {
            label: Some("thumbnail"),
            size: wgpu::Extent3d {
                width: THUMBNAIL_SIZE.0,
                height: THUMBNAIL_SIZE.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: OUTPUT_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let device = gpu.device();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("thumbnail"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let pipeline = fullscreen_pipeline(
            device,
            "thumbnail",
            SHADER,
            "thumbnail",
            &layout,
            OUTPUT_FORMAT,
        );
        Self {
            layout,
            pipeline,
            target,
            requests: ThumbnailRequests::default(),
        }
    }

    pub(crate) fn requests(&self) -> &ThumbnailRequests {
        &self.requests
    }

    /// Records the capture of `image`, the finished 3D image, if requests are pending, and
    /// returns the readback to start once the frame is submitted.
    pub(crate) fn record(
        &self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        image: &wgpu::Texture,
    ) -> Option<Readback> {
        let (slots, delay) = self.requests.take();
        if slots.is_empty() {
            return None;
        }
        let device = gpu.device();
        let view = image.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("thumbnail"),
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });
        fullscreen_pass(
            encoder,
            "thumbnail",
            &self.target,
            &self.pipeline,
            &bind_group,
        );
        // Host-visible memory for one readback, freed when it is dropped: not VRAM.
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("thumbnail readback"),
            size: u64::from(ROW * THUMBNAIL_SIZE.1),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            self.target.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(ROW),
                    rows_per_image: None,
                },
            },
            self.target.texture.size(),
        );
        Some(Readback {
            buffer,
            slots,
            delay,
        })
    }
}

/// A recorded capture whose readback starts once its frame is submitted.
pub(crate) struct Readback {
    buffer: wgpu::Buffer,
    slots: Vec<Arc<Slot>>,
    delay: Duration,
}

impl Readback {
    /// Maps the buffer without waiting: the callback runs in a later frame's
    /// [`Gpu::begin_frame`] and serves the requests.
    pub(crate) fn start(self) {
        let Self {
            buffer,
            slots,
            delay,
        } = self;
        let mapped = buffer.clone();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let rgba = result.ok().and_then(|()| {
                    let view = mapped.slice(..).get_mapped_range().ok()?;
                    let rgba: Arc<[u8]> = Arc::from(&view[..]);
                    drop(view);
                    mapped.unmap();
                    Some(rgba)
                });
                complete(&slots, delay, rgba);
            });
    }
}

#[cfg(test)]
mod tests;
