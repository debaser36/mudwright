//! Mods as units (ENG-MOD): the manifest, finding installed mods in the mod directories, the
//! stored mod list and where new mods go in it, and the requirement check that disables a mod
//! whose required mods aren't running before it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use mudwright_assets::AssetConflict;
use mudwright_assets::archive::{Archive, ArchiveError};
use toml::{Table, Value};

use crate::conflict::Conflict;
use crate::parse::ContentError;
use crate::stack::ModStatus;

/// The manifest's file name, at the root of a mod.
pub const MANIFEST: &str = "mod.toml";
/// The mod directory in the user data directory.
pub const MODS_DIR: &str = "mods";
/// The stored mod list's file name, in the user data directory.
pub const MOD_LIST_FILE: &str = "mod_list.toml";
/// The most bytes a manifest may hold.
pub const MAX_MANIFEST_SIZE: u64 = 1 << 20;
/// Mod IDs the engine reserves; a game may reserve more.
pub const RESERVED_MOD_IDS: [&str; 2] = ["game", "engine"];

/// A mod's manifest (ENG-MOD, What a mod is).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Manifest {
    /// The mod ID.
    pub id: String,
    /// The name shown in the mod list.
    pub name: String,
    /// The description shown in the mod list.
    pub description: String,
    /// The author shown in the mod list.
    pub author: String,
    /// The mod's own version.
    pub version: String,
    /// The game version the mod was made for, if given.
    pub game_version: Option<String>,
    /// The mod IDs this mod needs.
    pub requires: Vec<String>,
}

/// Whether `id` is a well-formed mod ID: 1–64 lower-case ASCII letters, digits, and
/// underscores, starting with a letter. Reserved IDs are checked separately.
pub fn is_valid_mod_id(id: &str) -> bool {
    let mut chars = id.chars();
    id.len() <= 64
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Parses a manifest. `reserved` holds the game's reserved mod IDs beside the engine's.
pub fn parse_manifest(text: &str, reserved: &[String]) -> Result<Manifest, String> {
    let table: Table = text
        .parse()
        .map_err(|e: toml::de::Error| e.message().to_owned())?;
    let mut m = Manifest::default();
    let string = |key: &str, v: &Value| match v {
        Value::String(s) => Ok(s.clone()),
        _ => Err(format!("`{key}` must be a string")),
    };
    for (key, value) in &table {
        match key.as_str() {
            "id" => m.id = string(key, value)?,
            "name" => m.name = string(key, value)?,
            "description" => m.description = string(key, value)?,
            "author" => m.author = string(key, value)?,
            "version" => m.version = string(key, value)?,
            "game_version" => m.game_version = Some(string(key, value)?),
            "requires" => {
                let Value::Array(items) = value else {
                    return Err("`requires` must be a list of mod IDs".to_owned());
                };
                for item in items {
                    match item {
                        Value::String(s) if is_valid_mod_id(s) => m.requires.push(s.clone()),
                        _ => return Err(format!("`requires` holds {item}, which isn't a mod ID")),
                    }
                }
            }
            other => return Err(format!("unknown key `{other}`")),
        }
    }
    for key in ["id", "name", "version"] {
        if !table.contains_key(key) {
            return Err(format!("`{key}` is missing"));
        }
    }
    if !is_valid_mod_id(&m.id) {
        return Err(format!(
            "`id` \"{}\" isn't a mod ID: 1–64 lower-case letters, digits, and underscores, \
             starting with a letter",
            m.id
        ));
    }
    if RESERVED_MOD_IDS.contains(&m.id.as_str()) || reserved.contains(&m.id) {
        return Err(format!("`id` \"{}\" is reserved", m.id));
    }
    Ok(m)
}

/// How a mod is installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModForm {
    /// A directory holding the manifest and sources.
    Folder,
    /// A zip file with the same layout inside.
    Archive,
}

