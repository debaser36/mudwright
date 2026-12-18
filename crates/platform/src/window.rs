//! The SDL back end: SDL's lifetime, the one window, and step 1's event pump (ENG-PLAT,
//! Windowing and input library; Window and display; OS events). This module and its
//! children, and the audio output, hold the engine's SDL `unsafe` code; no SDL type leaves
//! them.

use std::ffi::{CStr, CString, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use mudwright_core::math::Vec2;
use sdl3_sys::everything as sdl;

use crate::device::{DeviceEvent, DeviceId, DeviceType, Keycode, MouseButton, Scancode};
use crate::error::PlatformError;
use crate::mapper::InputMapper;

/// The size of the window on a first start, before it is shrunk to fit its display.
pub const FIRST_START_SIZE: (u32, u32) = (1280, 720);
/// The smallest size of a windowed window.
pub const MIN_SIZE: (u32, u32) = (640, 360);

mod folder;
mod gamepads;
mod modes;

pub use folder::open_folder;
pub use gamepads::{FaceLabel, GamepadInfo, GamepadType};
pub use modes::{Rect, WindowMode, WindowSettings, fit};

static RUNNING: AtomicBool = AtomicBool::new(false);

/// What the window is created with.
#[derive(Debug, Clone, Default)]
pub struct WindowConfig {
    /// The game's name in the active language.
    pub title: String,
    /// Forces SDL's video driver, such as `x11` or `wayland`; normally unset.
    pub video_driver: Option<String>,
    /// Test hook: window creation fails (ENG-PLAT-046).
    pub fail_window_creation: bool,
    /// The saved window settings, or `None` on a first start (ENG-PLAT-048, ENG-PLAT-064).
    pub restore: Option<WindowSettings>,
    /// Gamepad mapping files in SDL's format, each replacing the mappings of earlier ones
    /// for a device: the game's file, then the player's (ENG-PLAT-049).
    pub mapping_files: Vec<std::path::PathBuf>,
    /// Test hook: the gamepad and joystick subsystem fails to initialize (ENG-PLAT-065).
    pub fail_gamepad_subsystem: bool,
}

/// The display server the window runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayServer {
    Wayland,
    X11,
    Windows,
    /// Another SDL video driver, such as the offscreen one.
    Other,
}

/// The window's native handles, for creating a GPU surface without SDL (ADR-0005). They stay
/// valid until the [`Platform`] is dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeHandles {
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
    /// No handles the engine knows.
    None,
}

/// Pointer input for the UI toolkit, in physical pixels (ENG-PLAT, Bindings).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PointerEvent {
    /// The cursor moved.
    Moved(Vec2),
    /// A button went down or up at a position.
    Button {
        button: MouseButton,
        down: bool,
        position: Vec2,
    },
    /// Wheel motion in steps.
    Wheel(Vec2),
}

/// An engine event from step 1's event pump.
#[derive(Debug, Clone, PartialEq)]
pub enum PlatformEvent {
    /// The window's close button or the OS shortcut, such as Alt+F4.
    CloseRequested,
    /// An OS quit request: SIGTERM or SIGINT, or logoff or shutdown on Windows.
    QuitRequested,
    /// The window's size in physical pixels changed; never 0×0.
    Resized { width: u32, height: u32 },
    /// The window moved to another display.
    DisplayChanged,
    /// The display's scale factor changed.
    ScaleChanged(f32),
    /// The window gained focus.
    FocusGained,
    /// The window lost focus; held input was released without edges.
    FocusLost,
    /// The window became hidden: minimized or occluded.
    Hidden,
    /// The window is visible again.
    Shown,
    /// The device type the player last used changed.
    LastUsedChanged(DeviceType),
    /// Composed text for the focused text field.
    Text(String),
    /// Pointer input for the UI toolkit.
    Pointer(PointerEvent),
    /// Raw device input, for the readers ENG-PLAT, Bindings, lists.
    Device(DeviceEvent),
    /// A gamepad was connected, or was connected before start (reported in the first frame).
    GamepadConnected(GamepadInfo),
    /// A gamepad was disconnected; its held inputs were released without edges.
    GamepadDisconnected(DeviceId),
}

