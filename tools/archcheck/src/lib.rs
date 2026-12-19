//! Workspace checks that ENG-ARCH and ENG-GOAL require of CI: crate declarations and layers
//! (ENG-ARCH-001, ENG-ARCH-037), panic strategy (ENG-ARCH-011), panic lints in crates that
//! parse untrusted input (ENG-ARCH-043), native code wrapped once (ENG-ARCH-012), no editor,
//! debug console, or egui in release builds (ENG-ARCH-046, ENG-DIAG-013), no game names in
//! engine crates (ENG-GOAL-001), glam in the core crate only (ENG-CORE-047), and exact pins
//! of the physics library (ENG-PHYS-002).
//!
//! The checks run as tests: `tests/workspace.rs` checks this workspace, so `just gate` and CI
//! run them with every other test.

mod dev_only;
mod games;
mod layers;
mod lints;
mod math;
mod native;
mod pins;
mod profiler;
mod profiles;
mod workspace;

use std::path::Path;

pub use dev_only::{
    DEV_ONLY, DEV_ONLY_THIRD_PARTY, DEVTOOLS, DEVTOOLS_FEATURE, EDITOR, EDITOR_FEATURE, FACADE,
    check_dev_only_features, check_release_tree,
};
pub use games::{cfg_names, check_game_names};
pub use layers::{ECS, ECS_FREE, check_ecs_free, check_layers};
pub use lints::{
    PANIC_LINTS, UNTRUSTED_INPUT, check_panic_lints, forbidden_lints, importer_crates,
    makes_asset_kind,
};
pub use math::{GLAM, GLAM_OWNER, check_glam};
pub use native::{ALLOWLIST, Allowlist, RELEASE_TARGETS, check_native};
pub use pins::{EXACT_PINS, check_pins};
pub use profiler::{
    PROFILER_FEATURES, TRACY_FORBIDDEN, TRACY_REQUIRED, check_profiler_features,
    check_release_profiler,
};
pub use profiles::{check_build_commands, check_config_profiles, check_profiles, panic_strategies};
pub use workspace::{Decl, DeclaredDep, DepKind, Package, Workspace};

/// Every check over the workspace whose root manifest is `manifest`: [`check_all`], the
/// native-code check for each of [`RELEASE_TARGETS`] with the workspace's allowlist file, and
/// the release dependency tree of each game. Returns one message per violation.
pub fn check_workspace(manifest: &Path) -> Result<Vec<String>, String> {
    let ws = Workspace::load(manifest)?;
    let mut out = check_all(&ws);
    out.extend(check_dev_only_features(&ws));
    let allow = Allowlist::parse(&read(&ws.root.join(ALLOWLIST), &mut out))?;
    for target in RELEASE_TARGETS {
        out.extend(check_native(
            &Workspace::load_for(manifest, Some(target))?,
            &allow,
            target,
        ));
    }
    for (_, game) in ws.member_packages().filter(|(_, p)| p.decl == Decl::Game) {
        out.extend(check_release_tree(manifest, &game.name));
        out.extend(check_release_profiler(manifest, &game.name));
        let features = game.features.keys().cloned().collect();
        out.extend(check_profiler_features(manifest, &game.name, &features));
    }
    Ok(out)
}

/// Every check over a loaded workspace, including its root manifest, `justfile`, and CI
/// workflows. Returns one message per violation.
pub fn check_all(ws: &Workspace) -> Vec<String> {
    let mut out = check_layers(ws);
    out.extend(check_ecs_free(ws));
    out.extend(check_panic_lints(ws));
    out.extend(check_game_names(ws));
    out.extend(check_glam(ws));
    let manifest = read(&ws.root.join("Cargo.toml"), &mut out);
    out.extend(check_profiles(&manifest));
    out.extend(check_pins(&manifest));
    for config in [".cargo/config.toml", ".cargo/config"] {
        if let Ok(text) = std::fs::read_to_string(ws.root.join(config)) {
            out.extend(check_config_profiles(config, &text));
        }
    }
    for file in command_files(&ws.root) {
        let text = read(&file, &mut out);
        let label = file
            .strip_prefix(&ws.root)
            .unwrap_or(&file)
            .display()
            .to_string();
        out.extend(check_build_commands(&manifest, &label, &text));
    }
    out
}

/// The `justfile` and the CI workflow files of a workspace.
fn command_files(root: &Path) -> Vec<std::path::PathBuf> {
    let mut files = vec![root.join("justfile")];
    if let Ok(entries) = std::fs::read_dir(root.join(".github/workflows")) {
        let mut workflows: Vec<_> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|e| e == "yml" || e == "yaml"))
            .collect();
        workflows.sort();
        files.extend(workflows);
    }
    files.retain(|f| f.exists());
    files
}

fn read(path: &Path, errors: &mut Vec<String>) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| {
        errors.push(format!("can't read {}: {e}", path.display()));
        String::new()
    })
}
