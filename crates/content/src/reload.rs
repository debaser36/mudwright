//! Hot reload of data content in development builds (ENG-DATA, Hot reload): reload batches,
//! per-entry apply or keep, retries of failed files, removals that other content still
//! needs, and the rule for running state and variables.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::conflict::Conflict;
use crate::logic::{LogicRegistry, Type};
use crate::mods::MANIFEST;
use crate::parse::{ContentError, Entry, parse_source};
use crate::schema::KindRegistry;
use crate::stack::{Layer, ModStatus, validate_mods_over};
use crate::validate::{Checked, Variable, validate, validate_entries};
use crate::value::{Value, ValueKind};

/// A batch closes this long after its last change.
pub const QUIET: Duration = Duration::from_millis(100);
/// A batch closes this long after its first change, even if changes keep arriving.
pub const LONGEST: Duration = Duration::from_millis(500);

/// Collects changes into one reload batch (ENG-DATA-030).
#[derive(Debug, Default, Clone)]
pub struct BatchWindow {
    first: Option<Instant>,
    last: Option<Instant>,
}

impl BatchWindow {
    /// Records a change.
    pub fn change(&mut self, now: Instant) {
        self.first.get_or_insert(now);
        self.last = Some(now);
    }

    /// Whether a batch is open.
    pub fn is_open(&self) -> bool {
        self.first.is_some()
    }

    /// When the open batch closes, if no further change comes.
    pub fn closes_at(&self) -> Option<Instant> {
        Some((self.last? + QUIET).min(self.first? + LONGEST))
    }

    /// Closes the batch if its time has come.
    pub fn close(&mut self, now: Instant) -> bool {
        if self.closes_at().is_some_and(|at| now >= at) {
            *self = Self::default();
            true
        } else {
            false
        }
    }
}

type Stamp = (u64, Option<SystemTime>);

/// Polls a content root for changed, added, and removed source files: `.toml` and `.dlg`
/// files, or files with other extensions, such as `.po` files.
#[derive(Debug)]
pub struct SourceWatcher {
    root: PathBuf,
    extensions: &'static [&'static str],
    stamps: BTreeMap<String, Stamp>,
}

fn scan(root: &Path, extensions: &[&str]) -> BTreeMap<String, Stamp> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .is_some_and(|e| extensions.iter().any(|x| e == *x))
            {
                let name = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                let stamp = entry
                    .metadata()
                    .map_or((0, None), |m| (m.len(), m.modified().ok()));
                out.insert(name, stamp);
            }
        }
    }
    out
}

impl SourceWatcher {
    /// Watches the root's data content files, starting from their current state.
    pub fn new(root: &Path) -> Self {
        Self::with_extensions(root, &crate::parse::SOURCE_EXTENSIONS)
    }

    /// Watches the root's files with these extensions, starting from their current state.
    pub fn with_extensions(root: &Path, extensions: &'static [&'static str]) -> Self {
        Self {
            root: root.to_path_buf(),
            extensions,
            stamps: scan(root, extensions),
        }
    }

    /// The files changed since the last poll: each with its new text, or `None` if removed.
    pub fn poll(&mut self) -> Vec<(String, Option<String>)> {
        let now = scan(&self.root, self.extensions);
        let mut changed = Vec::new();
        for (name, stamp) in &now {
            if self.stamps.get(name) != Some(stamp) {
                // A file being written may fail to read; the next poll sees it again.
                match std::fs::read_to_string(self.root.join(name)) {
                    Ok(text) => changed.push((name.clone(), Some(text))),
                    Err(_) => continue,
                }
            }
        }
        for name in self.stamps.keys() {
            if !now.contains_key(name) {
                changed.push((name.clone(), None));
            }
        }
        self.stamps = now;
        changed
    }
}

type Key = (String, String);

/// The active data content of a development build, with the source text it came from: the
/// game's content root, and the running mods' over it (ENG-MOD, Mods in development builds).
#[derive(Debug, Default)]
pub struct ContentStore {
    files: BTreeMap<String, String>,
    /// The game's active entries.
    active: BTreeMap<Key, Checked>,
    failed: BTreeSet<String>,
    /// The mods' data content from sources, in load order.
    mods: Vec<Layer>,
    /// The content with the mods over the game's, when there are mods.
    stacked: Option<Stacked>,
}

/// The game's content with the mods' validated over it.
#[derive(Debug, Default)]
struct Stacked {
    entries: BTreeMap<Key, Checked>,
    mods: Vec<ModStatus>,
    conflicts: Vec<Conflict>,
}

/// The mod ID and the path in the mod of a file named `mods/<id>/<path>`.
fn mod_file(name: &str) -> Option<(&str, &str)> {
    name.strip_prefix("mods/")?.split_once('/')
}

