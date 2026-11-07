//! Release builds link no editor code (ENG-ARCH-046, ENG-GOAL-017).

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

/// The editor crate is only an optional dependency of the facade, enabled only by the
/// facade's `editor` feature, which neither the facade nor any game enables by default.
pub fn check_editor_feature(ws: &Workspace) -> Vec<String> {
    if ws.member_named(EDITOR).is_none() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut facade_key = None;
    for (_, p) in ws.member_packages() {
        for d in p.declared.iter().filter(|d| d.name == EDITOR) {
            if p.name != FACADE {
                out.push(format!("{} depends on {EDITOR}; only {FACADE} may", p.name));
            } else if !d.optional || d.kind != DepKind::Normal {
                out.push(format!(
                    "{FACADE}: {EDITOR} must be an optional normal dependency"
                ));
            } else {
                facade_key = Some(d.key.clone());
            }
        }
    }
    let facade = ws.member_named(FACADE).and_then(|id| ws.package(id));
    if let (Some(facade), Some(key)) = (facade, facade_key) {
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
        if !enabling.contains(EDITOR_FEATURE) {
            out.push(format!(
                "{FACADE}: feature `{EDITOR_FEATURE}` doesn't enable {EDITOR}"
            ));
        }
        for other in enabling.iter().filter(|f| **f != EDITOR_FEATURE) {
            out.push(format!(
                "{FACADE}: feature `{other}` enables {EDITOR}; only `{EDITOR_FEATURE}` may"
            ));
        }
        if default_closure(facade).contains(EDITOR_FEATURE) {
            out.push(format!(
                "{FACADE}: the default features enable `{EDITOR_FEATURE}`"
            ));
        }
    }
    for (_, game) in ws.member_packages().filter(|(_, p)| p.decl == Decl::Game) {
        for d in game
            .declared
            .iter()
            .filter(|d| d.name == FACADE && d.kind == DepKind::Normal)
        {
            if d.features.iter().any(|f| f == EDITOR_FEATURE) {
                out.push(format!(
                    "{}: enables {FACADE}'s `{EDITOR_FEATURE}` feature always",
                    game.name
                ));
            }
            let by_default = default_closure(game).iter().any(|v| {
                *v == format!("{}/{EDITOR_FEATURE}", d.key)
                    || *v == format!("{}?/{EDITOR_FEATURE}", d.key)
            });
            if by_default {
                out.push(format!(
                    "{}: the default features enable {FACADE}'s `{EDITOR_FEATURE}` feature",
                    game.name
                ));
            }
        }
    }
    out
}

/// Every feature and feature value the `default` feature of a package reaches.
fn default_closure(p: &Package) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut stack = vec!["default".to_owned()];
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
/// shows no editor crate.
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
            if tree
                .lines()
                .any(|l| l.split_whitespace().next() == Some(EDITOR))
            {
                vec![format!("the release build of {game} links {EDITOR}")]
            } else {
                Vec::new()
            }
        }
    }
}
