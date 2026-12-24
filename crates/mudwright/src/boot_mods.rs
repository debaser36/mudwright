//! Boot's mod cook in a release build (ENG-LOOP, Boot; ENG-MOD, Cooking mods): the cook runs
//! as a background job while Boot's frames run, with each mod's progress for the boot screen,
//! the player's skip, and Exit stopping it without waiting for it to finish.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use mudwright_assets::package::FORMAT_VERSION;
use mudwright_assets::{KindRegistry as AssetKinds, Package, PackageStack, asset_conflicts};
use mudwright_content::cooked::read_all;
use mudwright_content::{
    BINDINGS_KIND, BootCook, Checked, KindRegistry, LogicRegistry, ModCookSetup, ModList, ModSetup,
    ModState, cook_mod_list_until, executable_hash, find_mods,
};
use mudwright_core::{JobClass, WorkerPool};
use mudwright_screens::{BootView, ModProgress};

use crate::asset_kinds::register_engine_asset_kinds;

/// What the mod cook needs, owned, so it runs on a worker.
pub struct ModCookInputs {
    /// The shipped packages, whose content entries the job decodes for the mod cooker.
    pub shipped: Vec<PathBuf>,
    /// The content kinds.
    pub kinds: Arc<KindRegistry>,
    /// The query functions and effect types.
    pub logic: Arc<LogicRegistry>,
    /// The asset kinds.
    pub assets: Arc<AssetKinds>,
    /// The game build's identity, or `None` for the running executable's hash, which the job
    /// computes off the main thread.
    pub game_build: Option<u64>,
    /// The cache directory, which holds the mod cook record and the cooked packages.
    pub cache: PathBuf,
    /// The cook cache.
    pub cook_cache: PathBuf,
    /// The package and block format version, [`FORMAT_VERSION`] except in tests.
    pub format_version: u32,
}

/// What the worker and the main thread share.
#[derive(Default)]
struct Shared {
    /// The player starts without the mods still cooking.
    stop: AtomicBool,
    /// The game exits.
    quit: AtomicBool,
    progress: Mutex<Vec<ModProgress>>,
    /// The game's own `bindings` entries, once decoded.
    base_bindings: Mutex<Option<Vec<Checked>>>,
}

/// The mod list after the cook, which marks disabled and skipped mods, and the cook's result.
pub type ModCookDone = (ModList, BootCook);

/// Boot's mod cook, running on a worker.
pub struct BootMods {
    shared: Arc<Shared>,
    result: Rc<RefCell<Option<ModCookDone>>>,
}

impl BootMods {
    /// Starts the cook of `list`'s active mods as one long background job, which asks before
    /// each asset file whether the player skips, and in every step whether the game exits. The result
    /// arrives when the pool applies its results.
    pub fn start<C>(pool: &mut WorkerPool<C>, mut list: ModList, inputs: ModCookInputs) -> Self {
        let shared = Arc::new(Shared::default());
        let result = Rc::new(RefCell::new(None));
        let worker = shared.clone();
        let into = result.clone();
        let names: BTreeMap<String, String> = list
            .entries
            .iter()
            .filter_map(|e| Some((e.id.clone()?, e.manifest.as_ref()?.name.clone())))
            .collect();
        pool.submit_long(
            JobClass::Background,
            move || {
                let mut log = Vec::new();
                let mut shipped: Vec<Checked> = Vec::new();
                let quit = || worker.quit.load(Ordering::Relaxed);
                for path in &inputs.shipped {
                    if quit() {
                        break;
                    }
                    match Package::open(path)
                        .map_err(|e| e.to_string())
                        .and_then(|p| read_all(&p).map_err(|e| format!("{}: {e}", path.display())))
                    {
                        Ok(entries) => shipped.extend(entries),
                        Err(e) => {
                            log.push(format!("the mod cook can't read the game's entries: {e}"))
                        }
                    }
                }
                // The boot screen's skip needs the game's bindings while mods cook.
                let bindings = shipped.iter().filter(|c| c.entry.kind == BINDINGS_KIND);
                *worker
                    .base_bindings
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = Some(bindings.cloned().collect());
                let setup = ModCookSetup {
                    shipped: &shipped,
                    kinds: &inputs.kinds,
                    logic: &inputs.logic,
                    assets: &inputs.assets,
                    game_build: inputs.game_build.unwrap_or_else(|| executable_hash(&quit)),
                    cache: inputs.cache.clone(),
                    cook_cache: inputs.cook_cache.clone(),
                    format_version: inputs.format_version,
                };
                let progress = &worker.progress;
                let cook = cook_mod_list_until(
                    &mut list,
                    &setup,
                    &mut |id, done, total| {
                        let mut all = progress.lock().unwrap_or_else(PoisonError::into_inner);
                        match all.iter_mut().find(|p| p.id == id) {
                            Some(p) => (p.done, p.total) = (done, total),
                            None => all.push(ModProgress {
                                id: id.to_owned(),
                                name: names.get(id).map_or(id, String::as_str).to_owned(),
                                done,
                                total,
                            }),
                        }
                    },
                    &|| worker.stop.load(Ordering::Relaxed),
                    &quit,
                );
                log.extend(cook.log);
                (list, BootCook { log, ..cook })
            },
            move |done, _: &mut C| *into.borrow_mut() = Some(done),
        );
        Self { shared, result }
    }

