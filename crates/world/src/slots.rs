//! Save files and slots (ENG-SAVE, Save files and slots): where each save goes, the save
//! list, and deletion.

use std::collections::BTreeSet;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};

use mudwright_platform::{ReplaceStep, replace_file};

use crate::savefile::{BuildInfo, Listing, SaveFile, SaveKind, encode_save, read_listing};

/// The default number of autosaves per playthrough.
pub const DEFAULT_AUTOSAVES: usize = 3;

/// Where a save request goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Slot {
    /// The playthrough's quicksave.
    Quick,
    /// The autosave rotation.
    Auto,
    /// A new manual save.
    NewManual,
    /// An existing manual save the player chose, by file name.
    Manual(String),
}

/// A playthrough's ID.
pub type Playthrough = [u8; 16];

/// A new playthrough's ID: 128 random bits from the OS, not from the simulation's random
/// state.
pub fn new_playthrough() -> Playthrough {
    let mut out = [0u8; 16];
    for (i, half) in out.chunks_mut(8).enumerate() {
        // Each RandomState is keyed from the OS's random source.
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_usize(i);
        half.copy_from_slice(&h.finish().to_le_bytes());
    }
    out
}

fn hex(p: &Playthrough) -> String {
    p.iter().map(|b| format!("{b:02x}")).collect()
}

/// One entry of the save list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveEntry {
    /// The file.
    pub path: PathBuf,
    /// Its listing, or why it can't be read or loaded.
    pub listing: Result<Listing, String>,
}

/// The engine's set of save files, under `saves/` in the user data directory.
#[derive(Debug, Clone)]
pub struct SaveStore {
    root: PathBuf,
    build: BuildInfo,
    autosaves: usize,
}

impl SaveStore {
    /// The store of a user data directory.
    ///
    /// # Panics
    ///
    /// For an autosave count below 1, which is a bug.
    pub fn new(user_data: &Path, build: BuildInfo, autosaves: usize) -> Self {
        assert!(
            autosaves >= 1,
            "the autosave count is {autosaves}; it must be at least 1"
        );
        Self {
            root: user_data.join("saves"),
            build,
            autosaves,
        }
    }

    /// Sets the autosave count; the next successful autosave deletes the extra files.
    ///
    /// # Panics
    ///
    /// For a count below 1.
    pub fn set_autosaves(&mut self, n: usize) {
        assert!(n >= 1, "the autosave count is {n}; it must be at least 1");
        self.autosaves = n;
    }

    fn files(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let Ok(dirs) = std::fs::read_dir(&self.root) else {
            return out;
        };
        for d in dirs.flatten() {
            let Ok(files) = std::fs::read_dir(d.path()) else {
                continue;
            };
            for f in files.flatten() {
                out.push(f.path());
            }
        }
        out.sort();
        out
    }

    /// Deletes temporary files a killed process left, as Boot does (ENG-SAVE-020).
    pub fn remove_temporaries(&self) {
        for f in self.files() {
            if f.extension().is_some_and(|e| e == "tmp")
                && let Err(e) = std::fs::remove_file(&f)
            {
                log::warn!("can't remove the temporary save {}: {e}", f.display());
            }
        }
    }

    /// The save list: each file's header and listing, read without its body. A file that
    /// can't be read is listed as invalid with the reason; temporary files are skipped.
    pub fn list(&self) -> Vec<SaveEntry> {
        self.files()
            .into_iter()
            .filter(|f| f.extension().is_none_or(|e| e != "tmp"))
            .map(|path| SaveEntry {
                listing: read_listing(&path, &self.build)
                    .map(|(_, l)| l)
                    .map_err(|e| e.0),
                path,
            })
            .collect()
    }

    /// The saves of one playthrough, with their listings.
    fn playthrough_saves(&self, p: &Playthrough) -> Vec<(PathBuf, Listing)> {
        self.list()
            .into_iter()
            .filter_map(|e| e.listing.ok().map(|l| (e.path, l)))
            .filter(|(_, l)| &l.playthrough == p)
            .collect()
    }

    /// The next sequence number of a playthrough: one above its highest.
    pub fn next_sequence(&self, p: &Playthrough) -> u64 {
        self.playthrough_saves(p)
            .iter()
            .map(|(_, l)| l.sequence)
            .max()
            .map_or(1, |s| s + 1)
    }

    fn dir(&self, p: &Playthrough) -> PathBuf {
        self.root.join(hex(p))
    }

    fn lowest_free(&self, p: &Playthrough, prefix: &str) -> PathBuf {
        let dir = self.dir(p);
        let taken: BTreeSet<String> = std::fs::read_dir(&dir)
            .map(|d| {
                d.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        let n = (1..)
            .find(|n| !taken.contains(&format!("{prefix}-{n}")))
            .unwrap_or(1);
        dir.join(format!("{prefix}-{n}"))
    }

    /// The file a save request goes to, chosen when its write starts: the quicksave, the
    /// next autosave, which replaces the one with the lowest sequence number once the count
    /// is reached, or a manual file.
    pub fn target(&self, p: &Playthrough, slot: &Slot) -> PathBuf {
        match slot {
            Slot::Quick => self.dir(p).join("quick"),
            Slot::NewManual => self.lowest_free(p, "manual"),
            Slot::Manual(name) => self.dir(p).join(name),
            Slot::Auto => {
                let mut autos: Vec<(PathBuf, Listing)> = self
                    .playthrough_saves(p)
                    .into_iter()
                    .filter(|(_, l)| l.kind == SaveKind::Auto)
                    .collect();
                if autos.len() < self.autosaves {
                    self.lowest_free(p, "auto")
                } else {
                    autos.sort_by_key(|(_, l)| l.sequence);
                    autos.remove(0).0
                }
            }
        }
    }

    /// Writes a save to its slot: the sequence number is set, the file is replaced
    /// atomically, and after an autosave the extra autosaves past the count are deleted,
    /// oldest first. Returns the file and any warning the encoding gave.
    pub fn write(
        &self,
        slot: &Slot,
        save: &mut SaveFile,
        observe: &mut dyn FnMut(ReplaceStep),
        fail_after: Option<usize>,
    ) -> Result<(PathBuf, Option<String>), String> {
        let p = save.listing.playthrough;
        save.listing.sequence = self.next_sequence(&p);
        let target = self.target(&p, slot);
        let (bytes, warning) = encode_save(save);
        std::fs::create_dir_all(self.dir(&p))
            .map_err(|e| format!("can't create the save directory: {e}"))?;
        replace_file(&target, &bytes, observe, fail_after)
            .map_err(|e| format!("the save {} failed: {e}", target.display()))?;
        if *slot == Slot::Auto {
            let mut autos: Vec<(PathBuf, Listing)> = self
                .playthrough_saves(&p)
                .into_iter()
                .filter(|(_, l)| l.kind == SaveKind::Auto)
                .collect();
            autos.sort_by_key(|(_, l)| l.sequence);
            while autos.len() > self.autosaves {
                let (path, _) = autos.remove(0);
                let _ = std::fs::remove_file(path);
            }
        }
        Ok((target, warning))
    }

    /// Deletes a save through the engine: its file goes, and so does its list entry.
    pub fn delete(&self, path: &Path) -> std::io::Result<()> {
        std::fs::remove_file(path)
    }
}

#[cfg(test)]
mod tests;
