//! Key names as content writes them: SDL's scancode names for positions and SDL's key names
//! for labels (ENG-DATA, Default bindings). Only names leave this module, never SDL types.

use std::ffi::CString;

use sdl3_sys::everything as sdl;

use crate::device::{Keycode, Scancode};

/// The key position SDL names `name`, such as `W` or `Left Shift`.
pub fn scancode_from_name(name: &str) -> Option<Scancode> {
    let name = CString::new(name).ok()?;
    // SAFETY: a lookup in SDL's static name table; it needs no initialized SDL, and `name`
    // is a valid NUL-terminated string for the call.
    let code = unsafe { sdl::SDL_GetScancodeFromName(name.as_ptr()) };
    (code.0 > 0).then_some(Scancode(code.0 as u16))
}

/// SDL's name of a key position, such as `W` or `Left Shift`, for showing a binding.
pub fn scancode_name(scancode: Scancode) -> Option<String> {
    let code = sdl::SDL_Scancode(i32::from(scancode.0));
    // SAFETY: a lookup in SDL's static name table, as above; the returned pointer is null or
    // a NUL-terminated string that stays valid, and it is copied at once.
    let name = unsafe { sdl::SDL_GetScancodeName(code) };
    if name.is_null() {
        return None;
    }
    // SAFETY: checked non-null; SDL returns a valid NUL-terminated string.
    let name = unsafe { std::ffi::CStr::from_ptr(name) }.to_string_lossy();
    (!name.is_empty()).then(|| name.into_owned())
}

/// The key label SDL names `name`, such as `I` or `Space`.
pub fn keycode_from_name(name: &str) -> Option<Keycode> {
    let name = CString::new(name).ok()?;
    // SAFETY: as above, a lookup that needs no initialized SDL.
    let key = unsafe { sdl::SDL_GetKeyFromName(name.as_ptr()) };
    (key.0 != 0).then_some(Keycode(key.0))
}

/// SDL's name of a key label, such as `I` or `Space`, as content writes it.
pub fn keycode_name(keycode: Keycode) -> Option<String> {
    // SAFETY: a lookup that needs no initialized SDL; the returned pointer is null or a
    // NUL-terminated string, copied at once.
    let name = unsafe { sdl::SDL_GetKeyName(sdl::SDL_Keycode(keycode.0)) };
    if name.is_null() {
        return None;
    }
    // SAFETY: checked non-null; SDL returns a valid NUL-terminated string.
    let name = unsafe { std::ffi::CStr::from_ptr(name) }.to_string_lossy();
    (!name.is_empty()).then(|| name.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdl_names_map_to_positions_and_labels() {
        assert_eq!(scancode_from_name("W"), Some(Scancode::W));
        assert_eq!(scancode_from_name("Space"), Some(Scancode::SPACE));
        assert_eq!(scancode_from_name("Left Shift"), Some(Scancode::LEFT_SHIFT));
        assert_eq!(scancode_from_name("No Such Key"), None);
        assert_eq!(
            scancode_name(Scancode::LEFT_SHIFT).as_deref(),
            Some("Left Shift")
        );
        assert_eq!(scancode_name(Scancode::J).as_deref(), Some("J"));
        assert_eq!(scancode_name(Scancode(0)), None);
        assert_eq!(keycode_from_name("I"), Some(Keycode::from_char('i')));
        assert_eq!(keycode_from_name("Nonsense Key"), None);
        let i = keycode_from_name("I").unwrap();
        assert_eq!(keycode_from_name(&keycode_name(i).unwrap()), Some(i));
    }
}
