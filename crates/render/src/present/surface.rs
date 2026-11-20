//! The window surface as the present thread's target (ENG-REN, Presentation).
//!
//! The target is created on the main thread at Boot, with its copy pipeline, and then moved to
//! the present thread, which configures the surface to each frame's size and vsync, acquires an
//! image, copies the frame's output texture into it with a full-screen pass, and presents it.
//! An outdated surface is reconfigured before the next acquire.

use std::ffi::c_void;
use std::fmt;
use std::num::NonZeroIsize;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use wgpu::rwh;

use super::{OUTPUT_TEXTURES, OutputFrame, PresentMode, PresentTarget, Presented, present_mode};
use crate::gpu::{Gpu, block_on};
use crate::passes::fullscreen_pipeline;

const SHADER: &str = concat!(
    include_str!("../shaders/fullscreen.wgsl"),
    include_str!("../shaders/present.wgsl")
);

/// A window's native handles, as the platform crate reports them (ADR-0005).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceHandles {
    /// A Win32 window.
    Win32 {
        hwnd: *mut c_void,
        hinstance: *mut c_void,
    },
    /// An X11 window.
    Xlib { display: *mut c_void, window: u64 },
    /// A Wayland surface.
    Wayland {
        display: *mut c_void,
        surface: *mut c_void,
    },
}

impl SurfaceHandles {
    /// The handles as wgpu takes them; `None` if one is null.
    fn raw(self) -> Option<(rwh::RawDisplayHandle, rwh::RawWindowHandle)> {
        Some(match self {
            Self::Win32 { hwnd, hinstance } => {
                let mut window = rwh::Win32WindowHandle::new(NonZeroIsize::new(hwnd as isize)?);
                window.hinstance = NonZeroIsize::new(hinstance as isize);
                (
                    rwh::WindowsDisplayHandle::new().into(),
                    rwh::RawWindowHandle::Win32(window),
                )
            }
            Self::Xlib { display, window } => {
                if window == 0 {
                    return None;
                }
                (
                    rwh::XlibDisplayHandle::new(Some(NonNull::new(display)?), 0).into(),
                    rwh::XlibWindowHandle::new(window as _).into(),
                )
            }
            Self::Wayland { display, surface } => (
                rwh::WaylandDisplayHandle::new(NonNull::new(display)?).into(),
                rwh::WaylandWindowHandle::new(NonNull::new(surface)?).into(),
            ),
        })
    }
}

/// Why render can't present to a window: a fatal environment error (ENG-REN, Failures).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SurfaceError(String);

impl fmt::Display for SurfaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the GPU can't draw to the game's window: {}", self.0)
    }
}

impl std::error::Error for SurfaceError {}

/// The present thread's target for a window surface.
pub struct SurfaceTarget {
    /// Always `Some` until dropped, which happens under `queue_lock`.
    surface: Option<wgpu::Surface<'static>>,
    queue_lock: Arc<Mutex<()>>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    offered: Vec<PresentMode>,
    /// The surface needs configuring before the next acquire.
    stale: bool,
    /// The last attempt to configure the surface failed.
    failing: bool,
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    /// Each output texture's bind group, made when a frame first shows that texture.
    bound: [Option<(wgpu::Texture, wgpu::BindGroup)>; OUTPUT_TEXTURES],
}

impl fmt::Debug for SurfaceTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SurfaceTarget")
            .field("format", &self.config.format)
            .field("offered", &self.offered)
            .finish_non_exhaustive()
    }
}

