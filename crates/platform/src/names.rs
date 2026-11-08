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

/// The key label SDL names `name`, such as `I` or `Space`.
pub fn keycode_from_name(name: &str) -> Option<Keycode> {
    let name = CString::new(name).ok()?;
    // SAFETY: as above, a lookup that needs no initialized SDL.
    let key = unsafe { sdl::SDL_GetKeyFromName(name.as_ptr()) };
    (key.0 != 0).then_some(Keycode(key.0))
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
        assert_eq!(keycode_from_name("I"), Some(Keycode::from_char('i')));
        assert_eq!(keycode_from_name("Nonsense Key"), None);
    }
}
