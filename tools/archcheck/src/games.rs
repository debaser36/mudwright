//! Engine crates name no game in a feature or `cfg` flag (ENG-GOAL-001).

use std::path::{Path, PathBuf};

use crate::workspace::{Decl, Workspace};

/// No engine crate has a feature, or a `cfg` flag in its sources, whose name contains the
/// name of a game crate.
pub fn check_game_names(ws: &Workspace) -> Vec<String> {
    let games: Vec<String> = ws
        .member_packages()
        .filter(|(_, p)| p.decl == Decl::Game)
        .map(|(_, p)| normalize(&p.name))
        .collect();
    let mut out = Vec::new();
    for (_, p) in ws
        .member_packages()
        .filter(|(_, p)| matches!(p.decl, Decl::Layer(_)))
    {
        for feature in p.features.keys() {
            if let Some(game) = games
                .iter()
                .find(|g| normalize(feature).contains(g.as_str()))
            {
                out.push(format!("{}: feature `{feature}` names game {game}", p.name));
            }
        }
        let mut files = Vec::new();
        rust_files(&p.dir, &mut files);
        for file in files {
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            for (line, name) in cfg_names(&text) {
                if let Some(game) = games.iter().find(|g| normalize(&name).contains(g.as_str())) {
                    out.push(format!(
                        "{}:{line}: cfg flag `{name}` names game {game}",
                        file.display()
                    ));
                }
            }
        }
    }
    out
}

/// Lowercase with `-` as `_`, so `Mud-Grave` and `mud_grave` match.
fn normalize(name: &str) -> String {
    name.to_lowercase().replace('-', "_")
}

/// Every `.rs` file under `dir`, skipping `target` directories.
pub(crate) fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n != "target") {
                rust_files(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Identifiers and string contents inside `cfg(…)`, `cfg!(…)`, and `cfg_attr(…)`, plus flags
/// a build script sets with `rustc-cfg=` or declares with `rustc-check-cfg=`, each with its
/// line number.
pub fn cfg_names(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for marker in ["cfg(", "cfg!(", "cfg_attr("] {
        let mut from = 0;
        while let Some(at) = text[from..].find(marker) {
            let start = from + at;
            from = start + marker.len();
            let preceded_by_ident = text[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_');
            if preceded_by_ident {
                continue;
            }
            let body = balanced(&text[from..]);
            let line = text[..start].matches('\n').count() + 1;
            out.extend(words(body).into_iter().map(|w| (line, w)));
        }
    }
    for marker in ["rustc-cfg=", "rustc-check-cfg="] {
        for (n, l) in text.lines().enumerate() {
            if let Some(at) = l.find(marker) {
                out.extend(
                    words(&l[at + marker.len()..])
                        .into_iter()
                        .map(|w| (n + 1, w)),
                );
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The text up to the parenthesis that closes an already opened one.
fn balanced(text: &str) -> &str {
    let mut depth = 1;
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return &text[..i];
                }
            }
            _ => {}
        }
    }
    text
}

/// Identifiers and the contents of string literals in a piece of code.
fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (i, part) in text.split('"').enumerate() {
        if i % 2 == 1 {
            out.push(part.to_owned());
        } else {
            out.extend(
                part.split(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .filter(|w| !w.is_empty())
                    .map(str::to_owned),
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // req: ENG-GOAL-001
    #[test]
    fn finds_names_in_cfg_flags_and_build_scripts() {
        let text = "#[cfg(all(unix, feature = \"fast-path\"))]\nfn a() {}\n\
                    #[cfg_attr(mud_grave, inline)]\nfn b() { if cfg!(test) {} }\n\
                    fn c() { println!(\"cargo::rustc-cfg=special_mode\"); }\nfn mycfg(x: u8) {}\n";
        let names: Vec<String> = cfg_names(text).into_iter().map(|(_, w)| w).collect();
        for expected in [
            "unix",
            "feature",
            "fast-path",
            "mud_grave",
            "inline",
            "test",
            "special_mode",
        ] {
            assert!(
                names.contains(&expected.to_owned()),
                "{expected} missing from {names:?}"
            );
        }
        assert!(!names.contains(&"x".to_owned()), "{names:?}");
        assert_eq!(
            cfg_names("\n#[cfg(mudgrave)]")[0],
            (2, "mudgrave".to_owned())
        );
    }
}
