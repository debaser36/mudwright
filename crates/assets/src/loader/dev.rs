//! Development builds: assets cooked on demand from sources, and hot reload (ENG-ASSET,
//! Running from sources; Asset hot reload). Compiled out of release builds, which load
//! only from packages and watch no files (ENG-ASSET-013, ENG-ASSET-039).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use mudwright_core::{JobClass, WorkerPool};

use super::{Assets, Next, OwningHandle, Part, PartBytes, Priority, Slot, Stage, Token};
use crate::cooker::{CookResult, Cooker};
use crate::identity::{AssetId, AssetRef, LogicalPath};
use crate::kinds::KindRegistry;
use crate::package::{CookedAsset, KindId, KindMismatch, PackageStack};
use crate::rules::RULES_FILE;
use crate::source::{SourceRoot, Stamp, stamp};

/// A content root a development build runs from sources: the game's, or a mod's over it
/// (ENG-MOD, Mods in development builds).
#[derive(Debug, Clone)]
pub struct DevRoot {
    /// The mod's ID, or `None` for the game's root.
    pub mod_id: Option<String>,
    /// The root's sources.
    pub source: SourceRoot,
}

/// A source file: its root's place in load order, and its path relative to that root.
type FileKey = (usize, PathBuf);

/// A root with the stamps of its import rules files.
struct WatchedRoot {
    root: DevRoot,
    rules: Vec<(PathBuf, Stamp)>,
}

impl WatchedRoot {
    /// A message about one of the root's files, naming the mod it is in.
    fn message(&self, text: impl std::fmt::Display) -> String {
        match &self.root.mod_id {
            Some(id) => format!("mod `{id}`: {text}"),
            None => text.to_string(),
        }
    }
}

/// The development source of an [`Assets`].
pub(super) struct DevSource {
    /// The game's root, then the running mods' in load order.
    roots: Vec<WatchedRoot>,
    cache: PathBuf,
    /// Cook jobs that may run at once: half the workers, rounded down (ENG-ASSET-049).
    max_cooks: usize,
    running: usize,
    queue: VecDeque<FileKey>,
    queued: HashSet<FileKey>,
    reloading: HashSet<FileKey>,
    /// Failed assets a changed source retries, listed as reloaded once they load.
    retried: HashSet<AssetId>,
    /// Each file-level asset's source file: the last root's that has one.
    files: HashMap<AssetId, FileKey>,
    /// The cooked assets of every cooked file, by asset ID.
    results: HashMap<AssetId, Arc<CookedAsset>>,
    /// The references of each cooked asset, which are its dependencies, by name.
    references: HashMap<AssetId, Vec<AssetRef>>,
    /// Each source file's size and modification time, and the other files its cook read.
    stamps: HashMap<FileKey, Stamp>,
    reads: HashMap<FileKey, Vec<PathBuf>>,
    /// The stamps of other files cooks read.
    read_stamps: HashMap<FileKey, Stamp>,
    cooked: usize,
    peak: usize,
}

impl DevSource {
    /// Forgets that an asset is being retried; true if it was.
    pub(super) fn forget_retry(&mut self, id: AssetId) -> bool {
        self.retried.remove(&id)
    }

    /// Whether a mod's sources hold the file of an asset, whatever the packages hold.
    pub(super) fn mod_provides(&self, asset: &AssetRef) -> bool {
        self.files
            .get(&asset.path().id())
            .is_some_and(|&(root, _)| self.roots[root].root.mod_id.is_some())
    }
}

impl Assets {
    /// A development runtime: assets that no package holds are cooked on demand from the
    /// sources under `root`, through the cook cache in `cache`.
    pub fn with_sources(
        kinds: Arc<KindRegistry>,
        stack: Arc<PackageStack>,
        root: &Path,
        cache: &Path,
        workers: usize,
    ) -> Self {
        let game = DevRoot {
            mod_id: None,
            source: SourceRoot::folder(root),
        };
        Self::with_roots(kinds, stack, vec![game], cache, workers)
    }

