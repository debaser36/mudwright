//! Mods in a development build (ENG-MOD, Mods in development builds): the active mods of the
//! stored mod list, or of the `--mods` run list, run from sources over the game's content,
//! with no mod cook.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use mudwright_content::{
    ModForm, ModList, ModSetup, ModState, find_mods, find_mods_for_run, mod_layers,
};

use crate::content::DevContent;

/// The content roots a development build's assets cook from on demand: the game's at `game`,
/// then each mod [`run_dev_mods`] left running, in load order (ENG-MOD, Mods in development
/// builds), for [`mudwright_assets::Assets::with_roots`]. A mod whose sources can't be read is
/// logged and left out.
#[cfg(debug_assertions)]
pub fn dev_roots(game: &Path, list: &ModList) -> Vec<mudwright_assets::DevRoot> {
    use mudwright_assets::{DevRoot, SourceRoot};
    let mut roots = vec![DevRoot {
        mod_id: None,
        source: SourceRoot::folder(game),
    }];
    for (id, source) in mudwright_content::mod_sources(list) {
        match source {
            Ok(source) => roots.push(DevRoot {
                mod_id: Some(id),
                source,
            }),
            Err(e) => log::error!("mod `{id}`: its assets can't be read: {e}"),
        }
    }
    roots
}

/// The command-line option that replaces the mod list for one run: `--mods <id>,<id>,…`.
pub const MODS_OPTION: &str = "--mods";

/// What the command line says about the run's mod list.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ModsOption {
    /// The run list's mod IDs in load order, when `--mods` was given.
    pub ids: Option<Vec<String>>,
    /// Why the option was ignored, to log once the log is open.
    pub error: Option<String>,
}

/// Takes `--mods <id>,<id>,…` out of the arguments. Empty IDs are dropped, so `--mods ""`
/// runs no mods; `--mods` without a value is ignored with an error.
pub fn take_mods_option(args: Vec<OsString>) -> (ModsOption, Vec<OsString>) {
    let mut option = ModsOption::default();
    let mut rest = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg != MODS_OPTION {
            rest.push(arg);
            continue;
        }
        match args.next().and_then(|v| v.into_string().ok()) {
            Some(list) => {
                option.ids = Some(
                    list.split(',')
                        .map(str::trim)
                        .filter(|id| !id.is_empty())
                        .map(str::to_owned)
                        .collect(),
                );
            }
            None => {
                option.error = Some(format!(
                    "ignored `{MODS_OPTION}`: it needs a list of mod IDs, such as `{MODS_OPTION} a,b`"
                ));
            }
        }
    }
    (option, rest)
}

/// Finds the mods for a development build: the run list's, which leaves the stored list
/// alone (ENG-MOD-027), or the stored list's. Logs the scan's warnings and errors.
pub fn find_dev_mods(mods: &ModSetup, user_data: &Path, run_list: Option<&[String]>) -> ModList {
    let setup = ModSetup {
        user_data: user_data.to_path_buf(),
        ..mods.clone()
    };
    let found = match run_list {
        Some(ids) => find_mods_for_run(&setup, ids),
        None => find_mods(&setup),
    };
    for line in &found.log {
        log::warn!("{line}");
    }
    for line in &found.errors {
        log::error!("{line}");
    }
    found.list
}

/// Runs the list's ready mods from sources over the game's content in `content`, watching
/// the folder mods (ENG-MOD-026), and marks the mods with invalid content disabled in the
/// list. Logs the mods that run and the ones that don't.
pub fn run_dev_mods(list: &mut ModList, content: &mut DevContent) {
    let layers = mod_layers(list);
    let folders: Vec<(String, PathBuf)> = list
        .entries
        .iter()
        .filter(|e| e.state == ModState::Ready && e.form == Some(ModForm::Folder))
        .filter_map(|e| Some((e.id.clone()?, e.location.clone()?)))
        .collect();
    let statuses = content.run_mods(layers, folders);
    list.apply_validation(&statuses);
    list.set_conflicts(content.store().map_or(&[], |s| s.conflicts()));
    for c in list.conflicts() {
        log::info!("{c}");
    }
    let running = list.ready();
    if !running.is_empty() {
        log::info!("mods running from sources: {}", running.join(", "));
    }
    for e in &list.entries {
        if let (Some(id), ModState::Disabled) = (&e.id, e.state) {
            log::warn!("mod `{id}` doesn't run this run: {:?}", e.errors);
        }
    }
}

#[cfg(test)]
mod tests;
