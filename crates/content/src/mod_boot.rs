//! Boot's mod cook in a release build (ENG-MOD, Cooking mods): each mod's source fingerprint,
//! the mod cook record, and the cook of the mod list's active mods into packages in the cache
//! directory, or the reuse of the cooked packages when nothing changed.

use std::collections::BTreeMap;
use std::hash::Hasher as _;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};

use mudwright_assets::archive::Archive;
use mudwright_assets::rules::RULES_FILE;
use mudwright_assets::{Cooker, KindRegistry as AssetKinds, Package, SourceRoot};
use mudwright_core::{ContentLocation, Position};
use twox_hash::XxHash3_64;

use crate::cooked::{Decode, Reader, Writer};
use crate::logic::LogicRegistry;
use crate::mod_cook::{ModCook, build_id, cook_and_store, stored_mods};
use crate::mods::{MANIFEST, ModError, ModForm, ModList, ModState};
use crate::parallel::in_parallel;
use crate::parse::{ContentError, SOURCE_EXTENSIONS};
use crate::schema::KindRegistry;
use crate::stack::{Layer, ModStatus, validate_mods_until};
use crate::validate::Checked;

/// The mod cook record in the cache directory.
pub const RECORD_FILE: &str = "mods.record";
/// The directory in the cache directory holding each mod's asset package, `<mod ID>.mwpk`.
pub const MOD_PACKAGES_DIR: &str = "mod_packages";
/// The record format version.
const RECORD_FORMAT: u8 = 1;
/// The extension of translation files, which the cooker reads (ENG-LOC, Translation files).
const TRANSLATION_EXTENSION: &str = "po";

/// Whether the game exits, asked throughout the cook from several threads, so quitting never
/// waits for a step over many files or mods (ENG-LOOP-052). It never takes a yes back.
pub type Quit<'a> = &'a (dyn Fn() -> bool + Sync);

/// What Boot's mod cook needs besides the mod list.
pub struct ModCookSetup<'a> {
    /// The game's shipped entries, decoded from its cooked packages.
    pub shipped: &'a [Checked],
    /// The content kinds.
    pub kinds: &'a KindRegistry,
    /// The query functions and effect types.
    pub logic: &'a LogicRegistry,
    /// The asset kinds.
    pub assets: &'a AssetKinds,
    /// The game build's identity: at least [`executable_hash`], computed once per start.
    pub game_build: u64,
    /// The cache directory, which holds the record and the cooked packages.
    pub cache: PathBuf,
    /// The cook cache, shared with on-demand cooking (ENG-ASSET, Cooking).
    pub cook_cache: PathBuf,
    /// The package and block format version,
    /// [`FORMAT_VERSION`](mudwright_assets::package::FORMAT_VERSION); a test sets another one to
    /// cook every mod again (ENG-ASSET-040).
    pub format_version: u32,
}

/// What Boot's mod cook gave. The mod list it was given now marks disabled and skipped mods.
#[derive(Debug)]
pub struct BootCook {
    /// The active content: the game's entries with every running mod applied.
    pub content: Vec<Checked>,
    /// Each running mod's asset package, in load order.
    pub packages: Vec<PathBuf>,
    /// Whether the cooked packages were used as they are, cooking nothing (ENG-MOD-017).
    pub reused: bool,
    /// How many asset files were cooked, not taken from the cook cache.
    pub assets_cooked: usize,
    /// How long the data content step took: reading, validating, merging, and storing every
    /// running mod's data content (ENG-MOD-033); zero when the cooked packages were used.
    pub data_content: Duration,
    /// Info lines for the log, such as each mod reused or cooked.
    pub log: Vec<String>,
}

/// A hash of the running game executable, read once per start; 0 if it can't be read or once
/// `quit` says so.
pub fn executable_hash(quit: Quit<'_>) -> u64 {
    let hash = || -> std::io::Result<u64> {
        let mut file = std::fs::File::open(std::env::current_exe()?)?;
        let mut h = XxHash3_64::new();
        let mut block = vec![0; 1 << 20];
        loop {
            let n = file.read(&mut block)?;
            if n == 0 {
                return Ok(h.finish());
            }
            if quit() {
                return Ok(0);
            }
            h.write(&block[..n]);
        }
    };
    hash().unwrap_or(0)
}