    /// [`Self::with_sources`] over several content roots: the game's, then each running mod's
    /// in load order. A file of a later root replaces the earlier ones at its logical path,
    /// sub-assets included, and a mod's file also replaces a package's; one of another kind
    /// than the asset it would replace is left out and reported (ENG-ASSET, Packages).
    pub fn with_roots(
        kinds: Arc<KindRegistry>,
        stack: Arc<PackageStack>,
        roots: Vec<DevRoot>,
        cache: &Path,
        workers: usize,
    ) -> Self {
        let mut assets = Self::new(kinds, stack);
        let mut dev = DevSource {
            roots: Vec::new(),
            cache: cache.to_path_buf(),
            max_cooks: (workers / 2).max(1),
            running: 0,
            queue: VecDeque::new(),
            queued: HashSet::new(),
            reloading: HashSet::new(),
            retried: HashSet::new(),
            files: HashMap::new(),
            results: HashMap::new(),
            references: HashMap::new(),
            stamps: HashMap::new(),
            reads: HashMap::new(),
            read_stamps: HashMap::new(),
            cooked: 0,
            peak: 0,
        };
        // Map logical paths to source files, as the startup scan does.
        for (index, root) in roots.into_iter().enumerate() {
            for file in root.source.files() {
                let kind = file
                    .extension()
                    .and_then(|e| e.to_str())
                    .and_then(|e| assets.kinds.for_extension(e));
                let (Some(kind), Ok(path)) = (kind, LogicalPath::of_source(&file)) else {
                    continue;
                };
                if root.mod_id.is_some()
                    && let Some(replaced) = replaced(&assets, &dev, &path, kind.id())
                {
                    let replacing = (path.to_string(), root.source.location().to_path_buf());
                    log::error!(
                        "{}",
                        KindMismatch {
                            replacing,
                            replaced
                        }
                    );
                    continue;
                }
                let key = (index, file);
                dev.stamps.insert(key.clone(), root.source.stamp(&key.1));
                if let Some(earlier) = dev.files.insert(path.id(), key) {
                    dev.stamps.remove(&earlier);
                }
            }
            let rules = rules_stamp(&root.source);
            dev.roots.push(WatchedRoot { root, rules });
        }
        assets.dev = Some(dev);
        assets
    }

    /// Files cooked so far, not taken from the cache.
    pub fn cooked_count(&self) -> usize {
        self.dev.as_ref().map_or(0, |d| d.cooked)
    }

    /// The most cook jobs that ran at once.
    pub fn peak_cooks(&self) -> usize {
        self.dev.as_ref().map_or(0, |d| d.peak)
    }

    pub(super) fn request_dev(
        &mut self,
        asset: &AssetRef,
        priority: Priority,
        token: Rc<Token>,
    ) -> OwningHandle {
        let id = asset.id();
        let generation = self.next_generation;
        self.next_generation += 1;
        self.slots.insert(
            id,
            Slot {
                name: asset.to_string(),
                generation,
                token: Rc::downgrade(&token),
                priority,
                entry: None,
                base: Part::Loading,
                details: HashMap::new(),
                dependencies: Vec::new(),
                placeholder: false,
                jobs: Vec::new(),
                group: None,
                cooked: None,
                missing: false,
            },
        );
        // The kind is known from the source file's extension and the sub-asset's name before
        // any cook, so an asset that fails to cook uses the kind's placeholder, as in every
        // build.
        let placeholder = self
            .dev
            .as_ref()
            .and_then(|d| d.files.get(&asset.path().id()))
            .and_then(|(_, f)| f.extension().and_then(|e| e.to_str()))
            .and_then(|e| self.kinds.of_asset(e, asset.sub_asset()))
            .is_some_and(|k| k.placeholder);
        if let Some(slot) = self.slots.get_mut(&id) {
            slot.placeholder = placeholder;
        }
        let Some(dev) = self.dev.as_mut() else {
            return OwningHandle(token);
        };
        if dev.results.contains_key(&id) {
            self.start_cooked(id);
        } else {
            match dev.files.get(&asset.path().id()).cloned() {
                Some(file) => {
                    // Until the cook is done, the asset loads like any other: not ready.
                    if dev.queued.insert(file.clone()) {
                        dev.queue.push_back(file);
                    }
                }
                None => {
                    if let Some(slot) = self.slots.get_mut(&id) {
                        slot.base = Part::Failed(format!("the asset `{asset}` doesn't exist"));
                        slot.missing = true;
                    }
                }
            }
        }
        OwningHandle(token)
    }