/// Why a requirement isn't met.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unmet {
    /// No mod with that ID is installed.
    NotInstalled,
    /// Installed, but broken.
    Broken,
    /// Installed, but inactive in the mod list.
    Inactive,
    /// Active, but later in the load order.
    Later,
    /// Active, but disabled or skipped for this run.
    NotRunning,
}

/// An error shown with a mod in the mod list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModError {
    /// The folder or archive holds no manifest.
    NoManifest {
        /// Where the manifest was looked for.
        path: PathBuf,
    },
    /// The manifest can't be read or is invalid.
    Manifest {
        /// The manifest's path.
        path: PathBuf,
        /// What is wrong.
        message: String,
    },
    /// Several installed mods share this mod ID (ENG-MOD-016).
    DuplicateId {
        /// The shared mod ID.
        id: String,
        /// Every location holding it.
        locations: Vec<PathBuf>,
    },
    /// A required mod isn't running before this one (ENG-MOD-003).
    Requirement {
        /// The required mod ID.
        required: String,
        /// Why.
        unmet: Unmet,
    },
    /// The mod's files can't be read safely: a damaged archive, an unsafe archive entry, a size
    /// over a limit, or a link that leads outside the mod (ENG-MOD-022, ENG-MOD-023).
    Files {
        /// The archive, or the link.
        path: PathBuf,
        /// What is wrong.
        message: String,
    },
    /// Invalid data content (ENG-DATA-009).
    Content(ContentError),
    /// The mod's cook can't be stored, so it is skipped for this run (ENG-MOD-030).
    Cook(String),
}

impl fmt::Display for ModError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoManifest { path } => write!(f, "{}: the mod has no manifest", path.display()),
            Self::Manifest { path, message } | Self::Files { path, message } => {
                write!(f, "{}: {message}", path.display())
            }
            Self::DuplicateId { id, locations } => {
                write!(f, "the mod ID `{id}` is installed more than once:")?;
                for (i, l) in locations.iter().enumerate() {
                    write!(f, "{} {}", if i == 0 { "" } else { "," }, l.display())?;
                }
                Ok(())
            }
            Self::Requirement { required, unmet } => {
                let why = match unmet {
                    Unmet::NotInstalled => "which isn't installed",
                    Unmet::Broken => "which is broken",
                    Unmet::Inactive => "which isn't active",
                    Unmet::Later => "which is later in the load order",
                    Unmet::NotRunning => "which isn't running",
                };
                write!(f, "requires the mod `{required}`, {why}")
            }
            Self::Content(e) => e.fmt(f),
            Self::Cook(message) => write!(f, "the mod's cook can't be stored: {message}"),
        }
    }
}

/// An installed mod found by a scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    /// The folder or archive.
    pub location: PathBuf,
    /// How it is installed.
    pub form: ModForm,
    /// Its manifest, or why it is broken.
    pub manifest: Result<Manifest, ModError>,
}

/// What a scan of the mod directories found.
#[derive(Debug, Default)]
pub struct Scan {
    /// Every installed mod, by directory and then file name.
    pub mods: Vec<Installed>,
    /// One warning per mod directory that couldn't be read.
    pub warnings: Vec<String>,
}

