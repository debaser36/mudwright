//! Development builds: assets cooked on demand from sources, and hot reload (ENG-ASSET,
//! Running from sources; Asset hot reload). Compiled out of release builds, which load
//! only from packages and watch no files (ENG-ASSET-013, ENG-ASSET-039).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;

use mudwright_core::{JobClass, WorkerPool};

use super::{Assets, Next, OwningHandle, Part, PartBytes, Priority, Slot, Stage, Token};
use crate::cooker::{CookResult, Cooker};
use crate::identity::{AssetId, AssetRef, LogicalPath};
use crate::kinds::KindRegistry;
use crate::package::{CookedAsset, PackageStack};
use crate::rules::RULES_FILE;

/// The development source of an [`Assets`].
pub(super) struct DevSource {
    root: PathBuf,
    cache: PathBuf,
    /// Cook jobs that may run at once: half the workers, rounded down (ENG-ASSET-049).
    max_cooks: usize,
    running: usize,
    queue: VecDeque<PathBuf>,
    queued: HashSet<PathBuf>,
    reloading: HashSet<PathBuf>,
    /// Failed assets a changed source retries, listed as reloaded once they load.
    retried: HashSet<AssetId>,
    /// Each file-level asset's source file.
    files: HashMap<AssetId, PathBuf>,
    /// The cooked assets of every cooked file, by asset ID.
    results: HashMap<AssetId, Arc<CookedAsset>>,
    /// The references of each cooked asset, which are its dependencies, by name.
    references: HashMap<AssetId, Vec<AssetRef>>,
    /// Each source file's size and modification time, and the other files its cook read.
    stamps: HashMap<PathBuf, (u64, Option<SystemTime>)>,
    reads: HashMap<PathBuf, Vec<PathBuf>>,
    /// The stamps of other files cooks read, and of the rules files.
    read_stamps: HashMap<PathBuf, (u64, Option<SystemTime>)>,
    rules: Vec<(PathBuf, (u64, Option<SystemTime>))>,
    cooked: usize,
    peak: usize,
}

impl DevSource {
    /// Forgets that an asset is being retried; true if it was.
    pub(super) fn forget_retry(&mut self, id: AssetId) -> bool {
        self.retried.remove(&id)
    }
}

fn stamp(path: &Path) -> (u64, Option<SystemTime>) {
    std::fs::metadata(path).map_or((0, None), |m| (m.len(), m.modified().ok()))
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
        let mut assets = Self::new(kinds, stack);
        let mut dev = DevSource {
            root: root.to_path_buf(),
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
            rules: rules_stamp(root),
            cooked: 0,
            peak: 0,
        };
        // Map logical paths to source files, as the startup scan does.
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let Ok(rel) = path.strip_prefix(root) else {
                    continue;
                };
                let known = rel
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| assets.kinds.for_extension(e).is_some());
                if known && let Ok(lp) = LogicalPath::of_source(rel) {
                    dev.files.insert(lp.id(), rel.to_path_buf());
                    dev.stamps.insert(rel.to_path_buf(), stamp(&path));
                }
            }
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
            },
        );
        // The kind is known from the source file's extension and the sub-asset's name before
        // any cook, so an asset that fails to cook uses the kind's placeholder, as in every
        // build.
        let placeholder = self
            .dev
            .as_ref()
            .and_then(|d| d.files.get(&asset.path().id()))
            .and_then(|f| f.extension().and_then(|e| e.to_str()))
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
            let (root, cache) = (dev.root.clone(), dev.cache.clone());
            let class = if urgent {
                JobClass::Urgent
            } else {
                JobClass::Background
            };
            let job_file = file.clone();
            pool.submit_long(
                class,
                move || {
                    Cooker::new(&kinds, &root)
                        .with_cache(&cache)
                        .cook_one(&job_file)
                },
                move |result, assets: &mut Assets| assets.cook_done(&file, result),
            );
        }
    }

    fn cook_done(&mut self, file: &Path, result: Result<(CookResult, bool), String>) {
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
            let s = stamp(&dev.root.join(other));
            dev.read_stamps.insert(other.clone(), s);
        }
        dev.reads
            .insert(file.to_path_buf(), result.other_files.clone());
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
                        .is_some_and(|f| f == file)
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
        let mut changed: Vec<PathBuf> = Vec::new();
        let files: Vec<PathBuf> = dev.stamps.keys().cloned().collect();
        let rules_now = rules_stamp(&dev.root);
        let rules_changed = rules_now != dev.rules;
        dev.rules = rules_now;
        let mut reads_now: HashMap<PathBuf, (u64, Option<SystemTime>)> = HashMap::new();
        for read in dev.read_stamps.keys() {
            reads_now.insert(read.clone(), stamp(&dev.root.join(read)));
        }
        for file in files {
            let now = stamp(&dev.root.join(&file));
            let reads_changed = dev.reads.get(&file).is_some_and(|reads| {
                reads
                    .iter()
                    .any(|r| reads_now.get(r) != dev.read_stamps.get(r))
            });
            if dev.stamps.get(&file) != Some(&now) || reads_changed || rules_changed {
                dev.stamps.insert(file.clone(), now);
                if now.1.is_none() {
                    log::error!(
                        "the source file {} was deleted; the loaded version stays",
                        file.display()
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

/// The combined stamp of every rules file under the root.
fn rules_stamp(root: &Path) -> Vec<(PathBuf, (u64, Option<SystemTime>))> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().is_some_and(|n| n == RULES_FILE) {
                out.push((path.clone(), stamp(&path)));
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests;