/// SDL, initialized, with the engine's one window. Only the main thread uses it: it is
/// neither `Send` nor `Sync`.
#[derive(Debug)]
pub struct Platform {
    window: *mut sdl::SDL_Window,
    mode: WindowMode,
    /// The last windowed rectangle, restored when leaving borderless fullscreen.
    windowed: Rect,
    driver: DisplayServer,
    driver_name: String,
    hidden: bool,
    focused: bool,
    size: (u32, u32),
    captured: bool,
    pads: Vec<gamepads::OpenPad>,
    joysticks: Vec<gamepads::OpenJoystick>,
    rumble: crate::rumble::Rumble,
    rumble_log: Vec<crate::rumble::RumbleCall>,
}

/// The message of SDL's last error.
pub(crate) fn sdl_error() -> String {
    let ptr = sdl::SDL_GetError();
    if ptr.is_null() {
        return String::new();
    }
    // SAFETY: SDL_GetError returns a valid NUL-terminated string owned by SDL.
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

fn cstring(text: &str) -> CString {
    CString::new(text.replace('\0', " ")).unwrap_or_default()
}

/// Shows an error in SDL's native message box, which needs no initialized SDL. Returns
/// whether it could be shown; with no display server, it can't.
pub fn show_error_box(title: &str, message: &str) -> bool {
    let (title, message) = (cstring(title), cstring(message));
    // SAFETY: both strings are valid and NUL-terminated for the call; a null window means
    // the box has no parent.
    unsafe {
        sdl::SDL_ShowSimpleMessageBox(
            sdl::SDL_MESSAGEBOX_ERROR,
            title.as_ptr(),
            message.as_ptr(),
            std::ptr::null_mut(),
        )
    }
}

/// Sleeps until `deadline` with SDL's precise sleep, which sleeps coarsely and then spins.
pub fn sleep_until(deadline: Instant) {
    let now = Instant::now();
    if deadline > now {
        let ns = u64::try_from((deadline - now).as_nanos()).unwrap_or(u64::MAX);
        // SAFETY: SDL_DelayPrecise only sleeps; it needs no initialized SDL.
        unsafe { sdl::SDL_DelayPrecise(ns) };
    }
}

pub(crate) fn set_hint(name: *const std::ffi::c_char, value: &str) {
    let value = cstring(value);
    // SAFETY: `name` is one of SDL's static hint names and `value` lives for the call;
    // SDL copies it.
    unsafe { sdl::SDL_SetHint(name, value.as_ptr()) };
}

impl Platform {
    /// Initializes SDL and opens the window (ENG-PLAT, Startup order). A failure to
    /// initialize SDL, reach a display server, or create the window is a fatal environment
    /// error. Gamepad and joystick subsystems that fail are logged, and the game runs with
    /// keyboard and mouse only. Only one may exist at a time; a second is a bug and panics.
    pub fn init(config: &WindowConfig) -> Result<Self, PlatformError> {
        assert!(
            !RUNNING.swap(true, Ordering::SeqCst),
            "the platform is already initialized"
        );
        match Self::init_inner(config) {
            Ok(p) => Ok(p),
            Err(e) => {
                // SAFETY: SDL_Quit is safe to call at any point, also after a failed init.
                unsafe { sdl::SDL_Quit() };
                RUNNING.store(false, Ordering::SeqCst);
                Err(e)
            }
        }
    }

    fn init_inner(config: &WindowConfig) -> Result<Self, PlatformError> {
        if let Some(driver) = &config.video_driver {
            set_hint(sdl::SDL_HINT_VIDEO_DRIVER, driver);
        }
        // A close button gives a close request, never a quit; gamepads drive nothing while
        // the window is unfocused (ENG-PLAT, OS events).
        set_hint(sdl::SDL_HINT_QUIT_ON_LAST_WINDOW_CLOSE, "0");
        set_hint(sdl::SDL_HINT_JOYSTICK_ALLOW_BACKGROUND_EVENTS, "0");

        // SAFETY: SDL_Init is called from the main thread before any other SDL use.
        if !unsafe { sdl::SDL_Init(sdl::SDL_INIT_EVENTS) } {
            return Err(PlatformError::SdlInit { cause: sdl_error() });
        }
        // SAFETY: as above; SDL tries Wayland, then X11, on Linux.
        if !unsafe { sdl::SDL_InitSubSystem(sdl::SDL_INIT_VIDEO) } {
            return Err(PlatformError::NoDisplay { cause: sdl_error() });
        }
        // SAFETY: as above.
        let pads_ok = !config.fail_gamepad_subsystem
            && unsafe { sdl::SDL_InitSubSystem(sdl::SDL_INIT_GAMEPAD | sdl::SDL_INIT_JOYSTICK) };
        if pads_ok {
            for file in &config.mapping_files {
                gamepads::add_mapping_file(file);
            }
        } else {
            let cause = if config.fail_gamepad_subsystem {
                "initialization failed (test hook)".to_owned()
            } else {
                sdl_error()
            };
            log::error!("gamepads and joysticks are unavailable, keyboard and mouse only: {cause}");
        }

        // SAFETY: video is initialized; the returned string is static in SDL.
        let driver_ptr = unsafe { sdl::SDL_GetCurrentVideoDriver() };
        let driver_name = if driver_ptr.is_null() {
            String::new()
        } else {
            // SAFETY: a non-null driver name is a valid NUL-terminated static string.
            unsafe { CStr::from_ptr(driver_ptr) }
                .to_string_lossy()
                .into_owned()
        };
        let driver = match driver_name.as_str() {
            "wayland" => DisplayServer::Wayland,
            "x11" => DisplayServer::X11,
            "windows" => DisplayServer::Windows,
            _ => DisplayServer::Other,
        };
        if cfg!(target_os = "linux")
            && driver != DisplayServer::Wayland
            && let Some(socket) = std::env::var_os("WAYLAND_DISPLAY").filter(|s| !s.is_empty())
            && config.video_driver.is_none()
        {
            log::warn!(
                "the Wayland connection to `{}` failed; trying X11",
                socket.to_string_lossy()
            );
        }
        log::info!("display server: {driver_name}");

        let (window, windowed) = Self::create_window(config)?;
        let mut platform = Self {
            window,
            mode: WindowMode::Windowed,
            windowed,
            driver,
            driver_name,
            hidden: false,
            focused: true,
            size: (0, 0),
            captured: false,
            pads: Vec::new(),
            joysticks: Vec::new(),
            rumble: crate::rumble::Rumble::new(),
            rumble_log: Vec::new(),
        };
        if config.restore.as_ref().map(|r| r.mode) == Some(WindowMode::BorderlessFullscreen) {
            platform.set_mode(WindowMode::BorderlessFullscreen);
        }
        platform.size = platform.size_in_pixels();
        platform.hidden = platform.window_hidden();
        Ok(platform)
    }

    fn create_window(config: &WindowConfig) -> Result<(*mut sdl::SDL_Window, Rect), PlatformError> {
        if config.fail_window_creation {
            return Err(PlatformError::Window {
                cause: "window creation failed (test hook)".to_owned(),
            });
        }
        let restore = config.restore.as_ref();
        let display = modes::target_display(restore.and_then(|r| r.display.as_deref()));
        let (w, h) = restore.map_or(FIRST_START_SIZE, |r| r.size);
        let (w, h) = (w.max(MIN_SIZE.0) as i32, h.max(MIN_SIZE.1) as i32);
        let bounds = modes::usable_bounds(display);
        // Centered on the display, unless a saved position is restored.
        let (x, y) = match (restore.and_then(|r| r.position), bounds) {
            (Some(p), _) => p,
            (None, Some(b)) => (b.x + (b.w - w) / 2, b.y + (b.h - h) / 2),
            (None, None) => (0, 0),
        };
        let rect = match bounds {
            Some(b) => modes::fit(Rect { x, y, w, h }, b),
            None => Rect { x, y, w, h },
        };
        let title = cstring(&config.title);
        // SAFETY: the properties are created, filled with valid names and values, used by
        // SDL_CreateWindowWithProperties, which copies them, and destroyed.
        let window = unsafe {
            let props = sdl::SDL_CreateProperties();
            let number = |name, value: i32| sdl::SDL_SetNumberProperty(props, name, value.into());
            let boolean = |name, value| sdl::SDL_SetBooleanProperty(props, name, value);
            sdl::SDL_SetStringProperty(
                props,
                sdl::SDL_PROP_WINDOW_CREATE_TITLE_STRING,
                title.as_ptr(),
            );
            number(sdl::SDL_PROP_WINDOW_CREATE_WIDTH_NUMBER, rect.w);
            number(sdl::SDL_PROP_WINDOW_CREATE_HEIGHT_NUMBER, rect.h);
            number(sdl::SDL_PROP_WINDOW_CREATE_X_NUMBER, rect.x);
            number(sdl::SDL_PROP_WINDOW_CREATE_Y_NUMBER, rect.y);
            boolean(sdl::SDL_PROP_WINDOW_CREATE_RESIZABLE_BOOLEAN, true);
            boolean(sdl::SDL_PROP_WINDOW_CREATE_HIGH_PIXEL_DENSITY_BOOLEAN, true);
            // Render creates its own Vulkan surface from the native handles (ADR-0005), so SDL
            // attaches no graphics context of its own to the window.
            boolean(
                sdl::SDL_PROP_WINDOW_CREATE_EXTERNAL_GRAPHICS_CONTEXT_BOOLEAN,
                true,
            );
            let window = sdl::SDL_CreateWindowWithProperties(props);
            sdl::SDL_DestroyProperties(props);
            window
        };
        if window.is_null() {
            return Err(PlatformError::Window { cause: sdl_error() });
        }
        // SAFETY: `window` is a valid window.
        unsafe {
            sdl::SDL_SetWindowMinimumSize(window, MIN_SIZE.0 as i32, MIN_SIZE.1 as i32);
            sdl::SDL_SyncWindow(window);
        }
        Ok((window, rect))
    }

    /// The display server in use.
    pub fn display_server(&self) -> DisplayServer {
        self.driver
    }

    /// SDL's name for the video driver in use, as the log names it.
    pub fn video_driver(&self) -> &str {
        &self.driver_name
    }

    /// The window's size in physical pixels.
    pub fn size_in_pixels(&self) -> (u32, u32) {
        let (mut w, mut h) = (0, 0);
        // SAFETY: the window is valid and the out pointers point to locals.
        unsafe { sdl::SDL_GetWindowSizeInPixels(self.window, &mut w, &mut h) };
        (w.max(0) as u32, h.max(0) as u32)
    }

    /// The window's size in SDL's window coordinates, which are physical pixels on
    /// Windows and X11.
    pub fn window_size(&self) -> (u32, u32) {
        let (mut w, mut h) = (0, 0);
        // SAFETY: the window is valid and the out pointers point to locals.
        unsafe { sdl::SDL_GetWindowSize(self.window, &mut w, &mut h) };
        (w.max(0) as u32, h.max(0) as u32)
    }

    /// The window's position in SDL's window coordinates; Wayland reports none.
    pub fn window_position(&self) -> (i32, i32) {
        let (mut x, mut y) = (0, 0);
        // SAFETY: the window is valid and the out pointers point to locals.
        unsafe { sdl::SDL_GetWindowPosition(self.window, &mut x, &mut y) };
        (x, y)
    }

    /// The smallest size a windowed window can be resized to.
    pub fn minimum_size(&self) -> (u32, u32) {
        let (mut w, mut h) = (0, 0);
        // SAFETY: the window is valid and the out pointers point to locals.
        unsafe { sdl::SDL_GetWindowMinimumSize(self.window, &mut w, &mut h) };
        (w.max(0) as u32, h.max(0) as u32)
    }

    /// The window's title.
    pub fn title(&self) -> String {
        // SAFETY: the window is valid; the title is a NUL-terminated string owned by SDL.
        let ptr = unsafe { sdl::SDL_GetWindowTitle(self.window) };
        if ptr.is_null() {
            return String::new();
        }
        // SAFETY: as above.
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }

    /// The display's scale factor, including fractional factors on Wayland; on X11, from
    /// `Xft.dpi` divided by 96.
    pub fn scale_factor(&self) -> f32 {
        // SAFETY: the window is valid.
        let scale = unsafe { sdl::SDL_GetWindowDisplayScale(self.window) };
        if scale > 0.0 { scale } else { 1.0 }
    }

    /// Whether the window counts as hidden: minimized or occluded (ENG-PLAT, Background
    /// throttling).
    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    /// Whether the window has focus.
    pub fn is_focused(&self) -> bool {
        self.focused
    }

    fn window_hidden(&self) -> bool {
        // SAFETY: the window is valid.
        let flags = unsafe { sdl::SDL_GetWindowFlags(self.window) };
        let hidden = sdl::SDL_WINDOW_MINIMIZED | sdl::SDL_WINDOW_OCCLUDED | sdl::SDL_WINDOW_HIDDEN;
        (flags & hidden) != sdl::SDL_WindowFlags(0) || self.size_in_pixels().0 == 0
    }

    /// The window's native handles.
    pub fn native_handles(&self) -> NativeHandles {
        // SAFETY: the window is valid; the property names are SDL's static strings, and
        // a missing property gives the default.
        unsafe {
            let props = sdl::SDL_GetWindowProperties(self.window);
            let pointer = |name| sdl::SDL_GetPointerProperty(props, name, std::ptr::null_mut());
            match self.driver {
                DisplayServer::Wayland => NativeHandles::Wayland {
                    display: pointer(sdl::SDL_PROP_WINDOW_WAYLAND_DISPLAY_POINTER),
                    surface: pointer(sdl::SDL_PROP_WINDOW_WAYLAND_SURFACE_POINTER),
                },
                DisplayServer::X11 => NativeHandles::Xlib {
                    display: pointer(sdl::SDL_PROP_WINDOW_X11_DISPLAY_POINTER),
                    window: sdl::SDL_GetNumberProperty(
                        props,
                        sdl::SDL_PROP_WINDOW_X11_WINDOW_NUMBER,
                        0,
                    ) as u64,
                },
                DisplayServer::Windows => NativeHandles::Win32 {
                    hwnd: pointer(sdl::SDL_PROP_WINDOW_WIN32_HWND_POINTER),
                    hinstance: pointer(sdl::SDL_PROP_WINDOW_WIN32_INSTANCE_POINTER),
                },
                DisplayServer::Other => NativeHandles::None,
            }
        }
    }

    /// Turns mouse capture on or off: the cursor hidden and locked to the window, and raw
    /// relative motion (ENG-PLAT-052). Capture can't be taken while unfocused.
    pub fn set_capture(&mut self, mapper: &mut InputMapper, captured: bool) {
        let captured = captured && self.focused;
        // SAFETY: the window is valid.
        unsafe {
            sdl::SDL_SetWindowRelativeMouseMode(self.window, captured);
            if captured {
                sdl::SDL_HideCursor();
            } else {
                sdl::SDL_ShowCursor();
            }
        }
        self.captured = captured;
        mapper.set_captured(captured);
    }

    /// Whether mouse capture is on.
    pub fn is_captured(&self) -> bool {
        self.captured
    }

    /// The active keyboard layout: the label of every key that has one.
    pub fn keyboard_layout(&self) -> std::collections::HashMap<Scancode, Keycode> {
        let mut layout = std::collections::HashMap::new();
        for code in 0..sdl::SDL_SCANCODE_COUNT.0 {
            // SAFETY: SDL_GetKeyFromScancode reads only the keymap of the initialized
            // video subsystem.
            let key = unsafe {
                sdl::SDL_GetKeyFromScancode(sdl::SDL_Scancode(code), sdl::SDL_KMOD_NONE, false)
            };
            if key.0 != 0 {
                layout.insert(Scancode(code as u16), Keycode(key.0));
            }
        }
        layout
    }

    /// Queues a key event for the window, as the OS would send it, for the next [`poll`]:
    /// a test hook that drives a running game through SDL's event queue.
    ///
    /// [`poll`]: Self::poll
    pub fn push_key(&self, scancode: Scancode, down: bool) {
        let code = sdl::SDL_Scancode(i32::from(scancode.0));
        let mut event = sdl::SDL_Event::default();
        // SAFETY: the window is valid, and SDL_GetKeyFromScancode reads only the keymap of
        // the initialized video subsystem.
        let (window, key) = unsafe {
            (
                sdl::SDL_GetWindowID(self.window),
                sdl::SDL_GetKeyFromScancode(code, sdl::SDL_KMOD_NONE, false),
            )
        };
        event.key = sdl::SDL_KeyboardEvent {
            r#type: if down {
                sdl::SDL_EVENT_KEY_DOWN
            } else {
                sdl::SDL_EVENT_KEY_UP
            },
            windowID: window,
            scancode: code,
            key,
            down,
            ..Default::default()
        };
        // SAFETY: `event` is a fully initialized SDL_Event; SDL copies it.
        if !unsafe { sdl::SDL_PushEvent(&mut event) } {
            log::warn!("a queued key event was dropped: {}", sdl_error());
        }
    }

    /// The pixel density: physical pixels per window coordinate.
    fn density(&self) -> f32 {
        // SAFETY: the window is valid.
        let d = unsafe { sdl::SDL_GetWindowPixelDensity(self.window) };
        if d > 0.0 { d } else { 1.0 }
    }

    /// Reads every pending OS event (step 1), feeds device input to `mapper`, and returns
    /// the engine events.
    pub fn poll(&mut self, mapper: &mut InputMapper) -> Vec<PlatformEvent> {
        let mut out = Vec::new();
        let mut events = Vec::new();
        let mut event = sdl::SDL_Event::default();
        // SAFETY: `event` is a valid out pointer; SDL_PollEvent runs on the main thread.
        while unsafe { sdl::SDL_PollEvent(&mut event) } {
            events.push(event);
        }
        // SDL releases a removed device's held buttons and centers its axes just before
        // reporting the removal; those inputs end without edges instead (ENG-PLAT, Input
        // devices), so they are dropped.
        let removed: Vec<u32> = events
            .iter()
            .filter_map(|e| {
                // SAFETY: every SDL_Event starts with its type, and device events start
                // with their joystick ID.
                unsafe {
                    let ty = sdl::SDL_EventType(e.r#type);
                    (ty == sdl::SDL_EVENT_GAMEPAD_REMOVED || ty == sdl::SDL_EVENT_JOYSTICK_REMOVED)
                        .then_some(e.jdevice.which.0)
                }
            })
            .collect();
        for e in &events {
            if !removed.is_empty() && device_input_of(e).is_some_and(|id| removed.contains(&id)) {
                continue;
            }
            self.translate(e, mapper, &mut out);
        }
        let hidden = self.window_hidden();
        if hidden != self.hidden {
            self.hidden = hidden;
            out.push(if hidden {
                PlatformEvent::Hidden
            } else {
                PlatformEvent::Shown
            });
        }
        if let Some(t) = mapper.take_last_used_change() {
            out.push(PlatformEvent::LastUsedChanged(t));
        }
        out
    }

    fn device(&self, mapper: &mut InputMapper, out: &mut Vec<PlatformEvent>, e: DeviceEvent) {
        mapper.handle(&e);
        out.push(PlatformEvent::Device(e));
    }

    fn translate(
        &mut self,
        event: &sdl::SDL_Event,
        mapper: &mut InputMapper,
        out: &mut Vec<PlatformEvent>,
    ) {
        // SAFETY: every SDL_Event starts with its type, and each arm reads only the union
        // member that type names.
        unsafe {
            let ty = sdl::SDL_EventType(event.r#type);
            match ty {
                sdl::SDL_EVENT_QUIT | sdl::SDL_EVENT_TERMINATING => {
                    out.push(PlatformEvent::QuitRequested);
                }
                sdl::SDL_EVENT_WINDOW_CLOSE_REQUESTED => out.push(PlatformEvent::CloseRequested),
                sdl::SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED => {
                    let (w, h) = (event.window.data1, event.window.data2);
                    if w > 0 && h > 0 && (w as u32, h as u32) != self.size {
                        self.size = (w as u32, h as u32);
                        out.push(PlatformEvent::Resized {
                            width: w as u32,
                            height: h as u32,
                        });
                    }
                }
                sdl::SDL_EVENT_WINDOW_DISPLAY_CHANGED => out.push(PlatformEvent::DisplayChanged),
                sdl::SDL_EVENT_DISPLAY_REMOVED => self.display_removed(),
                sdl::SDL_EVENT_WINDOW_DISPLAY_SCALE_CHANGED => {
                    out.push(PlatformEvent::ScaleChanged(self.scale_factor()));
                }
                sdl::SDL_EVENT_WINDOW_FOCUS_GAINED => {
                    self.focused = true;
                    let mut held = self.held_now();
                    held.extend(self.held_devices());
                    mapper.focus_gained(&held);
                    out.push(PlatformEvent::FocusGained);
                }
                sdl::SDL_EVENT_WINDOW_FOCUS_LOST => {
                    self.focused = false;
                    sdl::SDL_SetWindowRelativeMouseMode(self.window, false);
                    sdl::SDL_ShowCursor();
                    self.captured = false;
                    self.rumble.stop_all(Instant::now());
                    self.apply_rumble();
                    mapper.focus_lost();
                    out.push(PlatformEvent::FocusLost);
                }
                sdl::SDL_EVENT_KEYMAP_CHANGED => mapper.set_layout(self.keyboard_layout()),
                sdl::SDL_EVENT_GAMEPAD_ADDED => {
                    self.gamepad_added(event.gdevice.which, mapper, out)
                }
                sdl::SDL_EVENT_GAMEPAD_REMOVED => {
                    self.gamepad_removed(event.gdevice.which, mapper, out);
                }
                sdl::SDL_EVENT_GAMEPAD_AXIS_MOTION => {
                    let a = event.gaxis;
                    if let Some(e) = self.gamepad_axis(a.which, a.axis, a.value) {
                        self.device(mapper, out, e);
                    }
                }
                sdl::SDL_EVENT_GAMEPAD_BUTTON_DOWN | sdl::SDL_EVENT_GAMEPAD_BUTTON_UP => {
                    let b = event.gbutton;
                    if let Some(e) = self.gamepad_button(b.which, b.button, b.down) {
                        self.device(mapper, out, e);
                    }
                }
                sdl::SDL_EVENT_JOYSTICK_ADDED => {
                    self.joystick_added(event.jdevice.which, mapper, out)
                }
                sdl::SDL_EVENT_JOYSTICK_REMOVED => {
                    self.joystick_removed(event.jdevice.which, mapper, out);
                }
                sdl::SDL_EVENT_JOYSTICK_AXIS_MOTION
                    if self.is_generic_joystick(event.jaxis.which) =>
                {
                    let a = event.jaxis;
                    let e = DeviceEvent::JoystickAxis {
                        joystick: DeviceId(a.which.0),
                        index: a.axis,
                        value: (f32::from(a.value) / 32767.0).clamp(-1.0, 1.0),
                    };
                    self.device(mapper, out, e);
                }
                sdl::SDL_EVENT_JOYSTICK_BUTTON_DOWN | sdl::SDL_EVENT_JOYSTICK_BUTTON_UP
                    if self.is_generic_joystick(event.jbutton.which) =>
                {
                    let b = event.jbutton;
                    let e = DeviceEvent::JoystickButton {
                        joystick: DeviceId(b.which.0),
                        index: b.button,
                        down: b.down,
                    };
                    self.device(mapper, out, e);
                }
                sdl::SDL_EVENT_JOYSTICK_HAT_MOTION
                    if self.is_generic_joystick(event.jhat.which) =>
                {
                    let h = event.jhat;
                    let e = DeviceEvent::JoystickHat {
                        joystick: DeviceId(h.which.0),
                        index: h.hat,
                        directions: gamepads::hat_directions(h.value),
                    };
                    self.device(mapper, out, e);
                }
                sdl::SDL_EVENT_KEY_DOWN | sdl::SDL_EVENT_KEY_UP => {
                    let k = event.key;
                    let e = DeviceEvent::Key {
                        scancode: Scancode(k.scancode.0 as u16),
                        keycode: Keycode(k.key.0),
                        down: k.down,
                        repeat: k.repeat,
                    };
                    self.device(mapper, out, e);
                }
                sdl::SDL_EVENT_TEXT_INPUT => {
                    if !event.text.text.is_null() {
                        let text = CStr::from_ptr(event.text.text)
                            .to_string_lossy()
                            .into_owned();
                        out.push(PlatformEvent::Text(text));
                    }
                }
                sdl::SDL_EVENT_MOUSE_MOTION => {
                    let m = event.motion;
                    let d = self.density();
                    out.push(PlatformEvent::Pointer(PointerEvent::Moved(Vec2::new(
                        m.x * d,
                        m.y * d,
                    ))));
                    let e = DeviceEvent::MouseMotion {
                        mouse: DeviceId(m.which.0),
                        delta: Vec2::new(m.xrel, -m.yrel),
                    };
                    self.device(mapper, out, e);
                }
                sdl::SDL_EVENT_MOUSE_BUTTON_DOWN | sdl::SDL_EVENT_MOUSE_BUTTON_UP => {
                    let b = event.button;
                    let Some(button) = mouse_button(b.button) else {
                        return;
                    };
                    let d = self.density();
                    out.push(PlatformEvent::Pointer(PointerEvent::Button {
                        button,
                        down: b.down,
                        position: Vec2::new(b.x * d, b.y * d),
                    }));
                    self.device(
                        mapper,
                        out,
                        DeviceEvent::MouseButton {
                            button,
                            down: b.down,
                        },
                    );
                }
                sdl::SDL_EVENT_MOUSE_WHEEL => {
                    let w = event.wheel;
                    let flip = if w.direction == sdl::SDL_MOUSEWHEEL_FLIPPED {
                        -1.0
                    } else {
                        1.0
                    };
                    let delta = Vec2::new(w.x, w.y) * flip;
                    out.push(PlatformEvent::Pointer(PointerEvent::Wheel(delta)));
                    self.device(mapper, out, DeviceEvent::Wheel { delta });
                }
                _ => {}
            }
        }
    }

    /// The keys and mouse buttons held now, as events, for reading held state fresh when
    /// focus returns.
    fn held_now(&self) -> Vec<DeviceEvent> {
        let mut held = Vec::new();
        let mut count = 0;
        // SAFETY: SDL_GetKeyboardState returns an array of `count` booleans owned by SDL,
        // valid until the next event pump; it is read at once.
        unsafe {
            let state = sdl::SDL_GetKeyboardState(&mut count);
            if !state.is_null() {
                let keys = std::slice::from_raw_parts(state, count.max(0) as usize);
                for (code, &down) in keys.iter().enumerate() {
                    if down {
                        let key = sdl::SDL_GetKeyFromScancode(
                            sdl::SDL_Scancode(code as i32),
                            sdl::SDL_KMOD_NONE,
                            false,
                        );
                        held.push(DeviceEvent::Key {
                            scancode: Scancode(code as u16),
                            keycode: Keycode(key.0),
                            down: true,
                            repeat: false,
                        });
                    }
                }
            }
            let buttons = sdl::SDL_GetMouseState(std::ptr::null_mut(), std::ptr::null_mut());
            for (index, button) in [
                (1u32, MouseButton::Left),
                (2, MouseButton::Middle),
                (3, MouseButton::Right),
                (4, MouseButton::X1),
                (5, MouseButton::X2),
            ] {
                if buttons.0 & (1 << (index - 1)) != 0 {
                    held.push(DeviceEvent::MouseButton { button, down: true });
                }
            }
        }
        held
    }
}

/// The joystick ID of a gamepad or joystick input event.
fn device_input_of(e: &sdl::SDL_Event) -> Option<u32> {
    // SAFETY: every SDL_Event starts with its type, and each arm reads the member it names.
    unsafe {
        match sdl::SDL_EventType(e.r#type) {
            sdl::SDL_EVENT_GAMEPAD_AXIS_MOTION => Some(e.gaxis.which.0),
            sdl::SDL_EVENT_GAMEPAD_BUTTON_DOWN | sdl::SDL_EVENT_GAMEPAD_BUTTON_UP => {
                Some(e.gbutton.which.0)
            }
            sdl::SDL_EVENT_JOYSTICK_AXIS_MOTION => Some(e.jaxis.which.0),
            sdl::SDL_EVENT_JOYSTICK_BUTTON_DOWN | sdl::SDL_EVENT_JOYSTICK_BUTTON_UP => {
                Some(e.jbutton.which.0)
            }
            sdl::SDL_EVENT_JOYSTICK_HAT_MOTION => Some(e.jhat.which.0),
            _ => None,
        }
    }
}

fn mouse_button(index: u8) -> Option<MouseButton> {
    match index {
        1 => Some(MouseButton::Left),
        2 => Some(MouseButton::Middle),
        3 => Some(MouseButton::Right),
        4 => Some(MouseButton::X1),
        5 => Some(MouseButton::X2),
        _ => None,
    }
}

impl Drop for Platform {
    fn drop(&mut self) {
        self.close_devices();
        // SAFETY: the window is valid and destroyed once, then SDL shuts down.
        unsafe {
            sdl::SDL_DestroyWindow(self.window);
            sdl::SDL_Quit();
        }
        RUNNING.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod gamepad_tests;
#[cfg(test)]
mod tests;
