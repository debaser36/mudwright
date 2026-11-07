//! Crates that parse untrusted input deny `unwrap` and `expect` (ENG-ARCH-043).

use std::collections::BTreeSet;

use crate::workspace::Workspace;

/// Crates that parse untrusted input as a whole. Crates that register an importer, and the
/// world crate's save-reading module, join this check with the milestones that build them
/// (`impl/deferred.toml`).
pub const UNTRUSTED_INPUT: [&str; 3] =
    ["mudwright-content", "mudwright-assets", "mudwright-terrain"];

/// The lints each of those crates forbids. `forbid` rather than `deny`, so no `allow` in the
/// crate can switch them off again: Clippy rejects it. Test code may still unwrap, through
/// `allow-unwrap-in-tests` and `allow-expect-in-tests` in `clippy.toml`.
pub const PANIC_LINTS: [&str; 2] = ["clippy::unwrap_used", "clippy::expect_used"];

/// Each crate in [`UNTRUSTED_INPUT`] that exists forbids both [`PANIC_LINTS`] in an inner
/// attribute of its library root (`.claude/rules/rust.md`).
pub fn check_panic_lints(ws: &Workspace) -> Vec<String> {
    let mut out = Vec::new();
    for name in UNTRUSTED_INPUT {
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
}