    /// Starts loading a requested asset from its cooked result, and its dependencies.
    fn start_cooked(&mut self, id: AssetId) {
        let Some(cooked) = self.dev.as_ref().and_then(|d| d.results.get(&id)).cloned() else {
            return;
        };
        let placeholder = self.kinds.by_id(cooked.kind).is_some_and(|k| k.placeholder);
        let Some(slot) = self.slots.get_mut(&id) else {
            return;
        };
        slot.placeholder = placeholder;
        slot.cooked = Some(cooked.clone());
        let generation = slot.generation;
        let priority = slot.priority;
        let memory = self.kind_memory(Some(cooked.kind));
        self.outbox.push(Next {
            id,
            generation,
            stage: Stage::Load {
                part: 0,
                bytes: PartBytes::counted(
                    cooked.parts.first().cloned().unwrap_or_default(),
                    &memory,
                ),
                list: None,
                reload: false,
            },
        });
        // Every dependency is requested, cooking its file on demand if it has no result yet.
        let refs: Vec<AssetRef> = self
            .dev
            .as_ref()
            .and_then(|dev| dev.references.get(&id).cloned())
            .unwrap_or_default();
        let mut handles = Vec::new();
        for r in refs {
            handles.push(self.request(&r, priority));
        }
        if let Some(slot) = self.slots.get_mut(&id) {
            slot.dependencies.extend(handles);
        }
    }

    /// Submits queued cooks, at most half the workers at once. Cooks are long jobs, so the
    /// pool also keeps them, with the other long jobs, off one worker (ENG-PHYS-060).
    pub(super) fn submit_cooks(&mut self, pool: &mut WorkerPool<Assets>) {
        let urgent = self.slots.values().any(|s| s.priority == Priority::Urgent);
        let Some(dev) = self.dev.as_mut() else {
            return;
        };
        while dev.running < dev.max_cooks {
            let Some(file) = dev.queue.pop_front() else {
                break;
            };
            dev.running += 1;
            dev.peak = dev.peak.max(dev.running);
            let kinds = self.kinds.clone();
            let (root, cache) = (dev.roots[file.0].root.clone(), dev.cache.clone());
            let class = if urgent {
                JobClass::Urgent
            } else {
                JobClass::Background
            };
            let job_file = file.1.clone();
            pool.submit_long(
                class,
                move || {
                    let mut cooker = Cooker::of(&kinds, root.source).with_cache(&cache);
                    if let Some(id) = &root.mod_id {
                        cooker = cooker.with_namespace(id);
                    }
                    cooker.cook_one(&job_file)
                },
                move |result, assets: &mut Assets| assets.cook_done(&file, result),
            );
        }
    }