/// Scans each mod directory once (ENG-MOD, Installing and finding mods), then marks every mod
/// whose ID another installed mod shares as broken.
pub fn scan_mod_dirs(dirs: &[PathBuf], reserved: &[String]) -> Scan {
    let mut scan = Scan::default();
    for dir in dirs {
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) => {
                scan.warnings.push(format!(
                    "the mod directory {} can't be read: {e}",
                    dir.display()
                ));
                continue;
            }
        };
        let mut paths: Vec<PathBuf> = entries.filter_map(|e| Some(e.ok()?.path())).collect();
        paths.sort();
        for path in paths {
            let hidden = path
                .file_name()
                .is_none_or(|n| n.to_string_lossy().starts_with('.'));
            if hidden {
                continue;
            }
            let (form, manifest) = if path.is_dir() {
                (ModForm::Folder, folder_manifest(&path, reserved))
            } else if path.is_file()
                && path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
            {
                (ModForm::Archive, archive_manifest(&path, reserved))
            } else {
                continue;
            };
            scan.mods.push(Installed {
                location: path,
                form,
                manifest,
            });
        }
    }
    let mut by_id: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for m in &scan.mods {
        if let Ok(manifest) = &m.manifest {
            by_id
                .entry(manifest.id.clone())
                .or_default()
                .push(m.location.clone());
        }
    }
    for m in &mut scan.mods {
        let Ok(manifest) = &m.manifest else { continue };
        if let Some(locations) = by_id.get(&manifest.id).filter(|l| l.len() > 1) {
            m.manifest = Err(ModError::DuplicateId {
                id: manifest.id.clone(),
                locations: locations.clone(),
            });
        }
    }
    scan
}

/// A folder mod's manifest, once no link in the folder leads outside it.
fn folder_manifest(root: &Path, reserved: &[String]) -> Result<Manifest, ModError> {
    check_links(root)?;
    let path = root.join(MANIFEST);
    let mut bytes = Vec::new();
    let read = std::fs::File::open(&path).and_then(|file| {
        use std::io::Read;
        file.take(MAX_MANIFEST_SIZE + 1).read_to_end(&mut bytes)
    });
    match read {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(ModError::NoManifest { path }),
        Err(e) => Err(ModError::Manifest {
            path,
            message: e.to_string(),
        }),
        Ok(_) => manifest_from(bytes, path, reserved),
    }
}

/// An archive mod's manifest, at the archive's root or in its one top-level directory.
fn archive_manifest(archive_path: &Path, reserved: &[String]) -> Result<Manifest, ModError> {
    let broken = |e: ArchiveError| ModError::Files {
        path: archive_path.to_owned(),
        message: e.to_string(),
    };
    let archive = Archive::open(archive_path).map_err(broken)?;
    let Some(root) = archive.root(MANIFEST) else {
        return Err(ModError::NoManifest {
            path: archive_path.join(MANIFEST),
        });
    };
    let name = format!("{root}{MANIFEST}");
    let bytes = archive.read(&name, MAX_MANIFEST_SIZE + 1).map_err(broken)?;
    manifest_from(bytes, archive_path.join(&name), reserved)
}

fn manifest_from(bytes: Vec<u8>, path: PathBuf, reserved: &[String]) -> Result<Manifest, ModError> {
    let parsed = if bytes.len() as u64 > MAX_MANIFEST_SIZE {
        Err(format!(
            "the manifest is larger than {MAX_MANIFEST_SIZE} bytes"
        ))
    } else {
        String::from_utf8(bytes)
            .map_err(|_| "the manifest isn't UTF-8".to_owned())
            .and_then(|text| parse_manifest(&text, reserved))
    };
    parsed.map_err(|message| ModError::Manifest { path, message })
}

/// Fails on the first link in a folder mod that leads outside it, nowhere, or to a folder
/// (ENG-MOD-022). A link to a folder inside the mod could form a loop, which every later walk
/// of the mod's files would follow, so only links to files are kept.
fn check_links(root: &Path) -> Result<(), ModError> {
    let files = |path: &Path, message: String| ModError::Files {
        path: path.to_owned(),
        message,
    };
    let real_root = root
        .canonicalize()
        .map_err(|e| files(root, e.to_string()))?;
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|e| files(&dir, e.to_string()))?;
        for entry in entries {
            let entry = entry.map_err(|e| files(&dir, e.to_string()))?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|e| files(&path, e.to_string()))?;
            if kind.is_symlink() {
                let inside = path
                    .canonicalize()
                    .is_ok_and(|target| target.starts_with(&real_root));
                if !inside {
                    return Err(files(
                        &path,
                        "is a link that leads outside the mod".to_owned(),
                    ));
                }
                if std::fs::metadata(&path).is_ok_and(|m| m.is_dir()) {
                    return Err(files(&path, "is a link to a folder".to_owned()));
                }
            } else if kind.is_dir() {
                dirs.push(path);
            }
        }
    }
    Ok(())
}