/// What one reload batch did.
#[derive(Debug, Default)]
pub struct ReloadReport {
    /// Entries added or changed.
    pub applied: Vec<Key>,
    /// Entries removed from the game.
    pub removed: Vec<Key>,
    /// Every error: entries that kept their previous version, files that didn't parse, and
    /// removals other content still needs.
    pub errors: Vec<ContentError>,
}

/// The value a variable starts with: its default, or a reference variable's default entry.
pub fn initial_value(var: &Variable) -> Value {
    match var.ty {
        Type::Entry(_) | Type::SubEntry(_) => var
            .default
            .get("default")
            .cloned()
            .unwrap_or_else(|| var.default.clone()),
        _ => var.default.clone(),
    }
}

fn is_syntax_error(e: &ContentError) -> bool {
    e.location.entry().is_empty() && e.message.starts_with("syntax error")
}

impl ContentStore {
    /// Loads content from sources: invalid entries are dropped and reported (ENG-DATA,
    /// Validation and invalid content).
    pub fn load(
        files: Vec<(String, String)>,
        kinds: &KindRegistry,
        logic: &LogicRegistry,
    ) -> (Self, Vec<ContentError>) {
        let validated = validate(&files, kinds, logic);
        // A development build accepts these and warns about each.
        for w in &validated.warnings {
            log::warn!("{w}");
        }
        let failed = validated
            .errors
            .iter()
            .map(|e| e.location.file().to_owned())
            .collect();
        let store = Self {
            files: files.into_iter().collect(),
            active: validated.entries,
            failed,
            mods: Vec::new(),
            stacked: None,
        };
        (store, validated.errors)
    }

    /// Runs `mods`' data content from sources over the game's, in load order: a mod with
    /// any invalid content is disabled as a whole (ENG-DATA-009). Each layer's files are named
    /// `mods/<id>/<path>`, as [`crate::mod_layers`] reads them. Returns each mod's status.
    pub fn set_mods(
        &mut self,
        mods: Vec<Layer>,
        kinds: &KindRegistry,
        logic: &LogicRegistry,
    ) -> &[ModStatus] {
        self.mods = mods;
        self.restack(kinds, logic);
        self.mod_status()
    }

    /// Each mod's status, in load order: active, or disabled with its errors.
    pub fn mod_status(&self) -> &[ModStatus] {
        self.stacked.as_ref().map_or(&[], |s| &s.mods)
    }

    /// The running mods' overlapping changes to one entry (ENG-MOD-013).
    pub fn conflicts(&self) -> &[Conflict] {
        self.stacked.as_ref().map_or(&[], |s| &s.conflicts)
    }

    fn restack(&mut self, kinds: &KindRegistry, logic: &LogicRegistry) {
        self.stacked = (!self.mods.is_empty()).then(|| {
            let game: Vec<Checked> = self.active.values().cloned().collect();
            let report = validate_mods_over(&game, &self.mods, kinds, logic);
            Stacked {
                entries: report.content.entries,
                mods: report.mods,
                conflicts: report.conflicts,
            }
        });
    }

    /// The active entries: the game's with the running mods' over them.
    fn view(&self) -> &BTreeMap<Key, Checked> {
        self.stacked.as_ref().map_or(&self.active, |s| &s.entries)
    }

    /// The active entry of a kind and ID.
    pub fn get(&self, kind: &str, id: &str) -> Option<&Checked> {
        self.view().get(&(kind.to_owned(), id.to_owned()))
    }

    /// Every active entry.
    pub fn entries(&self) -> impl Iterator<Item = &Checked> {
        self.view().values()
    }

    /// The files that failed and are retried with the next batch.
    pub fn failed_files(&self) -> &BTreeSet<String> {
        &self.failed
    }