    fn cook_done(&mut self, file: &FileKey, result: Result<(CookResult, bool), String>) {
        let Some(dev) = self.dev.as_mut() else {
            return;
        };
        dev.running = dev.running.saturating_sub(1);
        dev.queued.remove(file);
        let reload = dev.reloading.remove(file);
        let result = match result {
            Ok((result, fresh)) => {
                dev.cooked += usize::from(fresh);
                result
            }
            Err(e) => {
                let e = dev.roots[file.0].message(e);
                // A failed cook: requested assets of the file fail; a reload keeps the
                // previous version. The error is logged once: by a failing asset that reports
                // it, else here.
                let failed: Vec<AssetId> = if reload {
                    Vec::new()
                } else {
                    self.slots
                        .iter()
                        .filter(|(_, s)| s.cooked.is_none() && s.entry.is_none())
                        .filter(|(_, s)| {
                            AssetRef::parse(&s.name)
                                .ok()
                                .and_then(|r| dev.files.get(&r.path().id()))
                                .is_some_and(|f| f == file)
                        })
                        .map(|(id, _)| *id)
                        .collect()
                };
                let reported = failed.iter().any(|id| {
                    self.slots
                        .get(id)
                        .is_some_and(|s| !s.placeholder || !self.reported.contains(id))
                });
                if !reported {
                    log::error!("{e}");
                }
                for id in failed {
                    self.fail(id, 0, e.clone());
                }
                return;
            }
        };
        for other in &result.other_files {
            let s = dev.roots[file.0].root.source.stamp(other);
            dev.read_stamps.insert((file.0, other.clone()), s);
        }
        dev.reads.insert(file.clone(), result.other_files.clone());
        let ids: Vec<AssetId> = result.assets.iter().map(|a| a.id).collect();
        for (name, r) in &result.references {
            dev.references
                .entry(AssetId::of(name))
                .or_default()
                .push(r.clone());
        }
        for id in &ids {
            if let Some(list) = dev.references.get_mut(id) {
                list.dedup();
            }
        }
        for asset in result.assets {
            dev.results.insert(asset.id, Arc::new(asset));
        }
        // Requested assets of this file start loading; on a reload, loaded ones load their
        // new version and failed ones are retried (ENG-ASSET-048).
        let waiting: Vec<AssetId> = self
            .slots
            .iter()
            .filter(|(id, _)| ids.contains(id))
            .map(|(id, _)| *id)
            .collect();
        for id in waiting {
            let Some(slot) = self.slots.get_mut(&id) else {
                continue;
            };
            let loaded = matches!(slot.base, Part::Loaded(..));
            if reload && loaded {
                let cooked = self.dev.as_ref().and_then(|d| d.results.get(&id)).cloned();
                if let Some(cooked) = cooked {
                    slot.cooked = Some(cooked.clone());
                    let memory = self.memory.get(&cooked.kind).cloned().unwrap_or_default();
                    self.outbox.push(Next {
                        id,
                        generation: slot.generation,
                        stage: Stage::Load {
                            part: 0,
                            bytes: PartBytes::counted(
                                cooked.parts.first().cloned().unwrap_or_default(),
                                &memory,
                            ),
                            list: None,
                            reload: true,
                        },
                    });
                }
            } else {
                if matches!(slot.base, Part::Failed(_))
                    && let Some(dev) = self.dev.as_mut()
                {
                    dev.retried.insert(id);
                }
                slot.base = Part::Loading;
                self.start_cooked(id);
            }
        }
        // Sub-assets a request named that the cook didn't produce don't exist.
        let missing: Vec<(AssetId, String)> = self
            .slots
            .iter()
            .filter(|(id, s)| {
                s.cooked.is_none()
                    && s.entry.is_none()
                    && matches!(s.base, Part::Loading)
                    && !self
                        .dev
                        .as_ref()
                        .is_some_and(|d| d.results.contains_key(id))
                    && AssetRef::parse(&s.name)
                        .ok()
                        .and_then(|r| self.dev.as_ref()?.files.get(&r.path().id()).cloned())
                        .is_some_and(|f| f == *file)
            })
            .map(|(id, s)| (*id, s.name.clone()))
            .collect();
        for (id, name) in missing {
            self.fail(id, 0, format!("the asset `{name}` doesn't exist"));
        }
    }

