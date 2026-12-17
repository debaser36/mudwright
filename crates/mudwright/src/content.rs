//! Data content in a development build: loaded from the sources at Boot, then hot reloaded
//! in batches parsed on a worker and applied between frames as one unit (ENG-DATA, Hot
//! reload). The running mods' content comes from their sources too, over the game's, and
//! folder mods are watched like the game's root (ENG-MOD, Mods in development builds).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mudwright_content::{
    BINDINGS_KIND, BatchWindow, Checked, ContentError, ContentStore, KindRegistry, Layer,
    LogicRegistry, ModStatus, ReloadReport, SourceWatcher, collect_bindings, read_root,
};
use mudwright_core::{JobClass, WorkerPool};
use mudwright_platform::{ActionRegistry, Bindings};

/// How often the content root is scanned for changes.
pub const POLL_INTERVAL: Duration = Duration::from_millis(20);

type Applied = Rc<RefCell<Option<(ContentStore, ReloadReport)>>>;

/// The data content of a development build, watched for changes.
pub struct DevContent {
    root: PathBuf,
    store: Option<ContentStore>,
    watcher: SourceWatcher,
    /// Each folder mod's watcher, by mod ID.
    mod_watchers: Vec<(String, SourceWatcher)>,
    window: BatchWindow,
    pending: BTreeMap<String, Option<String>>,
    /// Files a tool handed over, not yet submitted.
    handed: BTreeMap<String, Option<String>>,
    /// What a tool wrote to files the watcher hasn't reported since.
    written: BTreeMap<String, Option<String>>,
    last_poll: Option<Instant>,
    kinds: Arc<KindRegistry>,
    logic: Arc<LogicRegistry>,
    applied: Applied,
}

impl DevContent {
    /// Loads every file under the root; invalid entries are dropped and returned.
    pub fn boot(
        root: &Path,
        kinds: Arc<KindRegistry>,
        logic: Arc<LogicRegistry>,
    ) -> (Self, Vec<ContentError>) {
        let watcher = SourceWatcher::new(root);
        let files = read_root(root).unwrap_or_else(|e| {
            log::error!("{e}");
            Vec::new()
        });
        let (store, errors) = ContentStore::load(files, &kinds, &logic);
        let content = Self {
            root: root.to_path_buf(),
            store: Some(store),
            watcher,
            mod_watchers: Vec::new(),
            window: BatchWindow::default(),
            pending: BTreeMap::new(),
            handed: BTreeMap::new(),
            written: BTreeMap::new(),
            last_poll: None,
            kinds,
            logic,
            applied: Rc::default(),
        };
        (content, errors)
    }

    /// Runs the mods' data content over the game's, in load order, as [`ContentStore::set_mods`]
    /// does, and watches each folder mod in `folders`, given as mod ID and folder. Call at
    /// Boot, before the first poll. Returns each mod's status, and logs the disabled ones'
    /// errors.
    pub fn run_mods(
        &mut self,
        layers: Vec<Layer>,
        folders: Vec<(String, PathBuf)>,
    ) -> Vec<ModStatus> {
        let Some(store) = self.store.as_mut() else {
            return Vec::new();
        };
        let statuses = store.set_mods(layers, &self.kinds, &self.logic).to_vec();
        for e in statuses.iter().flat_map(|s| &s.errors) {
            log::error!("{e}");
        }
        self.mod_watchers = folders
            .into_iter()
            .map(|(id, folder)| {
                let watcher = SourceWatcher::new(&folder);
                (id, watcher)
            })
            .collect();
        statuses
    }

    /// The content root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The active content, absent while a batch is being parsed.
    pub fn store(&self) -> Option<&ContentStore> {
        self.store.as_ref()
    }

    /// Takes files a development tool just wrote, each with its new text, or `None` if
    /// removed, as a batch of their own: the next poll with no batch in flight submits it
    /// without the quiet period, and the watcher's later event for a file holding what was
    /// handed over is ignored (ENG-DATA, Hot reload).
    pub fn hand(&mut self, files: impl IntoIterator<Item = (String, Option<String>)>) {
        for (file, text) in files {
            // What the watcher collected for the file is older than what the tool wrote.
            self.pending.remove(&file);
            self.written.insert(file.clone(), text.clone());
            self.handed.insert(file, text);
        }
        if self.pending.is_empty() {
            self.window = BatchWindow::default();
        }
    }

    /// Scans for changes and, once a batch closes and no batch is in flight, submits it to
    /// a worker; handed files go first. Call once per frame.
    pub fn poll(&mut self, now: Instant, pool: &mut WorkerPool<()>) {
        if self.last_poll.is_none_or(|t| now >= t + POLL_INTERVAL) {
            self.last_poll = Some(now);
            let mods = self.mod_watchers.iter_mut().flat_map(|(id, w)| {
                w.poll()
                    .into_iter()
                    .map(move |(file, text)| (format!("mods/{id}/{file}"), text))
                    .collect::<Vec<_>>()
            });
            let changed: Vec<_> = self.watcher.poll().into_iter().chain(mods).collect();
            for (file, text) in changed {
                if self.written.remove(&file).is_some_and(|w| w == text) {
                    continue;
                }
                self.pending.insert(file, text);
                self.window.change(now);
            }
        }
        if self.store.is_none() || (self.handed.is_empty() && !self.window.close(now)) {
            return;
        }
        let Some(mut store) = self.store.take() else {
            return;
        };
        let files = if self.handed.is_empty() {
            std::mem::take(&mut self.pending)
        } else {
            std::mem::take(&mut self.handed)
        };
        let batch: Vec<(String, Option<String>)> = files.into_iter().collect();
        let (kinds, logic) = (self.kinds.clone(), self.logic.clone());
        let slot = self.applied.clone();
        pool.submit(
            JobClass::Urgent,
            move || {
                let report = store.reload(batch, &kinds, &logic);
                (store, report)
            },
            move |result, _: &mut ()| *slot.borrow_mut() = Some(result),
        );
    }

    /// The batch the worker pool's step 2 just applied, if any: the new content is active
    /// from here on, and its errors are logged.
    pub fn take_applied(&mut self) -> Option<ReloadReport> {
        let (store, report) = self.applied.borrow_mut().take()?;
        self.store = Some(store);
        for e in &report.errors {
            log::error!("{e}");
        }
        Some(report)
    }
}

/// The default bindings the content holds, or `None` if it has no `bindings` entry.
pub fn content_bindings(store: &ContentStore, registry: &ActionRegistry) -> Option<Bindings> {
    entry_bindings(store.entries(), registry)
}

/// The default bindings of the active content's `entries`, or `None` if none is a `bindings`
/// entry.
pub fn entry_bindings<'a>(
    entries: impl IntoIterator<Item = &'a Checked>,
    registry: &ActionRegistry,
) -> Option<Bindings> {
    let entries: Vec<_> = entries
        .into_iter()
        .filter(|c| c.entry.kind == BINDINGS_KIND)
        .map(|c| &c.entry)
        .collect();
    (!entries.is_empty()).then(|| collect_bindings(entries, registry))
}

/// Whether a reload batch changed or removed any `bindings` entry.
pub fn touches_bindings(report: &ReloadReport) -> bool {
    report
        .applied
        .iter()
        .chain(&report.removed)
        .any(|(kind, _)| kind == BINDINGS_KIND)
}

#[cfg(test)]
mod tests;
