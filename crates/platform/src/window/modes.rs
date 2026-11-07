//! Window modes, restoring the window, the clipboard, and text input (ENG-PLAT, Window and
//! display; Input devices).

use std::ffi::CStr;

use super::{DisplayServer, Platform, cstring, sdl, sdl_error};
use crate::mapper::InputMapper;

/// A window mode (ENG-PLAT, Window modes).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum WindowMode {
    /// A framed, resizable window.
    #[default]
    Windowed,
    /// A frameless window covering one display at its current resolution.
    BorderlessFullscreen,
}

/// The window settings that are saved and restored on the next start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowSettings {
    /// The mode.
    pub mode: WindowMode,
    /// The display's name, for borderless fullscreen and the windowed position; `None` on
    /// Wayland, which doesn't let applications choose.
    pub display: Option<String>,
    /// The last windowed size in window coordinates.
    pub size: (u32, u32),
    /// The last windowed position; `None` on Wayland.
    pub position: Option<(i32, i32)>,
}

/// A rectangle in window coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    fn from_sdl(r: sdl::SDL_Rect) -> Self {
        Self {
            x: r.x,
            y: r.y,
            w: r.w,
            h: r.h,
        }
    }
}

/// Moves and shrinks a window rectangle so it lies entirely on a display (ENG-PLAT-058).
pub fn fit(window: Rect, display: Rect) -> Rect {
    let w = window.w.min(display.w).max(1);
    let h = window.h.min(display.h).max(1);
    Rect {
        x: window.x.clamp(display.x, display.x + display.w - w),
        y: window.y.clamp(display.y, display.y + display.h - h),
        w,
        h,
    }
}

/// The connected displays, primary first, with names.
pub(super) fn displays() -> Vec<(sdl::SDL_DisplayID, String)> {
    let mut out = Vec::new();
    let mut count = 0;
    // SAFETY: SDL_GetDisplays returns an array of `count` IDs that the caller frees.
    unsafe {
        let ids = sdl::SDL_GetDisplays(&mut count);
        if ids.is_null() {
            return out;
        }
        for &id in std::slice::from_raw_parts(ids, count.max(0) as usize) {
            out.push((id, display_name(id)));
        }
        sdl::SDL_free(ids.cast());
        let primary = sdl::SDL_GetPrimaryDisplay();
        out.sort_by_key(|(id, _)| *id != primary);
    }
    out
}

fn display_name(id: sdl::SDL_DisplayID) -> String {
    // SAFETY: the name is a NUL-terminated string owned by SDL, read at once.
    unsafe {
        let ptr = sdl::SDL_GetDisplayName(id);
        if ptr.is_null() {
            String::new()
        } else {
            CStr::from_ptr(ptr).to_string_lossy().into_owned()
        }
    }
}

/// A display's usable bounds, falling back to its full bounds.
pub(super) fn usable_bounds(id: sdl::SDL_DisplayID) -> Option<Rect> {
    let mut r = sdl::SDL_Rect::default();
    // SAFETY: `r` is a valid out pointer.
    let ok = unsafe { sdl::SDL_GetDisplayUsableBounds(id, &mut r) }
        // SAFETY: as above.
        || unsafe { sdl::SDL_GetDisplayBounds(id, &mut r) };
    (ok && r.w > 0 && r.h > 0).then(|| Rect::from_sdl(r))
}

/// Whether a borderless fullscreen window's display is no longer connected, so it moves
/// to the primary display (ENG-PLAT-042). SDL reports a window whose display vanished as
/// on display 0, or on its old ID.
pub(super) fn fullscreen_display_gone(current: u32, connected: &[u32]) -> bool {
    current == 0 || !connected.contains(&current)
}

/// The display a restored window goes to: the saved one if still connected, otherwise
/// the primary display.
pub(super) fn target_display(saved: Option<&str>) -> sdl::SDL_DisplayID {
    let all = displays();
    saved
        .and_then(|name| all.iter().find(|(_, n)| n == name).map(|(id, _)| *id))
        // SAFETY: video is initialized.
        .unwrap_or_else(|| unsafe { sdl::SDL_GetPrimaryDisplay() })
}

impl Platform {
    /// The window mode.
    pub fn mode(&self) -> WindowMode {
        self.mode
    }

    /// Switches the window mode at run time (ENG-PLAT-005). Borderless fullscreen covers
    /// the display the window is on; windowed restores the last windowed size, and the
    /// position where the display server allows it. If the switch is refused, the window
    /// keeps its mode and a warning is logged.
    pub fn set_mode(&mut self, mode: WindowMode) {
        if mode == self.mode {
            return;
        }
        if mode == WindowMode::BorderlessFullscreen {
            self.windowed = self.current_rect();
        }
        let fullscreen = mode == WindowMode::BorderlessFullscreen;
        // SAFETY: the window is valid; a null mode selects borderless fullscreen at the
        // display's current resolution.
        let ok = unsafe {
            sdl::SDL_SetWindowFullscreenMode(self.window, std::ptr::null())
                && sdl::SDL_SetWindowFullscreen(self.window, fullscreen)
        };
        if !ok {
            log::warn!("switching to {mode:?} was refused: {}", sdl_error());
            return;
        }
        // SAFETY: the window is valid.
        unsafe { sdl::SDL_SyncWindow(self.window) };
        self.mode = mode;
        if !fullscreen {
            let r = self.windowed;
            // SAFETY: the window is valid.
            unsafe {
                sdl::SDL_SetWindowSize(self.window, r.w, r.h);
                if self.driver != DisplayServer::Wayland {
                    sdl::SDL_SetWindowPosition(self.window, r.x, r.y);
                }
                sdl::SDL_SyncWindow(self.window);
            }
        }
    }

