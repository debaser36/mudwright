//! Only the core crate depends on glam (ENG-CORE-047, ADR-0034).

use crate::workspace::{DepKind, Workspace};

/// The math library.
pub const GLAM: &str = "glam";

/// The one crate that may depend on [`GLAM`].
pub const GLAM_OWNER: &str = "mudwright-core";

/// No member other than [`GLAM_OWNER`] declares glam as a direct dependency of any kind,
/// renamed or not.
pub fn check_glam(ws: &Workspace) -> Vec<String> {
    let mut out = Vec::new();
    for (_, p) in ws.member_packages().filter(|(_, p)| p.name != GLAM_OWNER) {
        for d in p.declared.iter().filter(|d| d.name == GLAM) {
            let kind = match d.kind {
                DepKind::Normal => "normal",
                DepKind::Dev => "dev",
                DepKind::Build => "build",
            };
            out.push(format!(
                "{} depends on {GLAM} ({kind}); only {GLAM_OWNER} may, the others use its re-exports",
                p.name
            ));
        }
    }
    out
}