/// The mod ID of an installed mod, if its manifest named one, broken or not.
fn installed_id(m: &Installed) -> Option<&str> {
    match &m.manifest {
        Ok(manifest) => Some(&manifest.id),
        Err(ModError::DuplicateId { id, .. }) => Some(id),
        Err(_) => None,
    }
}

/// One mod in the stored mod list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredMod {
    /// The mod ID.
    pub id: String,
    /// The player's active flag.
    pub active: bool,
}

/// The player's stored mod list, in load order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoredList {
    /// The mods in load order.
    pub mods: Vec<StoredMod>,
}

impl StoredList {
    /// Parses the stored mod list's TOML.
    pub fn parse(text: &str) -> Result<Self, String> {
        let table: Table = text
            .parse()
            .map_err(|e: toml::de::Error| e.message().to_owned())?;
        let mut list = Self::default();
        let items = match table.get("mod") {
            None => return Ok(list),
            Some(Value::Array(items)) => items,
            Some(_) => return Err("`mod` must be a list of tables".to_owned()),
        };
        for item in items {
            let Value::Table(t) = item else {
                return Err("`mod` must be a list of tables".to_owned());
            };
            let (Some(Value::String(id)), Some(Value::Boolean(active))) =
                (t.get("id"), t.get("active"))
            else {
                return Err("each mod needs a string `id` and a boolean `active`".to_owned());
            };
            if list.mods.iter().any(|m| &m.id == id) {
                return Err(format!("the mod `{id}` is listed twice"));
            }
            list.mods.push(StoredMod {
                id: id.clone(),
                active: *active,
            });
        }
        Ok(list)
    }

    /// The stored mod list's TOML.
    pub fn to_toml(&self) -> String {
        let mods = self
            .mods
            .iter()
            .map(|m| {
                let mut t = Table::new();
                t.insert("id".to_owned(), Value::String(m.id.clone()));
                t.insert("active".to_owned(), Value::Boolean(m.active));
                Value::Table(t)
            })
            .collect();
        let mut table = Table::new();
        table.insert("mod".to_owned(), Value::Array(mods));
        table.to_string()
    }

    /// Reads the stored list at `path`. A missing file is an empty list; a file that can't be
    /// parsed is kept as `<name>.bad`, treated as missing, and reported as the one error.
    pub fn read(path: &Path) -> (Self, Option<String>) {
        let text = match std::fs::read(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Self::default(), None),
            Err(e) => {
                return (
                    Self::default(),
                    Some(format!(
                        "the mod list {} can't be read: {e}",
                        path.display()
                    )),
                );
            }
            Ok(bytes) => String::from_utf8(bytes).map_err(|_| "it isn't UTF-8".to_owned()),
        };
        match text.and_then(|t| Self::parse(&t)) {
            Ok(list) => (list, None),
            Err(message) => {
                let mut bad = path.as_os_str().to_os_string();
                bad.push(".bad");
                let kept = std::fs::rename(path, &bad);
                let mut error = format!("the mod list {} is invalid: {message}", path.display());
                match kept {
                    Ok(()) => error.push_str(&format!("; kept as {}", Path::new(&bad).display())),
                    Err(e) => error.push_str(&format!("; it couldn't be kept: {e}")),
                }
                (Self::default(), Some(error))
            }
        }
    }
}

/// A mod's state in the mod list for this run (ENG-MOD, Mod list and load order).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModState {
    /// Installed and loadable, but inactive in the list.
    Inactive,
    /// In the list, but no longer installed.
    Missing,
    /// Never loadable as installed.
    Broken,
    /// Active, and its requirements are met so far: it is cooked and loaded this run.
    Ready,
    /// Taken out for this run by a failed requirement or invalid data content.
    Disabled,
    /// Its cook didn't finish this run.
    Skipped,
}