    /// The file watcher: finds changed source files, files their cooks read, and rules
    /// files, and cooks again those whose assets are loaded (ENG-ASSET, Asset hot reload).
    pub fn check_sources(&mut self) {
        let Some(dev) = self.dev.as_mut() else {
            return;
        };
        let mut changed: Vec<FileKey> = Vec::new();
        let rules_changed: Vec<bool> = dev
            .roots
            .iter_mut()
            .map(|r| {
                let now = rules_stamp(&r.root.source);
                let changed = now != r.rules;
                r.rules = now;
                if changed && let Err(e) = r.root.source.reopen() {
                    log::error!("{}", r.message(e));
                }
                changed
            })
            .collect();
        let files: Vec<FileKey> = dev.stamps.keys().cloned().collect();
        let stamp_of = |(root, file): &FileKey| dev.roots[*root].root.source.stamp(file);
        let reads_now: HashMap<FileKey, Stamp> = dev
            .read_stamps
            .keys()
            .map(|read| (read.clone(), stamp_of(read)))
            .collect();
        for file in files {
            let now = stamp_of(&file);
            let reads_changed = dev.reads.get(&file).is_some_and(|reads| {
                reads.iter().any(|r| {
                    let read = (file.0, r.clone());
                    reads_now.get(&read) != dev.read_stamps.get(&read)
                })
            });
            if dev.stamps.get(&file) != Some(&now) || reads_changed || rules_changed[file.0] {
                dev.stamps.insert(file.clone(), now);
                if now.1.is_none() {
                    log::error!(
                        "{}",
                        dev.roots[file.0].message(format_args!(
                            "the source file {} was deleted; the loaded version stays",
                            file.1.display()
                        ))
                    );
                    continue;
                }
                changed.push(file);
            }
        }
        dev.read_stamps = reads_now;
        for file in changed {
            let loaded = self.slots.values().any(|s| {
                AssetRef::parse(&s.name)
                    .ok()
                    .and_then(|r| self.dev.as_ref()?.files.get(&r.path().id()).cloned())
                    .is_some_and(|f| f == file)
            });
            let Some(dev) = self.dev.as_mut() else {
                return;
            };
            if !loaded {
                // An asset that isn't loaded isn't reloaded; the cache picks the change up.
                continue;
            }
            dev.reloading.insert(file.clone());
            if dev.queued.insert(file.clone()) {
                dev.queue.push_back(file);
            }
        }
    }
}

/// The asset a mod's file at `path` would replace, with the package or root that holds it, if
/// it is of another kind than `kind`.
fn replaced(
    assets: &Assets,
    dev: &DevSource,
    path: &LogicalPath,
    kind: KindId,
) -> Option<(String, PathBuf)> {
    if let Some((root, file)) = dev.files.get(&path.id()) {
        let ext = file.extension().and_then(|e| e.to_str())?;
        let earlier = assets.kinds.for_extension(ext)?.id();
        let location = dev.roots[*root].root.source.location();
        return (earlier != kind).then(|| (path.to_string(), location.to_path_buf()));
    }
    let (entry, package) = assets.stack.find(path.id())?;
    (entry.kind != kind).then(|| (entry.name.clone(), package.path().to_path_buf()))
}

/// The stamps of every rules file of a folder root. An archive's is its own, since a change to
/// it counts as a change to every file in it (ENG-MOD, What a mod is).
fn rules_stamp(source: &SourceRoot) -> Vec<(PathBuf, Stamp)> {
    match source {
        SourceRoot::Archive { archive, .. } => {
            vec![(archive.path().to_path_buf(), stamp(archive.path()))]
        }
        SourceRoot::Folder(_) => source
            .files()
            .into_iter()
            .filter(|f| f.file_name().is_some_and(|n| n == RULES_FILE))
            .map(|f| {
                let now = source.stamp(&f);
                (f, now)
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests;
