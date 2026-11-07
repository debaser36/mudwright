//! The checks over this workspace: what CI runs.

use std::path::Path;

use archcheck::{Workspace, check_all};

// req: ENG-ARCH-001, ENG-ARCH-011, ENG-ARCH-037, ENG-ARCH-043, ENG-GOAL-001
#[test]
fn this_workspace_passes_every_check() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let ws = Workspace::load(&manifest).expect("the workspace loads");
    assert!(
        ws.member_named("testgame").is_some(),
        "the test game is a member"
    );
    let errors = check_all(&ws);
    assert!(
        errors.is_empty(),
        "workspace checks failed:\n{}",
        errors.join("\n")
    );
}