/// One row of the mod list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModEntry {
    /// The mod ID, or `None` for a broken mod whose manifest named none.
    pub id: Option<String>,
    /// Where it is installed, or `None` when missing.
    pub location: Option<PathBuf>,
    /// How it is installed, or `None` when missing.
    pub form: Option<ModForm>,
    /// Its manifest, when it has a valid one.
    pub manifest: Option<Manifest>,
    /// The player's active flag; a broken mod is never active.
    pub active: bool,
    /// Its state for this run.
    pub state: ModState,
    /// Why it is broken or disabled.
    pub errors: Vec<ModError>,
}

impl ModEntry {
    /// The mod's `game_version` and the running game's, shown with the errors of a disabled
    /// mod made for another game version (ENG-MOD, Mods across game updates).
    pub fn versions_shown<'a>(&'a self, game_version: &'a str) -> Option<(&'a str, &'a str)> {
        let made_for = self.manifest.as_ref()?.game_version.as_deref()?;
        (self.state == ModState::Disabled && made_for != game_version)
            .then_some((made_for, game_version))
    }
}

/// The mod list for this run: the stored list with the installed mods placed in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModList {
    /// Every row in load order; broken mods without an ID come last.
    pub entries: Vec<ModEntry>,
    /// The conflicts the cook reported, in load order (ENG-MOD-013).
    conflicts: Vec<Conflict>,
    /// The assets two mods' packages both provide, in load order (ENG-MOD-014).
    asset_conflicts: Vec<AssetConflict>,
    /// The player's stored list this run's list was built from, with new mods placed, which
    /// the mod list screen edits for the next start (ENG-UI-040); `None` for a run list
    /// (ENG-MOD-027), which leaves the stored list alone.
    pub stored: Option<StoredList>,
}

/// One pair of mods' conflicts, as the mod list groups them (ENG-MOD-035).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictPair {
    /// The earlier mod, whose values are overridden.
    pub earlier: String,
    /// The later mod, whose values are used.
    pub later: String,
    /// Their conflicts in data content, in load order.
    pub content: Vec<Conflict>,
    /// The logical paths of the assets both provide, in load order.
    pub assets: Vec<String>,
}

impl ConflictPair {
    /// How many conflicts the pair has.
    pub fn count(&self) -> usize {
        self.content.len() + self.assets.len()
    }
}

impl ModList {
    /// Builds the run's mod list from the stored list and a scan, placing newly found mods
    /// (ENG-MOD-005, ENG-MOD-006) and running the requirement check. New mods start active
    /// when `new_active` is set. Returns the list and the stored list to write back.
    pub fn build(stored: &StoredList, scan: &Scan, new_active: bool) -> (Self, StoredList) {
        let mut order = stored.mods.clone();
        let installed: BTreeMap<&str, &Manifest> = scan
            .mods
            .iter()
            .filter_map(|m| m.manifest.as_ref().ok().map(|man| (man.id.as_str(), man)))
            .collect();
        let mut new: BTreeSet<&str> = scan
            .mods
            .iter()
            .filter_map(installed_id)
            .filter(|id| !order.iter().any(|m| m.id == *id))
            .collect();
        // Each round places the first new mod, by ID, whose new requirements are placed; a
        // cycle leaves mods that go at the end, where the requirement check disables them.
        while !new.is_empty() {
            let requires = |id: &str| installed.get(id).map_or(&[][..], |m| &m.requires[..]);
            let next = new
                .iter()
                .copied()
                .find(|id| requires(id).iter().all(|r| !new.contains(r.as_str())))
                .or_else(|| new.first().copied());
            let Some(id) = next else { break };
            new.remove(id);
            let at = requires(id)
                .iter()
                .filter_map(|r| order.iter().position(|m| &m.id == r))
                .max()
                .map_or(order.len(), |i| i + 1);
            order.insert(
                at,
                StoredMod {
                    id: id.to_owned(),
                    active: new_active,
                },
            );
        }
        let mut list = Self::default();
        for stored in &order {
            let copies: Vec<&Installed> = scan
                .mods
                .iter()
                .filter(|m| installed_id(m) == Some(stored.id.as_str()))
                .collect();
            if copies.is_empty() {
                list.entries.push(ModEntry {
                    id: Some(stored.id.clone()),
                    location: None,
                    form: None,
                    manifest: None,
                    active: stored.active,
                    state: ModState::Missing,
                    errors: Vec::new(),
                });
            }
            for m in copies {
                list.entries.push(entry(m, stored.active));
            }
        }
        for m in scan.mods.iter().filter(|m| installed_id(m).is_none()) {
            list.entries.push(entry(m, false));
        }
        list.check_requirements();
        let stored = StoredList { mods: order };
        list.stored = Some(stored.clone());
        (list, stored)
    }

