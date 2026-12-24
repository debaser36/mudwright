//! A release build's mod cooker (ENG-DATA, Cooked form; ENG-GOAL-033): mods validated over
//! the game's cooked entries, with the result cached while the game build, the mod list, and
//! the mod sources stay the same.

use std::hash::Hasher as _;
use std::path::Path;

use mudwright_assets::{Package, write_package};
use mudwright_core::{ContentLocation, Position};
use twox_hash::XxHash3_64;

use crate::conflict::Conflict;
use crate::cooked::{Decode, Reader, Writer, cook_entries, encode, read_all};
use crate::logic::LogicRegistry;
use crate::parse::ContentError;
use crate::schema::KindRegistry;
use crate::stack::{Layer, ModStatus, validate_mods_until};
use crate::validate::Checked;

/// The cooked mods' package in the cache directory.
pub const MODS_PACKAGE: &str = "mods.mwpk";
/// The cooked mods' index: the cache key and each mod's status.
pub const MODS_INDEX: &str = "mods.index";
/// The index format version.
const INDEX_FORMAT: u8 = 2;

/// The identity of a game build as data content sees it: the engine version and cooked
/// format, every content kind's schema and cook version, and every query function and
/// effect type signature in registration order. A game update that changes any of them cooks
/// the mods again (ENG-DATA-049). A kind's check function isn't comparable, so changing what
/// it accepts needs a cook version bump, as a changed cooked form does.
pub fn build_id(kinds: &KindRegistry, logic: &LogicRegistry) -> u64 {
    XxHash3_64::oneshot(
        format!(
            "{}|{}|{kinds:?}|{logic:?}",
            env!("CARGO_PKG_VERSION"),
            crate::cooked::FORMAT
        )
        .as_bytes(),
    )
}

/// The cache key of a mod cook: the build, the game's shipped entries, the mod list in load
/// order, and every mod source.
fn cache_key(build: u64, shipped: &[Checked], mods: &[Layer]) -> u64 {
    let mut h = XxHash3_64::new();
    h.write(&build.to_le_bytes());
    for c in shipped {
        let bytes = encode(c);
        h.write(&(bytes.len() as u64).to_le_bytes());
        h.write(&bytes);
    }
    for m in mods {
        for part in std::iter::once(m.mod_id.as_deref().unwrap_or(""))
            .chain(m.files.iter().flat_map(|(f, t)| [f.as_str(), t.as_str()]))
        {
            h.write(&(part.len() as u64).to_le_bytes());
            h.write(part.as_bytes());
        }
        h.write(&[0xff]);
    }
    h.finish()
}

/// What a mod cook gave.
#[derive(Debug)]
pub struct ModCook {
    /// The active content: the game's entries with every active mod applied.
    pub content: Vec<Checked>,
    /// Each mod in load order, active or disabled with its errors.
    pub mods: Vec<ModStatus>,
    /// The running mods' conflicts, in load order (ENG-MOD-013).
    pub conflicts: Vec<Conflict>,
    /// Whether the cached result was used.
    pub reused: bool,
}

fn write_error(w: &mut Writer, e: &ContentError) {
    let l = &e.location;
    w.str(l.file());
    match l.position() {
        Position::LineColumn { line, column } => {
            w.u8(0);
            w.u32(*line as usize);
            w.u32(*column as usize);
        }
        Position::KeyPath(path) => {
            w.u8(1);
            w.str(path);
        }
    }
    w.str(l.entry());
    w.str(l.mod_id().unwrap_or(""));
    w.str(&e.message);
}

fn read_error(r: &mut Reader<'_>) -> Decode<ContentError> {
    let file = r.str()?;
    let position = match r.u8()? {
        0 => Position::LineColumn {
            line: r.u32()? as u32,
            column: r.u32()? as u32,
        },
        _ => Position::KeyPath(r.str()?),
    };
    let entry = r.str()?;
    let mod_id = r.str()?;
    let mut location = ContentLocation::new(file, position, entry);
    if !mod_id.is_empty() {
        location = location.in_mod(mod_id);
    }
    Ok(ContentError {
        location,
        message: r.str()?,
    })
}

fn write_index(key: u64, mods: &[ModStatus], conflicts: &[Conflict]) -> Vec<u8> {
    let mut w = Writer(Vec::new());
    w.u8(INDEX_FORMAT);
    w.i64(key as i64);
    w.u32(mods.len());
    for m in mods {
        w.str(&m.mod_id);
        w.u8(u8::from(m.active));
        w.u32(m.errors.len());
        for e in &m.errors {
            write_error(&mut w, e);
        }
    }
    w.u32(conflicts.len());
    for c in conflicts {
        for s in [&c.kind, &c.entry, &c.path, &c.earlier, &c.later] {
            w.str(s);
        }
    }
    w.0
}