/// Whether the cooker reads a file of a mod root, by its name.
fn cooker_reads(name: &str, assets: &AssetKinds) -> bool {
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    name == MANIFEST
        || name == RULES_FILE
        || ext == TRANSLATION_EXTENSION
        || SOURCE_EXTENSIONS.contains(&ext)
        || assets.for_extension(ext).is_some()
}

fn modified(meta: &std::fs::Metadata) -> u128 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos())
}

/// Collects (path relative to the root, size, modification time) of every file under `dir`
/// the cooker reads, until `quit`; a directory that can't be read counts as one entry of its
/// own.
fn walk(
    root: &Path,
    dir: &Path,
    assets: &AssetKinds,
    quit: Quit<'_>,
    out: &mut Vec<(String, u64, u128)>,
) {
    let rel = |p: &Path| {
        p.strip_prefix(root)
            .unwrap_or(p)
            .to_string_lossy()
            .into_owned()
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        out.push((rel(dir), u64::MAX, 0));
        return;
    };
    for entry in entries.flatten() {
        if quit() {
            return;
        }
        let path = entry.path();
        let meta = match entry.file_type() {
            Ok(t) if t.is_symlink() => std::fs::metadata(&path),
            _ => entry.metadata(),
        };
        let Ok(meta) = meta else { continue };
        if meta.is_dir() {
            walk(root, &path, assets, quit, out);
        } else if cooker_reads(&entry.file_name().to_string_lossy(), assets) {
            out.push((rel(&path), meta.len(), modified(&meta)));
        }
    }
}

/// A mod's source fingerprint (ENG-MOD, Cooking mods): the path, size, and modification
/// time of every file the cooker reads, or for an archive its size and modification time.
pub fn fingerprint(location: &Path, form: ModForm, assets: &AssetKinds) -> u64 {
    fingerprint_until(location, form, assets, &|| false)
}

fn fingerprint_until(location: &Path, form: ModForm, assets: &AssetKinds, quit: Quit<'_>) -> u64 {
    let mut files = Vec::new();
    match form {
        ModForm::Folder => walk(location, location, assets, quit, &mut files),
        ModForm::Archive => {
            let (size, time) =
                std::fs::metadata(location).map_or((u64::MAX, 0), |m| (m.len(), modified(&m)));
            files.push((String::new(), size, time));
        }
    }
    files.sort();
    let mut h = XxHash3_64::new();
    for (path, size, time) in &files {
        h.write(&(path.len() as u64).to_le_bytes());
        h.write(path.as_bytes());
        h.write(&size.to_le_bytes());
        h.write(&time.to_le_bytes());
    }
    h.finish()
}

/// The mod cook record: the build and each cooked mod's fingerprint, in load order.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Record {
    build: u64,
    mods: Vec<(String, u64)>,
}

fn encode_record(record: &Record) -> Vec<u8> {
    let mut w = Writer(Vec::new());
    w.u8(RECORD_FORMAT);
    w.i64(record.build as i64);
    w.u32(record.mods.len());
    for (id, fp) in &record.mods {
        w.str(id);
        w.i64(*fp as i64);
    }
    w.0
}

fn decode_record(bytes: &[u8]) -> Decode<Record> {
    let mut r = Reader { bytes, depth: 0 };
    if r.u8()? != RECORD_FORMAT {
        return Err("another record format".to_owned());
    }
    let build = r.i64()? as u64;
    let n = r.count()?;
    let mut mods = Vec::with_capacity(n);
    for _ in 0..n {
        mods.push((r.str()?, r.i64()? as u64));
    }
    if r.bytes.is_empty() {
        Ok(Record { build, mods })
    } else {
        Err("trailing bytes".to_owned())
    }
}

/// The record in the cache directory; a missing or damaged one is none (ENG-MOD-028).
fn read_record(cache: &Path) -> Option<Record> {
    decode_record(&std::fs::read(cache.join(RECORD_FILE)).ok()?).ok()
}

/// A mod about to cook: its ID and where and how it is installed.
struct ToCook {
    id: String,
    location: PathBuf,
    form: ModForm,
}

