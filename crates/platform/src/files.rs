//! Atomic file replacement (ENG-GOAL-013; ENG-SAVE, Capture and write): write a temporary
//! file beside the target, flush it, rename it over the target, and on Linux flush the
//! directory so the rename survives a power loss.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// One step of an atomic replace, reported to an observer for traces and tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplaceStep {
    /// The temporary file is written.
    Written(PathBuf),
    /// The temporary file is flushed to the disk.
    Flushed(PathBuf),
    /// It is renamed over the target.
    Renamed(PathBuf),
    /// The directory is flushed (Linux).
    DirectoryFlushed(PathBuf),
}

/// The temporary file of a target: `<name>.tmp` in the same directory.
pub fn temporary_path(target: &Path) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    target.with_file_name(name)
}

/// Replaces `target` with `bytes` atomically. On failure the temporary file is removed and
/// the previous file stays intact. `fail_after` is a test hook that fails the replace after
/// that many bytes are written.
pub fn replace_file(
    target: &Path,
    bytes: &[u8],
    observe: &mut dyn FnMut(ReplaceStep),
    fail_after: Option<usize>,
) -> io::Result<()> {
    let tmp = temporary_path(target);
    let result = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        match fail_after {
            Some(n) => {
                file.write_all(&bytes[..n.min(bytes.len())])?;
                return Err(io::Error::other("the write failed (test hook)"));
            }
            None => file.write_all(bytes)?,
        }
        observe(ReplaceStep::Written(tmp.clone()));
        file.sync_all()?;
        observe(ReplaceStep::Flushed(tmp.clone()));
        drop(file);
        rename_over(&tmp, target)?;
        observe(ReplaceStep::Renamed(target.to_path_buf()));
        #[cfg(unix)]
        if let Some(dir) = target.parent() {
            std::fs::File::open(dir)?.sync_all()?;
            observe(ReplaceStep::DirectoryFlushed(dir.to_path_buf()));
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(not(windows))]
fn rename_over(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::rename(from, to)
}

#[cfg(windows)]
fn rename_over(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    let wide = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain(Some(0)).collect() };
    let (a, b) = (wide(from), wide(to));
    // SAFETY: both arguments are NUL-terminated UTF-16 paths that live across the call, and
    // MoveFileExW reads them only during it.
    let ok = unsafe {
        MoveFileExW(
            a.as_ptr(),
            b.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
