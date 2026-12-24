//! Where a content root's sources are read from: a folder, or a directory inside a zip archive
//! read in place (ENG-MOD, What a mod is). Both list and read the same files, so a mod cooks to
//! the same bytes in either form (ENG-MOD-001).

use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
#[cfg(debug_assertions)]
use std::time::SystemTime;

use crate::archive::{Archive, MACOS_DIR};

/// The most bytes a source file may hold (ENG-MOD, Untrusted mod content).
pub const MAX_SOURCE_SIZE: u64 = 256 << 20;

/// A file's size and modification time, by which hot reload sees a change; no time when the
/// file is gone.
#[cfg(debug_assertions)]
pub(crate) type Stamp = (u64, Option<SystemTime>);

/// The stamp of a file on disk.
#[cfg(debug_assertions)]
pub(crate) fn stamp(path: &Path) -> Stamp {
    std::fs::metadata(path).map_or((0, None), |m| (m.len(), m.modified().ok()))
}

/// A path relative to a root with `.` and `..` resolved, or `None` if it leaves the root.
fn inside(file: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for c in file.components() {
        match c {
            Component::Normal(p) => parts.push(p.to_str()?),
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(parts.join("/"))
}

/// A content root's sources.
#[derive(Debug, Clone)]
pub enum SourceRoot {
    /// A directory on disk.
    Folder(PathBuf),
    /// The files under `prefix`, which is empty or ends in `/`, of an open archive.
    Archive {
        /// The archive.
        archive: Arc<Archive>,
        /// The directory in the archive that is the root.
        prefix: String,
    },
}

impl SourceRoot {
    /// A folder root.
    pub fn folder(path: &Path) -> Self {
        Self::Folder(path.to_path_buf())
    }

    /// The root of an archive at `prefix`, such as [`Archive::root`] gives.
    pub fn archive(archive: Arc<Archive>, prefix: &str) -> Self {
        Self::Archive {
            archive,
            prefix: prefix.to_owned(),
        }
    }

    /// Every file under the root, relative to it, sorted.
    pub fn files(&self) -> Vec<PathBuf> {
        self.files_until(&|| false)
    }

    /// [`Self::files`], asking `stop` before each file: once it says so, the list is cut short.
    pub fn files_until(&self, stop: &dyn Fn() -> bool) -> Vec<PathBuf> {
        let mut files = Vec::new();
        match self {
            Self::Folder(root) => {
                let mut stack = vec![root.clone()];
                while let Some(dir) = stack.pop() {
                    let Ok(entries) = std::fs::read_dir(&dir) else {
                        continue;
                    };
                    for entry in entries.flatten() {
                        if stop() {
                            return files;
                        }
                        let path = entry.path();
                        if path.is_dir() {
                            stack.push(path);
                        } else if let Ok(rel) = path.strip_prefix(root) {
                            files.push(rel.to_path_buf());
                        }
                    }
                }
            }
            Self::Archive { archive, prefix } => {
                for name in archive.files() {
                    let Some(rel) = name.strip_prefix(prefix.as_str()) else {
                        continue;
                    };
                    if prefix.is_empty() && rel.split('/').next() == Some(MACOS_DIR) {
                        continue;
                    }
                    files.push(rel.split('/').collect());
                }
            }
        }
        files.sort();
        files
    }

    /// A file's bytes, by its path relative to the root, or why it can't be read: it isn't
    /// there, its path leaves the root, or it holds more than [`MAX_SOURCE_SIZE`], which fails
    /// before it is read.
    pub fn read(&self, file: &Path) -> Result<Vec<u8>, String> {
        let path = inside(file).ok_or("the path leaves the content root")?;
        match self {
            Self::Folder(root) => {
                let failed = |e: std::io::Error| format!("can't read the file: {e}");
                let source = std::fs::File::open(root.join(path)).map_err(failed)?;
                let size = source.metadata().map_err(failed)?.len();
                let mut bytes = Vec::new();
                if size <= MAX_SOURCE_SIZE {
                    bytes.reserve(size as usize);
                    // One byte more, so a file that grows meanwhile is over the limit too.
                    let mut source = source.take(MAX_SOURCE_SIZE + 1);
                    source.read_to_end(&mut bytes).map_err(failed)?;
                }
                let size = size.max(bytes.len() as u64);
                if size > MAX_SOURCE_SIZE {
                    return Err(format!(
                        "the file holds {size} bytes, over the limit of {MAX_SOURCE_SIZE}"
                    ));
                }
                Ok(bytes)
            }
            Self::Archive { archive, prefix } => archive
                .read(&format!("{prefix}{path}"), MAX_SOURCE_SIZE)
                .map_err(|e| e.to_string()),
        }
    }

    /// The folder or the archive file.
    pub fn location(&self) -> &Path {
        match self {
            Self::Folder(root) => root,
            Self::Archive { archive, .. } => archive.path(),
        }
    }

    /// A file's stamp, by its path relative to the root: in an archive the archive's own, so a
    /// change to the archive is a change to every file in it (ENG-MOD, What a mod is).
    #[cfg(debug_assertions)]
    pub(crate) fn stamp(&self, file: &Path) -> Stamp {
        match self {
            Self::Folder(root) => stamp(&root.join(file)),
            Self::Archive { archive, prefix } => {
                let name = file.to_string_lossy().replace('\\', "/");
                match archive.contains(&format!("{prefix}{name}")) {
                    true => stamp(archive.path()),
                    false => (0, None),
                }
            }
        }
    }

    /// Reads a changed archive's table again; a folder has none. An archive that can't be
    /// opened stays as it was, and the error says why.
    #[cfg(debug_assertions)]
    pub(crate) fn reopen(&mut self) -> Result<(), String> {
        if let Self::Archive { archive, .. } = self {
            *archive = Arc::new(Archive::open(archive.path()).map_err(|e| e.to_string())?);
        }
        Ok(())
    }
}
