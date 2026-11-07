//! Crates that parse untrusted input deny `unwrap` and `expect` (ENG-ARCH-043).

use std::collections::BTreeSet;

use crate::workspace::Workspace;

/// Crates that parse untrusted input as a whole. Crates that register an importer, and the
/// world crate's save-reading module, join this check with the milestones that build them
/// (`impl/deferred.toml`).
pub const UNTRUSTED_INPUT: [&str; 3] =
    ["mudwright-content", "mudwright-assets", "mudwright-terrain"];

/// The lints each of those crates denies.
pub const PANIC_LINTS: [&str; 2] = ["clippy::unwrap_used", "clippy::expect_used"];

/// Each crate in [`UNTRUSTED_INPUT`] that exists denies (or forbids) both [`PANIC_LINTS`] in
/// an inner attribute of its library root.
pub fn check_panic_lints(ws: &Workspace) -> Vec<String> {
    let mut out = Vec::new();
    for name in UNTRUSTED_INPUT {
        let Some(p) = ws.member_named(name).and_then(|id| ws.package(id)) else {
            continue;
        };
        let Some(src) = &p.lib_src else {
            out.push(format!(
                "{name}: has no library target to deny {PANIC_LINTS:?} in"
            ));
            continue;
        };
        let denied = match std::fs::read_to_string(src) {
            Ok(text) => denied_lints(&text),
            Err(e) => {
                out.push(format!("{name}: can't read {}: {e}", src.display()));
                continue;
            }
        };
        for lint in PANIC_LINTS.iter().filter(|l| !denied.contains(**l)) {
            out.push(format!("{name}: {} doesn't deny {lint}", src.display()));
        }
    }
    out
}

/// Lints named in `#![deny(…)]` and `#![forbid(…)]` attributes of a source file.
pub fn denied_lints(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let code: String = text
        .lines()
        .map(|l| l.split("//").next().unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n");
    let mut rest = code.as_str();
    while let Some(at) = rest.find("#![") {
        rest = &rest[at + 3..];
        let Some(end) = rest.find(']') else { break };
        let attr: String = rest[..end].chars().filter(|c| !c.is_whitespace()).collect();
        for level in ["deny(", "forbid("] {
            if let Some(list) = attr.strip_prefix(level).and_then(|a| a.strip_suffix(')')) {
                out.extend(list.split(',').filter(|l| !l.is_empty()).map(str::to_owned));
            }
        }
        rest = &rest[end..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // req: ENG-ARCH-043
    #[test]
    fn finds_denied_lints_in_inner_attributes() {
        let text = "//! Doc.\n#![deny(\n    clippy::unwrap_used,\n    clippy::expect_used, // why\n)]\n\
                    #![forbid(unsafe_code)]\n#[deny(clippy::panic)]\nfn f() {}\n";
        let lints = denied_lints(text);
        let expected = ["clippy::expect_used", "clippy::unwrap_used", "unsafe_code"];
        assert_eq!(
            lints.iter().map(String::as_str).collect::<Vec<_>>(),
            expected
        );
        assert!(denied_lints("// #![deny(clippy::unwrap_used)]\n").is_empty());
    }
}
