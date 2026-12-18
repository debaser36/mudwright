//! Opening a folder in the OS's file manager, as the crash notice does (ENG-DIAG-005).

use std::path::Path;

use sdl3_sys::everything as sdl;

use super::{cstring, sdl_error};

/// Opens `dir` in the OS's file manager through SDL, which needs no initialized SDL: the
/// desktop's handler of `file://` URLs on Linux, Explorer on Windows. The error is SDL's.
pub fn open_folder(dir: &Path) -> Result<(), String> {
    let url = cstring(&file_url(dir));
    // SAFETY: the URL is valid and NUL-terminated for the call; SDL copies it.
    if unsafe { sdl::SDL_OpenURL(url.as_ptr()) } {
        Ok(())
    } else {
        Err(sdl_error())
    }
}

/// The `file://` URL of an absolute path: backslashes become slashes, a Windows drive gets a
/// leading slash, a UNC path's server becomes the host, and every byte other than an
/// unreserved character, `/`, `:`, or `@` is percent-encoded as UTF-8.
pub(crate) fn file_url(path: &Path) -> String {
    let text = path.to_string_lossy();
    let text = text.strip_prefix(r"\\?\UNC\").map_or_else(
        || text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned(),
        |unc| format!(r"\\{unc}"),
    );
    let slashed = if cfg!(windows) || text.starts_with(r"\\") || text.contains(":\\") {
        text.replace('\\', "/")
    } else {
        text
    };
    let mut url = String::from("file:");
    if slashed.starts_with("//") {
        // A UNC path: `//server/share/...` keeps its server as the URL's host.
    } else if slashed.starts_with('/') {
        url.push_str("//");
    } else {
        url.push_str("///");
    }
    for byte in slashed.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:@".contains(&byte) {
            url.push(char::from(byte));
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    // req: ENG-DIAG-005
    #[test]
    fn folder_paths_become_file_urls() {
        let url = |p: &str| file_url(Path::new(p));
        assert_eq!(
            url("/home/ana/.local/share/Game/crash-reports"),
            "file:///home/ana/.local/share/Game/crash-reports"
        );
        assert_eq!(url("/tmp/a b/ü#%"), "file:///tmp/a%20b/%C3%BC%23%25");
        assert_eq!(
            url(r"C:\Users\Ana\AppData\Roaming\Game\crash-reports"),
            "file:///C:/Users/Ana/AppData/Roaming/Game/crash-reports"
        );
        assert_eq!(url(r"\\?\C:\Games\x"), "file:///C:/Games/x");
        assert_eq!(url(r"\\server\share\x"), "file://server/share/x");
        assert_eq!(url(r"\\?\UNC\server\share\x"), "file://server/share/x");
    }
}