    /// Each mod's progress so far, in the order their asset cooks started.
    pub fn progress(&self) -> Vec<ModProgress> {
        self.shared
            .progress
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// What the boot screen shows: each mod's progress, and whether the cook was asked to
    /// stop.
    pub fn view(&self) -> BootView {
        BootView {
            mods: self.progress(),
            skipping: self.shared.stop.load(Ordering::Relaxed),
        }
    }

    /// Takes the game's own `bindings` entries, once the job has decoded the shipped
    /// packages: the boot screen's input until the cook's content, with the mods', is active.
    pub fn take_base_bindings(&self) -> Option<Vec<Checked>> {
        self.shared
            .base_bindings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// The player starts without the mods still cooking (ENG-MOD-021): the mod whose assets are
    /// cooking and the later ones are skipped, and the cook ends after the file being cooked,
    /// with the content of the mods that run.
    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }

    /// The game exits (ENG-LOOP-052): the cook ends before the next file or mod, whatever step
    /// it is in, with no mod running.
    pub fn quit(&self) {
        self.shared.quit.store(true, Ordering::Relaxed);
    }

    /// Whether the cook has finished or stopped and its result was applied.
    pub fn finished(&self) -> bool {
        self.result.borrow().is_some()
    }

    /// Takes the result, once [`Self::finished`].
    pub fn take(&mut self) -> Option<ModCookDone> {
        self.result.borrow_mut().take()
    }
}

/// Boot's mod scan and the start of the mod cook in a release build (ENG-MOD-015, ENG-LOOP-033):
/// finds the mods in `mods/` under the user data directory and in the game's registered
/// directories, and cooks the active ones on a worker. The scan's warnings are logged.
pub fn start_at_boot<C>(
    pool: &mut WorkerPool<C>,
    mods: &ModSetup,
    user_data: &Path,
    shipped: &PackageStack,
    content: (Arc<KindRegistry>, Arc<LogicRegistry>),
    cache: &Path,
) -> BootMods {
    let found = find_mods(&ModSetup {
        user_data: user_data.to_path_buf(),
        ..mods.clone()
    });
    for line in &found.log {
        log::warn!("{line}");
    }
    let mut assets = AssetKinds::new();
    register_engine_asset_kinds(&mut assets);
    let inputs = ModCookInputs {
        shipped: (0..)
            .map_while(|i| shipped.package(i))
            .map(|p| p.path().to_path_buf())
            .collect(),
        kinds: content.0,
        logic: content.1,
        assets: Arc::new(assets),
        game_build: None,
        cache: cache.to_path_buf(),
        cook_cache: cache.to_path_buf(),
        format_version: FORMAT_VERSION,
    };
    BootMods::start(pool, found.list, inputs)
}

/// Takes a finished mod cook in: logs it and each mod's state for this run, logs the asset
/// conflicts between the running mods' packages and records them in the mod list
/// (ENG-MOD-014), and puts the packages on the package stack in load order (ENG-MOD-032).
/// Returns the run's mod list, which the mod list screen shows, and the active content: the
/// game's entries with the running mods applied.
pub fn take_in(done: ModCookDone, stack: &mut PackageStack) -> (ModList, Vec<Checked>) {
    let (mut list, cook) = done;
    for line in &cook.log {
        log::info!("{line}");
    }
    for e in &list.entries {
        if let (Some(id), ModState::Disabled | ModState::Skipped) = (&e.id, e.state) {
            log::warn!(
                "mod `{id}` doesn't run this run: {:?}, {:?}",
                e.state,
                e.errors
            );
        }
    }
    // A mod's package is named after the mod (`<id>.mwpk`).
    let mut opened = Vec::new();
    for path in &cook.packages {
        match Package::open(path) {
            Ok(package) => {
                let id = path.file_stem().map(|s| s.to_string_lossy().into_owned());
                opened.push((id.unwrap_or_default(), package));
            }
            Err(e) => log::error!("the mod package can't be opened: {e}"),
        }
    }
    let mods: Vec<(&str, &Package)> = opened.iter().map(|(id, p)| (id.as_str(), p)).collect();
    list.set_asset_conflicts(&asset_conflicts(&mods));
    for (_, package) in opened {
        for m in stack.push(package) {
            log::error!("{m}");
        }
    }
    (list, cook.content)
}

#[cfg(test)]
mod tests;