    /// Applies one reload batch as one unit: each file with its new text, or `None` if it
    /// was removed. Files that failed earlier are parsed again with it (ENG-DATA-052). A
    /// file of a mod, named `mods/<id>/<path>`, changes that mod's layer, and the mods are
    /// validated again over the game's content: a mod made invalid is disabled as a whole,
    /// with its errors in the report (ENG-MOD-026).
    pub fn reload(
        &mut self,
        batch: Vec<(String, Option<String>)>,
        kinds: &KindRegistry,
        logic: &LogicRegistry,
    ) -> ReloadReport {
        if self.mods.is_empty() {
            return self.reload_game(batch, kinds, logic);
        }
        let (mod_files, game_files): (Vec<_>, Vec<_>) = batch.into_iter().partition(|(name, _)| {
            mod_file(name)
                .is_some_and(|(id, _)| self.mods.iter().any(|l| l.mod_id.as_deref() == Some(id)))
        });
        let before = self.view().clone();
        let statuses_before = self.mod_status().to_vec();
        let mut report = if game_files.is_empty() && self.failed.is_empty() {
            ReloadReport::default()
        } else {
            self.reload_game(game_files, kinds, logic)
        };
        for (name, text) in mod_files {
            let Some((id, path)) = mod_file(&name) else {
                continue;
            };
            let file_name = path.rsplit('/').next().unwrap_or(path);
            if path == MANIFEST || file_name == mudwright_assets::RULES_FILE {
                continue;
            }
            let Some(layer) = self
                .mods
                .iter_mut()
                .find(|l| l.mod_id.as_deref() == Some(id))
            else {
                continue;
            };
            let at = layer.files.iter().position(|(f, _)| *f == name);
            match (at, text) {
                (Some(i), Some(t)) => layer.files[i].1 = t,
                (None, Some(t)) => layer.files.push((name, t)),
                (Some(i), None) => {
                    layer.files.remove(i);
                }
                (None, None) => {}
            }
        }
        self.restack(kinds, logic);
        let after = self.view();
        report.applied = after
            .iter()
            .filter(|(k, c)| before.get(*k).map(|b| &b.entry) != Some(&c.entry))
            .map(|(k, _)| k.clone())
            .collect();
        report.removed = before
            .keys()
            .filter(|k| !after.contains_key(*k))
            .cloned()
            .collect();
        for status in self.mod_status() {
            if !status.active && !statuses_before.contains(status) {
                report.errors.extend(status.errors.iter().cloned());
            }
        }
        report
    }

    /// [`Self::reload`] for the game's content root.
    fn reload_game(
        &mut self,
        batch: Vec<(String, Option<String>)>,
        kinds: &KindRegistry,
        logic: &LogicRegistry,
    ) -> ReloadReport {
        let mut files = self.files.clone();
        let mut to_parse: BTreeSet<String> = std::mem::take(&mut self.failed);
        for (name, text) in batch {
            match text {
                Some(t) => {
                    files.insert(name.clone(), t);
                }
                None => {
                    files.remove(&name);
                }
            }
            to_parse.insert(name);
        }
        let mut report = ReloadReport::default();
        let mut failed = BTreeSet::new();
        let old: BTreeMap<Key, Entry> = self
            .active
            .iter()
            .map(|(k, c)| (k.clone(), c.entry.clone()))
            .collect();
        // Entries of untouched files stay as they are.
        let mut candidate: BTreeMap<Key, Entry> = old
            .iter()
            .filter(|(_, e)| !to_parse.contains(&e.file))
            .map(|(k, e)| (k.clone(), e.clone()))
            .collect();
        let keep_old_of = |file: &str, candidate: &mut BTreeMap<Key, Entry>| {
            for (k, e) in old.iter().filter(|(_, e)| e.file == file) {
                candidate.entry(k.clone()).or_insert_with(|| e.clone());
            }
        };
        for name in to_parse.iter().filter(|n| files.contains_key(*n)) {
            let parsed = parse_source(name, &files[name], kinds);
            for w in &parsed.warnings {
                log::warn!("{w}");
            }
            if parsed.errors.iter().any(is_syntax_error) {
                // A syntax error keeps every entry of the file as it was (ENG-DATA-035).
                keep_old_of(name, &mut candidate);
                report.errors.extend(parsed.errors);
                failed.insert(name.clone());
                continue;
            }
            // An entry that fails the schema keeps its previous version.
            for key in &parsed.failed {
                if let Some(prev) = old.get(key) {
                    candidate.entry(key.clone()).or_insert_with(|| prev.clone());
                }
            }
            if !parsed.errors.is_empty() {
                failed.insert(name.clone());
            }
            report.errors.extend(parsed.errors);
            for entry in parsed.entries {
                let key = (entry.kind.clone(), entry.id.clone());
                match candidate.get(&key) {
                    Some(other) => {
                        report.errors.push(ContentError {
                            location: entry.location(),
                            message: format!(
                                "the `{}` entry `{}` already exists at {}, {}",
                                entry.kind, entry.id, other.file, other.position
                            ),
                        });
                        failed.insert(name.clone());
                    }
                    None => {
                        candidate.insert(key, entry);
                    }
                }
            }
        }
        let texts: Vec<(String, String)> =
            files.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let validated = loop {
            let v = validate_entries(&candidate, Vec::new(), &texts, kinds, logic);
            let failing: Vec<Key> = candidate
                .keys()
                .filter(|k| !v.entries.contains_key(*k))
                .cloned()
                .collect();
            let removed: Vec<Key> = old
                .keys()
                .filter(|k| !candidate.contains_key(*k))
                .cloned()
                .collect();
            let mut changed = false;
            for key in failing {
                let errors: Vec<&ContentError> = v
                    .errors
                    .iter()
                    .filter(|e| e.location.entry() == key.1)
                    .collect();
                // A removed entry that this one still refers to stays (ENG-DATA-039).
                let needed: Vec<&Key> = removed
                    .iter()
                    .filter(|r| {
                        errors
                            .iter()
                            .any(|e| e.message.contains(&format!("`{}`", r.1)))
                    })
                    .collect();
                if !needed.is_empty() {
                    for r in needed {
                        let prev = &old[r];
                        report.errors.push(ContentError {
                            location: prev.location(),
                            message: format!(
                                "the `{}` entry `{}` was removed from its file, but the `{}` entry `{}` still refers to it, so it stays",
                                r.0, r.1, key.0, key.1
                            ),
                        });
                        failed.insert(prev.file.clone());
                        candidate.insert(r.clone(), prev.clone());
                    }
                    changed = true;
                    continue;
                }
                if candidate.get(&key) != old.get(&key) {
                    // An invalid edit keeps the previous version (ENG-DATA-015).
                    report.errors.extend(errors.into_iter().cloned());
                    if let Some(entry) = candidate.get(&key) {
                        failed.insert(entry.file.clone());
                    }
                    match old.get(&key) {
                        Some(prev) => candidate.insert(key, prev.clone()),
                        None => candidate.remove(&key),
                    };
                    changed = true;
                }
            }
            if !changed {
                // Entries that still fail can't be helped by this batch: they are dropped.
                for e in &v.errors {
                    if !report.errors.contains(e) {
                        report.errors.push(e.clone());
                    }
                }
                break v;
            }
        };
        for (key, checked) in &validated.entries {
            if self.active.get(key).map(|c| &c.entry) != Some(&checked.entry) {
                report.applied.push(key.clone());
            }
        }
        report.removed = self
            .active
            .keys()
            .filter(|k| !validated.entries.contains_key(*k))
            .cloned()
            .collect();
        self.files = files;
        self.active = validated.entries;
        self.failed = failed;
        report
    }