    /// Disables each mod in load order whose required mods aren't all ready before it, with
    /// an error naming each such mod (ENG-MOD-003, ENG-MOD-004). Runs again after validation
    /// and after the player skips mods.
    pub fn check_requirements(&mut self) {
        for i in 0..self.entries.len() {
            if self.entries[i].state != ModState::Ready {
                continue;
            }
            let requires = self.entries[i]
                .manifest
                .as_ref()
                .map(|m| m.requires.clone())
                .unwrap_or_default();
            let errors: Vec<ModError> = requires
                .into_iter()
                .filter_map(|required| {
                    let unmet = self.unmet(i, &required)?;
                    Some(ModError::Requirement { required, unmet })
                })
                .collect();
            if !errors.is_empty() {
                self.entries[i].state = ModState::Disabled;
                self.entries[i].errors.extend(errors);
            }
        }
    }

    /// Why the requirement `required` of the mod at `index` isn't met, if it isn't.
    fn unmet(&self, index: usize, required: &str) -> Option<Unmet> {
        let Some((at, e)) = self
            .entries
            .iter()
            .enumerate()
            .find(|(_, e)| e.id.as_deref() == Some(required))
        else {
            return Some(Unmet::NotInstalled);
        };
        Some(match e.state {
            ModState::Ready if at < index => return None,
            ModState::Ready => Unmet::Later,
            ModState::Missing => Unmet::NotInstalled,
            ModState::Broken => Unmet::Broken,
            ModState::Inactive => Unmet::Inactive,
            ModState::Disabled | ModState::Skipped => Unmet::NotRunning,
        })
    }

    /// Takes the validation result in: a mod with invalid data content is disabled with its
    /// errors (ENG-DATA-009), and the requirement check runs again.
    pub fn apply_validation(&mut self, mods: &[ModStatus]) {
        for status in mods.iter().filter(|s| !s.active) {
            if let Some(e) = self.ready_mut(&status.mod_id) {
                e.state = ModState::Disabled;
                e.errors
                    .extend(status.errors.iter().cloned().map(ModError::Content));
            }
        }
        self.check_requirements();
    }

    /// Takes in the conflicts the cook reported between the running mods.
    pub fn set_conflicts(&mut self, conflicts: &[Conflict]) {
        self.conflicts = conflicts.to_vec();
    }

    /// The conflicts between mods that run this run, in load order (ENG-MOD-013).
    pub fn conflicts(&self) -> Vec<&Conflict> {
        let ready = self.ready();
        self.conflicts
            .iter()
            .filter(|c| ready.contains(&c.earlier.as_str()) && ready.contains(&c.later.as_str()))
            .collect()
    }

    /// Takes in the asset conflicts between the running mods' packages.
    pub fn set_asset_conflicts(&mut self, conflicts: &[AssetConflict]) {
        self.asset_conflicts = conflicts.to_vec();
    }

