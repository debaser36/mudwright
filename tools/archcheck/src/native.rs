//! Native code is wrapped once (ENG-ARCH-012).

use std::collections::{BTreeMap, BTreeSet};

use crate::workspace::{Decl, DepKind, Workspace};

/// The allowlist file, relative to the workspace root.
pub const ALLOWLIST: &str = "tools/archcheck/native-allowlist.toml";

/// Targets whose release graphs are checked: Linux and Windows on x86-64 (ENG-GOAL).
pub const RELEASE_TARGETS: [&str; 2] = ["x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc"];

/// The allowlist file: native build tools, and native-code crates that may be shared.
#[derive(Clone, Debug, Default)]
pub struct Allowlist {
    /// A crate with a build-dependency on one of these builds native code.
    pub tools: BTreeSet<String>,
    /// Native-code crates exempt from the check, each with the reason.
    pub shared: BTreeMap<String, String>,
}

impl Allowlist {
    /// Parses the allowlist file.
    pub fn parse(text: &str) -> Result<Allowlist, String> {
        let table: toml::Table = text
            .parse()
            .map_err(|e| format!("{ALLOWLIST} doesn't parse: {e}"))?;
        let tools = table
            .get("tools")
            .and_then(|t| t.as_array())
            .ok_or_else(|| format!("{ALLOWLIST} has no `tools` list"))?
            .iter()
            .map(|t| t.as_str().map(str::to_owned))
            .collect::<Option<_>>()
            .ok_or_else(|| format!("{ALLOWLIST}: `tools` holds a value that isn't a string"))?;
        let mut shared = BTreeMap::new();
        if let Some(table) = table.get("shared") {
            let table = table
                .as_table()
                .ok_or_else(|| format!("{ALLOWLIST}: `shared` isn't a table"))?;
            for (name, reason) in table {
                let reason = reason.as_str().ok_or_else(|| {
                    format!("{ALLOWLIST}: shared crate {name} needs a reason string")
                })?;
                shared.insert(name.clone(), reason.to_owned());
            }
        }
        Ok(Allowlist { tools, shared })
    }
}

/// In the release graph of `ws` (loaded for `target`), every third-party crate that builds
/// native code is a direct dependency of exactly one workspace crate, or of one third-party
/// binding that is itself a direct dependency of exactly one workspace crate, unless the
/// allowlist names it. A workspace crate that builds native code itself is its own wrapper.
pub fn check_native(ws: &Workspace, allow: &Allowlist, target: &str) -> Vec<String> {
    let release = |kinds: &BTreeSet<DepKind>| kinds.iter().any(|k| *k != DepKind::Dev);
    // The release graph: what engine and game crates reach through normal and build edges.
    let mut graph: BTreeSet<String> = ws
        .member_packages()
        .filter(|(_, p)| matches!(p.decl, Decl::Layer(_) | Decl::Game))
        .map(|(id, _)| id.to_owned())
        .collect();
    let mut stack: Vec<String> = graph.iter().cloned().collect();
    while let Some(id) = stack.pop() {
        for (dep, kinds) in ws.deps_of(&id) {
            if release(kinds) && graph.insert(dep.clone()) {
                stack.push(dep.clone());
            }
        }
    }
    let mut dependents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for id in &graph {
        for (dep, kinds) in ws.deps_of(id) {
            if release(kinds) {
                dependents
                    .entry(dep.as_str())
                    .or_default()
                    .push(id.as_str());
            }
        }
    }
    let name = |id: &str| ws.package(id).map_or(id.to_owned(), |p| p.name.clone());
    let users = |id: &str| dependents.get(id).cloned().unwrap_or_default();
    let mut out = Vec::new();
    for id in &graph {
        let Some(p) = ws.package(id) else { continue };
        if ws.members.contains(id) || allow.shared.contains_key(&p.name) {
            continue;
        }
        let builds_tool = ws.deps_of(id).iter().any(|(dep, kinds)| {
            kinds.contains(&DepKind::Build) && allow.tools.contains(&name(dep))
        });
        if p.links.is_none() && !builds_tool {
            continue;
        }
        let direct = users(id);
        let wrapped = match direct.as_slice() {
            [user] if ws.members.contains(*user) => true,
            [binding] => matches!(users(binding).as_slice(), [user] if ws.members.contains(*user)),
            _ => false,
        };
        if !wrapped {
            let mut chain: Vec<String> = direct.iter().map(|u| name(u)).collect();
            if let [binding] = direct.as_slice() {
                let outer: Vec<String> = users(binding).iter().map(|u| name(u)).collect();
                chain = vec![format!("{} (used by {})", chain[0], outer.join(", "))];
            }
            out.push(format!(
                "{target}: native-code crate {} is used by {}, not by exactly one wrapper; \
                 wrap it once or list it in {ALLOWLIST}",
                p.name,
                chain.join(", ")
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // req: ENG-ARCH-012
    #[test]
    fn parses_the_allowlist_file() {
        let allow = Allowlist::parse(
            "tools = [\"cc\", \"cmake\"]\n[shared]\nlibz-sys = \"compression, used by two decoders\"\n",
        )
        .expect("parses");
        assert_eq!(allow.tools.iter().collect::<Vec<_>>(), ["cc", "cmake"]);
        assert_eq!(
            allow.shared["libz-sys"],
            "compression, used by two decoders"
        );
        assert!(Allowlist::parse("").is_err());
        assert!(Allowlist::parse("tools = []\n[shared]\nx = 1\n").is_err());
    }
}
