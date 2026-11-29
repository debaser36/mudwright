//! Crates that parse untrusted input deny `unwrap` and `expect` (ENG-ARCH-043).

use std::collections::BTreeSet;
use std::path::Path;

use crate::games::rust_files;
use crate::workspace::{Decl, Workspace};

/// Crates that parse untrusted input: data content, cooked assets, and terrain sources, and
/// the world crate, whose save-reading module reads saves. Every crate that registers an
/// importer joins them (see [`importer_crates`]).
pub const UNTRUSTED_INPUT: [&str; 4] = [
    "mudwright-content",
    "mudwright-assets",
    "mudwright-terrain",
    "mudwright-world",
];

/// The lints each of those crates forbids. `forbid` rather than `deny`, so no `allow` in the
/// crate can switch them off again: Clippy rejects it. Test code may still unwrap, through
/// `allow-unwrap-in-tests` and `allow-expect-in-tests` in `clippy.toml`.
pub const PANIC_LINTS: [&str; 2] = ["clippy::unwrap_used", "clippy::expect_used"];

/// Each crate in [`UNTRUSTED_INPUT`] that exists, and each of [`importer_crates`], forbids both
/// [`PANIC_LINTS`] in an inner attribute of its library root (`.claude/rules/rust.md`).
pub fn check_panic_lints(ws: &Workspace) -> Vec<String> {
    let mut out = Vec::new();
    let mut names: BTreeSet<String> = UNTRUSTED_INPUT.map(str::to_owned).into();
    names.extend(importer_crates(ws));
    for name in &names {
        let Some(p) = ws.member_named(name).and_then(|id| ws.package(id)) else {
            continue;
        };
        let Some(src) = &p.lib_src else {
            out.push(format!(
                "{name}: has no library target to forbid {PANIC_LINTS:?} in"
            ));
            continue;
        };
        let forbidden = match std::fs::read_to_string(src) {
            Ok(text) => forbidden_lints(&text),
            Err(e) => {
                out.push(format!("{name}: can't read {}: {e}", src.display()));
                continue;
            }
        };
        for lint in PANIC_LINTS.iter().filter(|l| !forbidden.contains(**l)) {
            out.push(format!("{name}: {} doesn't forbid {lint}", src.display()));
        }
    }
    out
}

/// The engine crates that register an importer: those whose code makes an `AssetKind`, the
/// asset kind that carries a cook function and a load function (ENG-ASSET, Asset kinds). Test
/// code doesn't count: the `tests` directory, and files named `tests.rs`, `*_tests.rs`, or
/// `testkit.rs`. A test module written inline in another file does, which errs on the strict
/// side.
pub fn importer_crates(ws: &Workspace) -> BTreeSet<String> {
    ws.member_packages()
        .filter(|(_, p)| matches!(p.decl, Decl::Layer(_)))
        .filter(|(_, p)| {
            let mut files = Vec::new();
            rust_files(&p.dir.join("src"), &mut files);
            files
                .iter()
                .filter(|f| !is_test_file(f))
                .any(|f| std::fs::read_to_string(f).is_ok_and(|text| makes_asset_kind(&text)))
        })
        .map(|(_, p)| p.name.clone())
        .collect()
}

fn is_test_file(path: &Path) -> bool {
    let name = path
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    name == "tests" || name == "testkit" || name.ends_with("_tests")
}

/// Whether code outside comments makes an `AssetKind`: a struct literal of it, or a function
/// that returns one. The struct's declaration and its `impl` blocks don't.
pub fn makes_asset_kind(text: &str) -> bool {
    const NAME: &str = "AssetKind";
    let code = strip_comments(text);
    code.match_indices(NAME).any(|(at, _)| {
        let before = code[..at].trim_end();
        let after = code[at + NAME.len()..].trim_start();
        let whole = !code[..at]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_');
        whole
            && after.starts_with('{')
            && !["struct", "impl", "for"]
                .iter()
                .any(|w| before.ends_with(w))
    })
}

/// Lints named in `#![forbid(…)]` attributes of a source file, outside comments.
pub fn forbidden_lints(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let code = strip_comments(text);
    let mut rest = code.as_str();
    while let Some(at) = rest.find("#![") {
        rest = &rest[at + 3..];
        let Some(end) = rest.find(']') else { break };
        let attr: String = rest[..end].chars().filter(|c| !c.is_whitespace()).collect();
        if let Some(list) = attr
            .strip_prefix("forbid(")
            .and_then(|a| a.strip_suffix(')'))
        {
            out.extend(list.split(',').filter(|l| !l.is_empty()).map(str::to_owned));
        }
        rest = &rest[end..];
    }
    out
}

/// The text with line comments and (nested) block comments removed.
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut depth = 0usize;
    while let Some(c) = chars.next() {
        match (c, chars.peek().copied()) {
            ('/', Some('*')) => {
                chars.next();
                depth += 1;
            }
            ('*', Some('/')) if depth > 0 => {
                chars.next();
                depth -= 1;
            }
            ('/', Some('/')) if depth == 0 => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // req: ENG-ARCH-043
    #[test]
    fn finds_forbidden_lints_in_inner_attributes() {
        let text = "//! Doc.\n#![forbid(\n    clippy::unwrap_used,\n    clippy::expect_used, // why\n)]\n\
                    #![forbid(unsafe_code)]\n#![deny(clippy::panic)]\n#[forbid(clippy::todo)]\nfn f() {}\n";
        let lints = forbidden_lints(text);
        let expected = ["clippy::expect_used", "clippy::unwrap_used", "unsafe_code"];
        assert_eq!(
            lints.iter().map(String::as_str).collect::<Vec<_>>(),
            expected
        );
        assert!(forbidden_lints("// #![forbid(clippy::unwrap_used)]\n").is_empty());
        assert!(
            forbidden_lints("/* a /* nested */ #![forbid(clippy::unwrap_used)] */\n").is_empty()
        );
    }
    // req: ENG-ARCH-043
    #[test]
    fn a_crate_registers_an_importer_where_its_code_makes_an_asset_kind() {
        assert!(makes_asset_kind(
            "fn k() -> AssetKind {\n    AssetKind { name }\n}\n"
        ));
        assert!(makes_asset_kind(
            "let k = mudwright_assets::AssetKind{ name };"
        ));
        assert!(!makes_asset_kind(
            "pub struct AssetKind {\n}\nimpl AssetKind {}\n"
        ));
        assert!(!makes_asset_kind("impl std::fmt::Debug for AssetKind {}\n"));
        assert!(!makes_asset_kind(
            "// AssetKind { name }\nfn f(k: &AssetKind) {}\n"
        ));
        assert!(!makes_asset_kind("let k = TestAssetKind { name };"));
    }
}