    /// Resolves running state that points at an entry and, optionally, one of its
    /// sub-entries, by ID: `Ok` if both still exist, so it continues under the new
    /// definition; otherwise the warning to log as it ends (ENG-DATA, Hot reload).
    pub fn resolve(&self, kind: &str, id: &str, sub: Option<&str>) -> Result<(), String> {
        let Some(entry) = self.get(kind, id) else {
            return Err(format!(
                "the running state of the `{kind}` entry `{id}` ends: the entry is gone"
            ));
        };
        match sub {
            Some(s) if !entry.entry.sub_entries.iter().any(|x| x.id == s) => Err(format!(
                "the running state of the `{kind}` entry `{id}` ends: its sub-entry `{s}` is gone"
            )),
            _ => Ok(()),
        }
    }

    /// Brings variable values in line with the current content: a removed variable is
    /// dropped, a retyped one resets to its default, and a reference variable whose entry
    /// is gone resets to its default, each with one warning (ENG-DATA-020, ENG-DATA-059).
    /// `before` holds the variable declarations the values were made under.
    pub fn reconcile_vars(
        &self,
        before: &[Variable],
        values: &mut BTreeMap<String, Value>,
    ) -> Vec<String> {
        let now: BTreeMap<&str, &Variable> = self
            .view()
            .values()
            .flat_map(|c| c.vars.iter())
            .map(|v| (v.full_name.as_str(), v))
            .collect();
        let mut warnings = Vec::new();
        for old in before {
            let name = old.full_name.as_str();
            match now.get(name) {
                None => {
                    if values.remove(name).is_some() {
                        warnings.push(format!(
                            "the variable `{name}` was removed; its value is dropped"
                        ));
                    }
                }
                Some(var) if var.ty != old.ty => {
                    values.insert(name.to_owned(), initial_value(var));
                    warnings.push(format!(
                        "the variable `{name}` changed its type; it is reset to its default"
                    ));
                }
                Some(_) => {}
            }
        }
        for var in now.values() {
            let Type::Entry(kind) = &var.ty else {
                continue;
            };
            let Some(ValueKind::String(held)) = values.get(&var.full_name).map(|v| &v.kind) else {
                continue;
            };
            if self.get(kind, held).is_none() {
                let held = held.clone();
                values.insert(var.full_name.clone(), initial_value(var));
                warnings.push(format!(
                    "the variable `{}` held `{held}`, which is gone; it is reset to its default",
                    var.full_name
                ));
            }
        }
        warnings
    }
}

#[cfg(test)]
mod tests;