impl SurfaceTarget {
    /// Creates a surface for the window behind `handles` on `gpu`'s device, and its copy
    /// pipeline; hand it to [`crate::Presenter::start`].
    ///
    /// # Safety
    ///
    /// The window and display behind `handles` must outlive the target, and so the
    /// [`crate::Presenter`] it is handed to.
    pub unsafe fn new(gpu: &Gpu, handles: SurfaceHandles) -> Result<Self, SurfaceError> {
        let (instance, adapter) = gpu.instance_and_adapter();
        let (display, window) = handles
            .raw()
            .ok_or_else(|| SurfaceError("the window has a null handle".into()))?;
        // SAFETY: the caller keeps the window and display alive for as long as the target,
        // which owns the surface.
        let surface = unsafe {
            instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(display),
                raw_window_handle: window,
            })
        }
        .map_err(|e| SurfaceError(e.to_string()))?;
        let caps = surface.get_capabilities(adapter);
        let format = surface_format(&caps.formats).ok_or_else(|| {
            SurfaceError("the GPU offers no surface format for the window".into())
        })?;
        let offered = caps
            .present_modes
            .iter()
            .filter_map(|&m| match m {
                wgpu::PresentMode::Fifo => Some(PresentMode::Fifo),
                wgpu::PresentMode::Immediate => Some(PresentMode::Immediate),
                wgpu::PresentMode::Mailbox => Some(PresentMode::Mailbox),
                _ => None,
            })
            .collect();
        let device = gpu.device();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("present"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let fragment = if format.is_srgb() {
            "copy_decode"
        } else {
            "copy"
        };
        let pipeline = fullscreen_pipeline(device, "present", SHADER, fragment, &layout, format);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: 1,
            height: 1,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps
                .alpha_modes
                .first()
                .copied()
                .unwrap_or(wgpu::CompositeAlphaMode::Auto),
            view_formats: Vec::new(),
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        Ok(Self {
            surface: Some(surface),
            queue_lock: gpu.shared_queue_lock(),
            device: (**device).clone(),
            queue: gpu.queue().clone(),
            config,
            offered,
            stale: true,
            failing: false,
            layout,
            pipeline,
            bound: Default::default(),
        })
    }

    /// The present modes the surface offers, of those render picks from.
    pub fn offered(&self) -> &[PresentMode] {
        &self.offered
    }

    /// The surface's format.
    pub fn format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    /// Configures the surface for a frame of `size` with `mode`, if it isn't already; false
    /// if configuring failed, which is logged once until it succeeds again.
    fn configure(&mut self, size: (u32, u32), mode: PresentMode) -> bool {
        let mode = match mode {
            PresentMode::Fifo => wgpu::PresentMode::Fifo,
            PresentMode::Immediate => wgpu::PresentMode::Immediate,
            PresentMode::Mailbox => wgpu::PresentMode::Mailbox,
        };
        let current = (
            self.config.width,
            self.config.height,
            self.config.present_mode,
        );
        if !self.stale && current == (size.0, size.1, mode) {
            return true;
        }
        self.config.width = size.0;
        self.config.height = size.1;
        self.config.present_mode = mode;
        let Some(surface) = &self.surface else {
            return false;
        };
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        {
            let _queue = lock(&self.queue_lock);
            surface.configure(&self.device, &self.config);
        }
        match block_on(scope.pop()) {
            None => {
                self.stale = false;
                self.failing = false;
                true
            }
            Some(e) => {
                if !std::mem::replace(&mut self.failing, true) {
                    log::warn!("the window's surface can't be configured: {e}");
                }
                false
            }
        }
    }

    /// The bind group reading output texture `index`, which holds `image` now.
    fn bind_group(&mut self, index: usize, image: &wgpu::Texture) -> Option<wgpu::BindGroup> {
        let slot = self.bound.get_mut(index)?;
        if slot.as_ref().is_none_or(|(t, _)| t != image) {
            let view = image.create_view(&wgpu::TextureViewDescriptor::default());
            let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("present"),
                layout: &self.layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                }],
            });
            *slot = Some((image.clone(), group));
        }
        slot.as_ref().map(|(_, g)| g.clone())
    }
}

impl Drop for SurfaceTarget {
    /// Drops the surface under the queue lock: wgpu waits for the device to be idle first.
    fn drop(&mut self) {
        let _queue = lock(&self.queue_lock);
        self.surface = None;
    }
}

fn lock(m: &Mutex<()>) -> MutexGuard<'_, ()> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl PresentTarget for SurfaceTarget {
    fn present(&mut self, frame: OutputFrame) -> Presented {
        let Some(image) = frame.image else {
            return Presented::TimedOut;
        };
        let Some(group) = self.bind_group(frame.texture, &image) else {
            return Presented::TimedOut;
        };
        let size = image.size();
        if !self.configure(
            (size.width, size.height),
            present_mode(frame.vsync, &self.offered),
        ) {
            return Presented::TimedOut;
        }
        let Some(surface) = &self.surface else {
            return Presented::TimedOut;
        };
        let acquired = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) => t,
            wgpu::CurrentSurfaceTexture::Suboptimal(t) => {
                self.stale = true;
                t
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.stale = true;
                return Presented::Outdated;
            }
            wgpu::CurrentSurfaceTexture::Timeout
            | wgpu::CurrentSurfaceTexture::Occluded
            | wgpu::CurrentSurfaceTexture::Validation => return Presented::TimedOut,
        };
        let view = acquired
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("present"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("present"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([encoder.finish()]);
        self.queue.present(acquired);
        Presented::Shown
    }
}

/// The surface format to present in: an 8-bit format without sRGB encoding where offered, as
/// the output textures hold encoded values; else the first one offered.
fn surface_format(offered: &[wgpu::TextureFormat]) -> Option<wgpu::TextureFormat> {
    [
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureFormat::Rgba8Unorm,
    ]
    .into_iter()
    .find(|f| offered.contains(f))
    .or_else(|| offered.first().copied())
}