/// What the index caches: each mod's status and the conflicts.
type Index = (Vec<ModStatus>, Vec<Conflict>);

/// The cached statuses and conflicts, if the index matches the key; with no key, whatever
/// key it was written with.
fn read_index(bytes: &[u8], key: Option<u64>) -> Decode<Option<Index>> {
    let mut r = Reader { bytes, depth: 0 };
    if r.u8()? != INDEX_FORMAT {
        return Ok(None);
    }
    let written = r.i64()? as u64;
    if key.is_some_and(|k| k != written) {
        return Ok(None);
    }
    let n = r.count()?;
    let mut mods = Vec::with_capacity(n);
    for _ in 0..n {
        let mod_id = r.str()?;
        let active = r.u8()? != 0;
        let count = r.count()?;
        let errors = (0..count)
            .map(|_| read_error(&mut r))
            .collect::<Decode<_>>()?;
        mods.push(ModStatus {
            mod_id,
            active,
            errors,
        });
    }
    let n = r.count()?;
    let mut conflicts = Vec::with_capacity(n);
    for _ in 0..n {
        conflicts.push(Conflict {
            kind: r.str()?,
            entry: r.str()?,
            path: r.str()?,
            earlier: r.str()?,
            later: r.str()?,
        });
    }
    Ok(Some((mods, conflicts)))
}

fn reuse(cache: &Path, key: Option<u64>) -> Option<(Vec<Checked>, Index)> {
    let index = std::fs::read(cache.join(MODS_INDEX)).ok()?;
    let index = read_index(&index, key).ok()??;
    let package = Package::open(&cache.join(MODS_PACKAGE)).ok()?;
    let content = read_all(&package).ok()?;
    Some((content, index))
}

/// Cooks the mods over the game's cooked entries, or reuses the cached result when the game
/// build, the shipped entries, the mod list, and every mod source are unchanged. A cache that
/// can't be written is logged; the result stands without it.
pub fn cook_mods(
    shipped: &[Checked],
    mods: &[Layer],
    kinds: &KindRegistry,
    logic: &LogicRegistry,
    cache: &Path,
) -> ModCook {
    let key = cache_key(build_id(kinds, logic), shipped, mods);
    stored_mods(cache, Some(key))
        .unwrap_or_else(|| cook_and_store(shipped, mods, kinds, logic, cache, key, &|| false))
}

/// The stored result of the last mod cook in the cache directory, if it matches the key or,
/// with no key, whatever its key; its conflicts are logged again.
pub(crate) fn stored_mods(cache: &Path, key: Option<u64>) -> Option<ModCook> {
    let (content, (mods, conflicts)) = reuse(cache, key)?;
    for c in &conflicts {
        log::warn!("mod conflict: {c}");
    }
    Some(ModCook {
        content,
        mods,
        conflicts,
        reused: true,
    })
}

/// Validates and merges the mods over the game's entries and stores the result under `key`.
/// A cache that can't be written is logged; the result stands without it. Once `quit` says so,
/// which it never takes back, nothing is stored and the caller drops the result.
pub(crate) fn cook_and_store(
    shipped: &[Checked],
    mods: &[Layer],
    kinds: &KindRegistry,
    logic: &LogicRegistry,
    cache: &Path,
    key: u64,
    quit: &(dyn Fn() -> bool + Sync),
) -> ModCook {
    let report = validate_mods_until(shipped, mods, kinds, logic, quit);
    if quit() {
        return ModCook {
            content: Vec::new(),
            mods: Vec::new(),
            conflicts: Vec::new(),
            reused: false,
        };
    }
    // The index goes last, so a cache cut short never matches.
    let index = cache.join(MODS_INDEX);
    let written = std::fs::create_dir_all(cache)
        .and_then(|()| match std::fs::remove_file(&index) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        })
        .and_then(|()| {
            write_package(
                &cache.join(MODS_PACKAGE),
                &cook_entries(&report.content, kinds),
            )
        })
        .and_then(|()| {
            let temp = cache.join(format!("{MODS_INDEX}.tmp"));
            std::fs::write(&temp, write_index(key, &report.mods, &report.conflicts))?;
            std::fs::rename(&temp, &index)
        });
    if let Err(e) = written {
        log::warn!("can't write the cooked mods to {}: {e}", cache.display());
    }
    ModCook {
        content: report.content.entries.into_values().collect(),
        mods: report.mods,
        conflicts: report.conflicts,
        reused: false,
    }
}

#[cfg(test)]
mod tests;