    /// The asset conflicts between mods that run this run, in load order (ENG-MOD-014).
    pub fn asset_conflicts(&self) -> Vec<&AssetConflict> {
        let ready = self.ready();
        self.asset_conflicts
            .iter()
            .filter(|c| ready.contains(&c.earlier.as_str()) && ready.contains(&c.later.as_str()))
            .collect()
    }

    /// The conflicts between mods that run this run, data content and assets, grouped by pair
    /// of mods (ENG-MOD-035): pairs in the load order of their later mod, then of their
    /// earlier one.
    pub fn conflict_pairs(&self) -> Vec<ConflictPair> {
        let at: BTreeMap<&str, usize> = self
            .ready()
            .into_iter()
            .enumerate()
            .map(|(i, id)| (id, i))
            .collect();
        let mut pairs: BTreeMap<(usize, usize), ConflictPair> = BTreeMap::new();
        fn pair<'p>(
            pairs: &'p mut BTreeMap<(usize, usize), ConflictPair>,
            at: &BTreeMap<&str, usize>,
            earlier: &str,
            later: &str,
        ) -> Option<&'p mut ConflictPair> {
            let key = (*at.get(later)?, *at.get(earlier)?);
            Some(pairs.entry(key).or_insert_with(|| ConflictPair {
                earlier: earlier.to_owned(),
                later: later.to_owned(),
                content: Vec::new(),
                assets: Vec::new(),
            }))
        }
        for c in &self.conflicts {
            if let Some(p) = pair(&mut pairs, &at, &c.earlier, &c.later) {
                p.content.push(c.clone());
            }
        }
        for c in &self.asset_conflicts {
            if let Some(p) = pair(&mut pairs, &at, &c.earlier, &c.later) {
                p.assets.push(c.path.clone());
            }
        }
        pairs.into_values().collect()
    }

    /// Marks the mods the player skipped during their cook, then runs the requirement check
    /// again.
    pub fn skip(&mut self, ids: &[&str]) {
        for id in ids {
            if let Some(e) = self.ready_mut(id) {
                e.state = ModState::Skipped;
            }
        }
        self.check_requirements();
    }

    /// Marks a mod skipped with the error that kept its cook from finishing, such as a cache
    /// directory that can't be written (ENG-MOD-030), then runs the requirement check again.
    pub fn skip_with_error(&mut self, id: &str, error: ModError) {
        if let Some(e) = self.ready_mut(id) {
            e.state = ModState::Skipped;
            e.errors.push(error);
        }
        self.check_requirements();
    }

    /// The IDs of the mods that run this run so far, in load order.
    pub fn ready(&self) -> Vec<&str> {
        self.entries
            .iter()
            .filter(|e| e.state == ModState::Ready)
            .filter_map(|e| e.id.as_deref())
            .collect()
    }

    /// The row of a mod by ID.
    pub fn get(&self, id: &str) -> Option<&ModEntry> {
        self.entries.iter().find(|e| e.id.as_deref() == Some(id))
    }

    fn ready_mut(&mut self, id: &str) -> Option<&mut ModEntry> {
        self.entries
            .iter_mut()
            .find(|e| e.id.as_deref() == Some(id) && e.state == ModState::Ready)
    }
}

/// The mod list row of an installed mod.
fn entry(m: &Installed, active: bool) -> ModEntry {
    let (manifest, errors) = match &m.manifest {
        Ok(manifest) => (Some(manifest.clone()), Vec::new()),
        Err(e) => (None, vec![e.clone()]),
    };
    let state = match (&manifest, active) {
        (None, _) => ModState::Broken,
        (Some(_), true) => ModState::Ready,
        (Some(_), false) => ModState::Inactive,
    };
    ModEntry {
        id: installed_id(m).map(str::to_owned),
        location: Some(m.location.clone()),
        form: Some(m.form),
        active: active && manifest.is_some(),
        manifest,
        state,
        errors,
    }
}

