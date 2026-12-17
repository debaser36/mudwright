//! Where a content root's sources are read from: a folder, or a directory inside a zip archive
//! read in place (ENG-MOD, What a mod is). Both list and read the same files, so a mod cooks to
//! the same bytes in either form (ENG-MOD-001).

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
#[cfg(debug_assertions)]
use std::time::SystemTime;

use crate::archive::{Archive, MACOS_DIR, MAX_FILE_SIZE};

/// A file's size and modification time, by which hot reload sees a change; no time when the
/// file is gone.
#[cfg(debug_assertions)]
pub(crate) type Stamp = (u64, Option<SystemTime>);

/// The stamp of a file on disk.
#[cfg(debug_assertions)]
pub(crate) fn stamp(path: &Path) -> Stamp {
    std::fs::metadata(path).map_or((0, None), |m| (m.len(), m.modified().ok()))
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
        let mut files = Vec::new();
        match self {
            Self::Folder(root) => {
                let mut stack = vec![root.clone()];
                while let Some(dir) = stack.pop() {
                    let Ok(entries) = std::fs::read_dir(&dir) else {
                        continue;
                    };
                    for entry in entries.flatten() {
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

    /// A file's bytes, by its path relative to the root. A path that leaves the root, and an
    /// archive file over the per-file limit, read as missing.
    pub fn read(&self, file: &Path) -> Option<Vec<u8>> {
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
        match self {
            Self::Folder(root) => std::fs::read(root.join(parts.join("/"))).ok(),
            Self::Archive { archive, prefix } => archive
                .read(&format!("{prefix}{}", parts.join("/")), MAX_FILE_SIZE)
                .ok(),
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
