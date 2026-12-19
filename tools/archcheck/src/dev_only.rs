//! Release builds link no development-only code: no editor (ENG-ARCH-046, ENG-GOAL-017), and
//! no diagnostics view, debug console, debug view, or egui (ENG-DIAG-013).

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use crate::workspace::{Decl, DepKind, Package, Workspace, cargo};

/// The facade crate.
pub const FACADE: &str = "mudwright";

/// The editor crate.
pub const EDITOR: &str = "mudwright-editor";

/// The feature of the facade, and of each game, that turns the editor on.
pub const EDITOR_FEATURE: &str = "editor";

/// The crate of the debug console, debug views, and diagnostics view.
pub const DEVTOOLS: &str = "mudwright-devtools";

/// The feature of the facade that turns the debug console and views on.
pub const DEVTOOLS_FEATURE: &str = "devtools";

/// The engine crates only a development build links, each with the one facade feature that
/// enables it.
pub const DEV_ONLY: [(&str, &str); 2] = [(EDITOR, EDITOR_FEATURE), (DEVTOOLS, DEVTOOLS_FEATURE)];

/// Third-party crates only development tools use, which a release build links nowhere:
/// egui (ADR-0029).
pub const DEV_ONLY_THIRD_PARTY: [&str; 1] = ["egui"];

/// Each development-only crate is only an optional dependency of the facade, enabled only by
/// its own facade feature (or a feature that turns that one on), which neither the facade nor
/// any game enables by default.
pub fn check_dev_only_features(ws: &Workspace) -> Vec<String> {
    DEV_ONLY
        .iter()
        .flat_map(|(krate, feature)| check_feature(ws, krate, feature))
        .collect()
}

fn check_feature(ws: &Workspace, krate: &str, feature: &str) -> Vec<String> {
    if ws.member_named(krate).is_none() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut facade_key = None;
    for (_, p) in ws.member_packages() {
        for d in p.declared.iter().filter(|d| d.name == krate) {
            if p.name != FACADE {
                out.push(format!("{} depends on {krate}; only {FACADE} may", p.name));
            } else if !d.optional || d.kind != DepKind::Normal {
                out.push(format!(
                    "{FACADE}: {krate} must be an optional normal dependency"
                ));
            } else {
                facade_key = Some(d.key.clone());
            }
        }
    }
    let facade = ws.member_named(FACADE).and_then(|id| ws.package(id));
    let (Some(facade), Some(key)) = (facade, facade_key) else {
        return out;
    };
    let enabling: BTreeSet<&str> = facade
        .features
        .iter()
        .filter(|(_, values)| {
            values.iter().any(|v| {
                *v == key || *v == format!("dep:{key}") || v.starts_with(&format!("{key}/"))
            })
        })
        .map(|(f, _)| f.as_str())
        .collect();
    if !enabling.contains(feature) {
        out.push(format!(
            "{FACADE}: feature `{feature}` doesn't enable {krate}"
        ));
    }
    for other in enabling.iter().filter(|f| **f != feature) {
        out.push(format!(
            "{FACADE}: feature `{other}` enables {krate}; only `{feature}` may"
        ));
    }
    // The facade's features that turn this one on, itself included.
    let reaching: BTreeSet<&str> = facade
        .features
        .keys()
        .map(String::as_str)
        .filter(|f| *f == feature || closure(facade, f).contains(feature))
        .collect();
    if closure(facade, "default").contains(feature) {
        out.push(format!("{FACADE}: the default features enable `{feature}`"));
    }
    for (_, game) in ws.member_packages().filter(|(_, p)| p.decl == Decl::Game) {
        for d in game
            .declared
            .iter()
            .filter(|d| d.name == FACADE && d.kind == DepKind::Normal)
        {
            if let Some(f) = d.features.iter().find(|f| reaching.contains(f.as_str())) {
                out.push(format!(
                    "{}: enables {FACADE}'s `{f}` feature always",
                    game.name
                ));
            }
            let defaults = closure(game, "default");
            let by_default = defaults.iter().find(|v| {
                reaching
                    .iter()
                    .any(|f| **v == format!("{}/{f}", d.key) || **v == format!("{}?/{f}", d.key))
            });
            if let Some(v) = by_default {
                let f = v.rsplit('/').next().unwrap_or(v);
                out.push(format!(
                    "{}: the default features enable {FACADE}'s `{f}` feature",
                    game.name
                ));
            }
        }
    }
    out
}

/// Every feature and feature value that `feature` of a package reaches.
fn closure(p: &Package, feature: &str) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut stack = vec![feature.to_owned()];
    while let Some(f) = stack.pop() {
        for v in p.features.get(&f).into_iter().flatten() {
            if seen.insert(v.clone()) && p.features.contains_key(v) {
                stack.push(v.clone());
            }
        }
    }
    seen
}

/// `cargo tree -p <game> -e normal`, with the game's default features and for every target,
/// shows no development-only crate and no egui. Without them, a release build holds no egui
/// symbols and nothing that registers console commands, debug views, or the console's action.
pub fn check_release_tree(manifest: &Path, game: &str) -> Vec<String> {
    let out = Command::new(cargo())
        .args(["tree", "--manifest-path"])
        .arg(manifest)
        .args([
            "-p", game, "-e", "normal", "--target", "all", "--prefix", "none",
        ])
        .output();
    match out {
        Err(e) => vec![format!("can't run cargo tree: {e}")],
        Ok(out) if !out.status.success() => {
            vec![format!(
                "cargo tree -p {game} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            )]
        }
        Ok(out) => {
            let tree = String::from_utf8_lossy(&out.stdout);
            let linked: BTreeSet<&str> = tree
                .lines()
                .filter_map(|l| l.split_whitespace().next())
                .collect();
            DEV_ONLY
                .iter()
                .map(|(krate, _)| *krate)
                .chain(DEV_ONLY_THIRD_PARTY)
                .filter(|krate| linked.contains(krate))
                .map(|krate| format!("the release build of {game} links {krate}"))
                .collect()
        }
    }
}