/// Where the engine finds mods, and what the game registers about them.
#[derive(Debug, Clone, Default)]
pub struct ModSetup {
    /// The user data directory, which holds `mods/` and the stored mod list.
    pub user_data: PathBuf,
    /// The mod directories the game registers, after `mods/`.
    pub registered: Vec<PathBuf>,
    /// Mod IDs the game reserves beside the engine's.
    pub reserved: Vec<String>,
    /// Whether newly found mods start active.
    pub new_active: bool,
}

/// What Boot's mod scan produced.
#[derive(Debug)]
pub struct FoundMods {
    /// The run's mod list, after the requirement check.
    pub list: ModList,
    /// Warnings for the log: unreadable mod directories, an invalid stored list, and a
    /// stored list that couldn't be written.
    pub log: Vec<String>,
    /// Errors for the log: IDs a run list names that no installed mod has (ENG-MOD-027).
    pub errors: Vec<String>,
}

/// Scans `mods/` in the user data directory, creating it, and every registered directory.
fn scan_setup(setup: &ModSetup, log: &mut Vec<String>) -> Scan {
    let user_mods = setup.user_data.join(MODS_DIR);
    if let Err(e) = std::fs::create_dir_all(&user_mods) {
        log.push(format!("{} can't be created: {e}", user_mods.display()));
    }
    let mut dirs = vec![user_mods];
    dirs.extend(setup.registered.iter().cloned());
    let scan = scan_mod_dirs(&dirs, &setup.reserved);
    log.extend(scan.warnings.iter().cloned());
    scan
}

/// Writes `list` as the stored mod list in the user data directory `user_data`, replacing the
/// file atomically. The error names the file.
pub fn store_mod_list(user_data: &Path, list: &StoredList) -> Result<(), String> {
    let path = user_data.join(MOD_LIST_FILE);
    mudwright_platform::replace_file(&path, list.to_toml().as_bytes(), &mut |_| {}, None)
        .map_err(|e| format!("the mod list {} can't be written: {e}", path.display()))
}

/// Boot's mod scan (ENG-MOD-015): creates `mods/` in the user data directory, scans it and
/// every registered directory, reads the stored mod list, places new mods, writes the list
/// back when that changed it, and checks requirements.
pub fn find_mods(setup: &ModSetup) -> FoundMods {
    let mut log = Vec::new();
    let scan = scan_setup(setup, &mut log);
    let path = setup.user_data.join(MOD_LIST_FILE);
    let (stored, error) = StoredList::read(&path);
    log.extend(error);
    let (list, placed) = ModList::build(&stored, &scan, setup.new_active);
    if placed != stored || !path.exists() {
        log.extend(store_mod_list(&setup.user_data, &placed).err());
    }
    FoundMods {
        list,
        log,
        errors: Vec::new(),
    }
}

/// Boot's mod scan with a run list in place of the stored mod list (ENG-MOD-027): the mods
/// `ids` names are active in that load order, every other installed mod is inactive, and the
/// stored list is neither read nor written. An ID that names no installed mod, or that is
/// named twice, is an error and is ignored.
pub fn find_mods_for_run(setup: &ModSetup, ids: &[String]) -> FoundMods {
    let mut log = Vec::new();
    let scan = scan_setup(setup, &mut log);
    let mut errors = Vec::new();
    let mut run = StoredList::default();
    for id in ids {
        if run.mods.iter().any(|m| &m.id == id) {
            errors.push(format!(
                "the run's mod list names `{id}` twice; it loads once"
            ));
        } else if scan
            .mods
            .iter()
            .any(|m| installed_id(m) == Some(id.as_str()))
        {
            run.mods.push(StoredMod {
                id: id.clone(),
                active: true,
            });
        } else {
            errors.push(format!(
                "the run's mod list names `{id}`, but no installed mod has that ID; it is ignored"
            ));
        }
    }
    let (mut list, _) = ModList::build(&run, &scan, false);
    list.stored = None;
    FoundMods { list, log, errors }
}

#[cfg(test)]
mod tests;