fn source_root(m: &ToCook) -> Result<SourceRoot, String> {
    match m.form {
        ModForm::Folder => Ok(SourceRoot::folder(&m.location)),
        ModForm::Archive => {
            let archive = Archive::open(&m.location).map_err(|e| e.to_string())?;
            let prefix = archive
                .root(MANIFEST)
                .ok_or_else(|| "the archive holds no manifest".to_owned())?;
            Ok(SourceRoot::archive(Arc::new(archive), &prefix))
        }
    }
}

fn package_of(cache: &Path, id: &str) -> PathBuf {
    cache.join(MOD_PACKAGES_DIR).join(format!("{id}.mwpk"))
}

/// A mod's data content as a layer, cut short once `quit` says so, or the error that disables
/// it.
fn read_layer(m: &ToCook, quit: Quit<'_>) -> Result<Layer, ContentError> {
    let fail = |file: &str, message: String| ContentError {
        location: ContentLocation::new(
            file.to_owned(),
            Position::LineColumn { line: 1, column: 1 },
            String::new(),
        )
        .in_mod(&m.id),
        message,
    };
    let root = source_root(m).map_err(|e| fail(&m.location.to_string_lossy(), e))?;
    let mut files = Vec::new();
    for rel in root.files_until(quit) {
        if quit() {
            break;
        }
        let name = rel.to_string_lossy().replace('\\', "/");
        let ext = rel.extension().and_then(|e| e.to_str()).unwrap_or("");
        let file_name = rel.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !SOURCE_EXTENSIONS.contains(&ext) || name == MANIFEST || file_name == RULES_FILE {
            continue;
        }
        let shown = format!("mods/{}/{name}", m.id);
        let bytes = root.read(&rel).map_err(|e| fail(&shown, e))?;
        let text = String::from_utf8(bytes)
            .map_err(|_| fail(&shown, "the file isn't valid UTF-8".to_owned()))?;
        files.push((shown, text));
    }
    Ok(Layer {
        mod_id: Some(m.id.clone()),
        files,
    })
}

/// The ready mods of the list, in load order.
fn ready_mods(list: &ModList) -> Vec<ToCook> {
    list.entries
        .iter()
        .filter(|e| e.state == ModState::Ready)
        .filter_map(|e| {
            Some(ToCook {
                id: e.id.clone()?,
                location: e.location.clone()?,
                form: e.form?,
            })
        })
        .collect()
}

/// The sources of every ready mod, by mod ID in load order, which a development build runs
/// its assets from (ENG-MOD, Mods in development builds); or why one can't be read.
pub fn mod_sources(list: &ModList) -> Vec<(String, Result<SourceRoot, String>)> {
    let read = |m: ToCook| {
        let root = source_root(&m);
        (m.id, root)
    };
    ready_mods(list).into_iter().map(read).collect()
}

/// Reads every ready mod's data content as a layer, in load order, with file names
/// `mods/<id>/<path>`; a mod that can't be read is disabled. A development build runs these
/// from sources (ENG-MOD, Mods in development builds).
pub fn mod_layers(list: &mut ModList) -> Vec<Layer> {
    mod_layers_until(list, &|| false)
}

fn mod_layers_until(list: &mut ModList, quit: Quit<'_>) -> Vec<Layer> {
    let mut layers = Vec::new();
    let mut unreadable = Vec::new();
    let mods = ready_mods(list);
    for (m, read) in mods
        .iter()
        .zip(in_parallel(&mods, |_, m| read_layer(m, quit)))
    {
        match read {
            Ok(layer) => layers.push(layer),
            Err(e) => unreadable.push(ModStatus {
                mod_id: m.id.clone(),
                active: false,
                errors: vec![e],
            }),
        }
    }
    list.apply_validation(&unreadable);
    layers
}

/// Takes a data cook's result into the list and gives the running mods' packages.
fn apply(list: &mut ModList, cook: &ModCook, cache: &Path) -> Vec<PathBuf> {
    list.apply_validation(&cook.mods);
    list.set_conflicts(&cook.conflicts);
    list.ready()
        .iter()
        .map(|id| package_of(cache, id))
        .collect()
}

/// Validates and merges the running mods' data content in memory, without storing it, after
/// mods were skipped (ENG-MOD, Cooking mods).
fn merge_in_memory(
    list: &mut ModList,
    setup: &ModCookSetup<'_>,
    quit: Quit<'_>,
) -> (ModCook, Vec<PathBuf>) {
    let layers = mod_layers_until(list, quit);
    let report = validate_mods_until(setup.shipped, &layers, setup.kinds, setup.logic, quit);
    let cook = ModCook {
        content: report.content.entries.into_values().collect(),
        mods: report.mods,
        conflicts: report.conflicts,
        reused: false,
    };
    let packages = apply(list, &cook, &setup.cache);
    (cook, packages)
}