    pub(super) fn current_rect(&self) -> Rect {
        let (x, y) = self.window_position();
        let (w, h) = self.window_size();
        Rect {
            x,
            y,
            w: w as i32,
            h: h as i32,
        }
    }

    /// The settings to save for the next start (ENG-PLAT-048).
    pub fn window_settings(&self) -> WindowSettings {
        let windowed = if self.mode == WindowMode::Windowed {
            self.current_rect()
        } else {
            self.windowed
        };
        let wayland = self.driver == DisplayServer::Wayland;
        // SAFETY: the window is valid.
        let display = unsafe { sdl::SDL_GetDisplayForWindow(self.window) };
        WindowSettings {
            mode: self.mode,
            display: (!wayland).then(|| display_name(display)),
            size: (windowed.w.max(0) as u32, windowed.h.max(0) as u32),
            position: (!wayland).then_some((windowed.x, windowed.y)),
        }
    }

    /// The name of the display the window is on.
    pub fn display_name(&self) -> String {
        // SAFETY: the window is valid.
        display_name(unsafe { sdl::SDL_GetDisplayForWindow(self.window) })
    }

    /// Handles a disconnected display: on Windows and X11, a borderless fullscreen window
    /// whose display is gone moves to the primary display and stays fullscreen there
    /// (ENG-PLAT-042).
    pub(super) fn display_removed(&mut self) {
        if self.mode != WindowMode::BorderlessFullscreen || self.driver == DisplayServer::Wayland {
            return;
        }
        // SAFETY: the window is valid.
        let current = unsafe { sdl::SDL_GetDisplayForWindow(self.window) };
        let connected: Vec<u32> = displays().iter().map(|(id, _)| id.0).collect();
        if !fullscreen_display_gone(current.0, &connected) {
            return;
        }
        // SAFETY: video is initialized and the window is valid.
        unsafe {
            let primary = sdl::SDL_GetPrimaryDisplay();
            sdl::SDL_SetWindowFullscreen(self.window, false);
            let centered = sdl::SDL_WINDOWPOS_CENTERED_DISPLAY(primary) as i32;
            sdl::SDL_SetWindowPosition(self.window, centered, centered);
            sdl::SDL_SetWindowFullscreen(self.window, true);
        }
        log::info!("the fullscreen display was disconnected; moved to the primary display");
    }

    /// The clipboard's text, as plain UTF-8.
    pub fn clipboard_text(&self) -> Option<String> {
        // SAFETY: SDL returns a NUL-terminated copy that the caller frees.
        unsafe {
            let ptr = sdl::SDL_GetClipboardText();
            if ptr.is_null() {
                return None;
            }
            let text = CStr::from_ptr(ptr).to_string_lossy().into_owned();
            sdl::SDL_free(ptr.cast());
            Some(text)
        }
    }

    /// Puts plain UTF-8 text on the clipboard; returns whether it worked.
    pub fn set_clipboard_text(&mut self, text: &str) -> bool {
        let text = cstring(text);
        // SAFETY: `text` is valid for the call; SDL copies it.
        unsafe { sdl::SDL_SetClipboardText(text.as_ptr()) }
    }

    /// Turns the text input stream on while a text field has focus, and off otherwise
    /// (ENG-PLAT, Text input).
    pub fn set_text_input(&mut self, mapper: &mut InputMapper, on: bool) {
        // SAFETY: the window is valid.
        unsafe {
            if on {
                sdl::SDL_StartTextInput(self.window);
            } else {
                sdl::SDL_StopTextInput(self.window);
            }
        }
        mapper.set_text_input(on);
    }

    /// Whether SDL's text input is on for the window.
    pub fn text_input_active(&self) -> bool {
        // SAFETY: the window is valid.
        unsafe { sdl::SDL_TextInputActive(self.window) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // req: ENG-PLAT-042
    #[test]
    fn a_fullscreen_window_moves_only_when_its_display_is_gone() {
        assert!(!fullscreen_display_gone(2, &[1, 2]));
        assert!(fullscreen_display_gone(2, &[1]));
        assert!(fullscreen_display_gone(0, &[1]));
    }

    // req: ENG-PLAT-058
    #[test]
    fn a_window_too_large_or_partly_off_screen_is_fitted() {
        let display = Rect {
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
        };
        let r = fit(
            Rect {
                x: 1500,
                y: 0,
                w: 2560,
                h: 1440,
            },
            display,
        );
        assert_eq!(
            r,
            Rect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080
            }
        );
        // On a second display to the right, a window hanging off its left edge moves in.
        let second = Rect {
            x: 1920,
            y: 0,
            w: 1280,
            h: 1024,
        };
        let r = fit(
            Rect {
                x: 1800,
                y: 900,
                w: 800,
                h: 600,
            },
            second,
        );
        assert_eq!((r.x, r.y, r.w, r.h), (1920, 424, 800, 600));
    }
}
