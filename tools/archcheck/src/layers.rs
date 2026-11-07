//! Crate declarations and the layer rules (ENG-ARCH-001, ENG-ARCH-037).

use crate::workspace::{Decl, DepKind, Workspace};

/// The crates that must not depend on the ECS (ENG-ARCH-037).
pub const ECS_FREE: [&str; 4] = [
    "mudwright-render",
    "mudwright-audio",
    "mudwright-physics",
    "mudwright-ui",
];

/// The ECS crate.
pub const ECS: &str = "mudwright-ecs";

/// Every member declares itself; engine crates depend only on lower layers and never on a
/// game; nothing but a tool depends on a tool (ENG-ARCH-001).
pub fn check_layers(ws: &Workspace) -> Vec<String> {
    let mut out = Vec::new();
    for (id, p) in ws.member_packages() {
        match &p.decl {
            Decl::Missing => out.push(format!(
                "{}: no [package.metadata.mudwright] declaration (a layer, or kind = \"game\" or \"tool\")",
                p.name
            )),
            Decl::Tool if !p.dir.starts_with(ws.root.join("tools")) => out.push(format!(
                "{}: declares kind = \"tool\" outside tools/",
                p.name
            )),
            Decl::Invalid(why) => {
                out.push(format!("{}: invalid [package.metadata.mudwright]: {why}", p.name));
            }
            _ => {}
        }
        for (dep_id, kinds) in ws.deps_of(id) {
            if !ws.members.contains(dep_id) {
                continue;
            }
            let Some(dep) = ws.package(dep_id) else {
                continue;
            };
            let problem = match (&p.decl, &dep.decl) {
                (Decl::Layer(own), Decl::Layer(theirs)) if theirs >= own => {
                    Some(format!("layer {theirs}, not below its own layer {own}"))
                }
                (Decl::Layer(_), Decl::Game) => Some("a game crate".to_owned()),
                (Decl::Layer(_), Decl::Missing | Decl::Invalid(_)) => {
                    Some("an undeclared crate".to_owned())
                }
                (Decl::Layer(_) | Decl::Game, Decl::Tool) => Some("a tool crate".to_owned()),
                _ => None,
            };
            if let Some(problem) = problem {
                let kinds: Vec<&str> = kinds
                    .iter()
                    .map(|k| match k {
                        DepKind::Normal => "normal",
                        DepKind::Dev => "dev",
                        DepKind::Build => "build",
                    })
                    .collect();
                out.push(format!(
                    "{} depends on {} ({}), which is {problem}",
                    p.name,
                    dep.name,
                    kinds.join(", ")
                ));
            }
        }
    }
    out
}

/// Render, audio, physics, and the UI toolkit reach the ECS through no dependency of any
/// kind (ENG-ARCH-037).
pub fn check_ecs_free(ws: &Workspace) -> Vec<String> {
    let Some(ecs) = ws.member_named(ECS) else {
        // The ECS comes before all four crates (impl/plan.md), so one without it means the
        // ECS crate was renamed and this check would pass unnoticed.
        return ECS_FREE
            .iter()
            .filter(|name| ws.member_named(name).is_some())
            .map(|name| format!("{name} exists, but no {ECS} crate to check it against"))
            .collect();
    };
    ECS_FREE
        .iter()
        .filter_map(|name| ws.member_named(name).map(|id| (name, id)))
        .filter(|(_, id)| ws.reachable(id).contains(ecs))
        .map(|(name, _)| format!("{name} depends on {ECS}, directly or indirectly"))
        .collect()
}