/// Whether files can be written to the cache's directory of mod packages.
fn writable(cache: &Path) -> std::io::Result<()> {
    let dir = cache.join(MOD_PACKAGES_DIR);
    std::fs::create_dir_all(&dir)?;
    let probe = dir.join(".probe");
    std::fs::write(&probe, b"")?;
    std::fs::remove_file(&probe)
}

/// Boot's mod cook (ENG-MOD, Cooking mods). Compares the ready mods of `list` with the mod
/// cook record and uses the cooked packages when the build, the mods and their order, and every
/// fingerprint match. Otherwise it deletes the record, cooks every ready mod's data content
/// again, cooks each running mod's assets through the cook cache into its package, and writes
/// the record last, holding the fingerprints taken before the cook. `progress` gets a mod ID,
/// its files cooked, and its files to cook. When the cache can't be written, the changed mods
/// are skipped with the error and the unchanged ones run from their packages.
pub fn cook_mod_list(
    list: &mut ModList,
    setup: &ModCookSetup<'_>,
    progress: &mut dyn FnMut(&str, usize, usize),
) -> BootCook {
    cook_mod_list_until(list, setup, progress, &|| false, &|| false)
}

/// What a cook gives once the game exits: no content, and every mod skipped, since nothing
/// runs them anymore. The next start cooks again, without the asset files already cooked.
fn quit_cook(list: &mut ModList, assets_cooked: usize, mut log: Vec<String>) -> BootCook {
    let left: Vec<String> = list.ready().iter().map(|id| (*id).to_owned()).collect();
    list.skip(&left.iter().map(String::as_str).collect::<Vec<_>>());
    log.push("the mod cook stopped, since the game exits".to_owned());
    BootCook {
        content: Vec::new(),
        packages: Vec::new(),
        reused: false,
        assets_cooked,
        data_content: Duration::ZERO,
        log,
    }
}

/// [`cook_mod_list`], asking `stop` before each asset file. Once it says so, when the player
/// skips, the mod whose assets are cooking and every later one not yet cooked are
/// skipped (ENG-MOD-021): no record is written, a file being cooked finishes and stays in the
/// cook cache, and the data content of the remaining mods is merged again without them. `quit`
/// ends the cook in every step, before the next file or mod, and nothing is merged or recorded.
pub fn cook_mod_list_until(
    list: &mut ModList,
    setup: &ModCookSetup<'_>,
    progress: &mut dyn FnMut(&str, usize, usize),
    stop: &dyn Fn() -> bool,
    quit: Quit<'_>,
) -> BootCook {
    let stop: &dyn Fn() -> bool = &|| stop() || quit();
    let cache = setup.cache.as_path();
    let build = XxHash3_64::oneshot(
        format!(
            "{}|{}|{}",
            build_id(setup.kinds, setup.logic),
            setup.game_build,
            setup.format_version
        )
        .as_bytes(),
    );
    let mods = ready_mods(list);
    let current = Record {
        build,
        // On Linux, file metadata is read on several workers at once (ENG-MOD, Budget).
        mods: mods
            .iter()
            .zip(in_parallel(&mods, |_, m| {
                fingerprint_until(&m.location, m.form, setup.assets, quit)
            }))
            .map(|(m, fp)| (m.id.clone(), fp))
            .collect(),
    };
    let mut log = Vec::new();
    if quit() {
        return quit_cook(list, 0, log);
    }
    let record = read_record(cache);
    if record.as_ref() == Some(&current)
        && let Some(cook) = stored_mods(cache, None)
    {
        let mut reused = list.clone();
        let packages = apply(&mut reused, &cook, cache);
        // A damaged package is cooked again (ENG-ASSET-051), with the list as it was.
        if packages.iter().all(|p| Package::open(p).is_ok()) {
            *list = reused;
            log.extend(list.ready().iter().map(|id| format!("mod `{id}` reused")));
            return BootCook {
                content: cook.content,
                packages,
                reused: true,
                assets_cooked: 0,
                data_content: Duration::ZERO,
                log,
            };
        }
    }
    let previous: BTreeMap<&str, u64> = record
        .iter()
        .filter(|r| r.build == build)
        .flat_map(|r| r.mods.iter().map(|(id, fp)| (id.as_str(), *fp)))
        .collect();
    let changed: Vec<&str> = current
        .mods
        .iter()
        .filter(|(id, fp)| {
            previous.get(id.as_str()) != Some(fp) || !package_of(cache, id).is_file()
        })
        .map(|(id, _)| id.as_str())
        .collect();
    if let Err(e) =
        writable(cache).and_then(|()| match std::fs::remove_file(cache.join(RECORD_FILE)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        })
    {
        // Nothing can be stored: changed mods are skipped, the others run as cooked before.
        for id in &changed {
            list.skip_with_error(id, ModError::Cook(format!("{}: {e}", cache.display())));
            log.push(format!(
                "mod `{id}` skipped: {} can't be written: {e}",
                cache.display()
            ));
        }
        let started = Instant::now();
        let (cook, packages) = merge_in_memory(list, setup, quit);
        if quit() {
            return quit_cook(list, 0, log);
        }
        return BootCook {
            content: cook.content,
            packages,
            reused: false,
            assets_cooked: 0,
            data_content: started.elapsed(),
            log,
        };
    }
    let started = Instant::now();
    let layers = mod_layers_until(list, quit);
    let cook = cook_and_store(
        setup.shipped,
        &layers,
        setup.kinds,
        setup.logic,
        cache,
        0,
        quit,
    );
    if quit() {
        return quit_cook(list, 0, log);
    }
    let packages = apply(list, &cook, cache);
    let data_content = started.elapsed();
    log.push(format!(
        "mods' data content cooked: {} mods, {} entries, in {:.2} s",
        layers.len(),
        cook.content.len(),
        data_content.as_secs_f64()
    ));
    let mut assets_cooked = 0;
    let mut failed = Vec::new();
    let mut skipped = Vec::new();
    for m in mods
        .iter()
        .filter(|m| list.ready().contains(&m.id.as_str()))
    {
        if !skipped.is_empty() || stop() {
            skipped.push(m.id.clone());
            continue;
        }
        let cooked = source_root(m).and_then(|root| {
            Cooker::of(setup.assets, root)
                .with_cache(&setup.cook_cache)
                .with_namespace(&m.id)
                .with_format_version(setup.format_version)
                .cook_into_with(
                    &package_of(cache, &m.id),
                    &mut |done, total| progress(&m.id, done, total),
                    stop,
                )
                .map_err(|e| e.to_string())
        });
        match cooked {
            Ok(report) if report.stopped => {
                assets_cooked += report.cooked;
                skipped.push(m.id.clone());
            }
            Ok(report) => {
                assets_cooked += report.cooked;
                log.extend(report.errors.iter().map(|e| format!("mod `{}`: {e}", m.id)));
                log.push(format!("mod `{}` cooked, {} assets", m.id, report.cooked));
            }
            Err(e) => failed.push((m.id.clone(), e)),
        }
    }
    if failed.is_empty() && skipped.is_empty() {
        let written = mudwright_platform::replace_file(
            &cache.join(RECORD_FILE),
            &encode_record(&current),
            &mut |_| {},
            None,
        );
        if let Err(e) = written {
            log.push(format!("the mod cook record can't be written: {e}"));
        }
        return BootCook {
            content: cook.content,
            packages,
            reused: false,
            assets_cooked,
            data_content,
            log,
        };
    }
    // A package couldn't be stored, or the player skipped: those mods are skipped, and no
    // record says they were cooked, so the next start cooks them again.
    for id in &skipped {
        log.push(format!("mod `{id}` skipped before its cook finished"));
    }
    list.skip(&skipped.iter().map(String::as_str).collect::<Vec<_>>());
    for (id, e) in failed {
        log.push(format!("mod `{id}` skipped: {e}"));
        list.skip_with_error(&id, ModError::Cook(e));
    }
    let (cook, packages) = merge_in_memory(list, setup, quit);
    if quit() {
        return quit_cook(list, assets_cooked, log);
    }
    BootCook {
        content: cook.content,
        packages,
        reused: false,
        assets_cooked,
        data_content,
        log,
    }
}

#[cfg(test)]
mod tests;
