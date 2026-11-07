//! The checks over this workspace: what CI runs.

use std::path::Path;

use archcheck::{Workspace, check_workspace};

// req: ENG-ARCH-001, ENG-ARCH-011, ENG-ARCH-012, ENG-ARCH-037, ENG-ARCH-043, ENG-ARCH-046, ENG-GOAL-001, ENG-GOAL-017
#[test]
fn this_workspace_passes_every_check() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let ws = Workspace::load(&manifest).expect("the workspace loads");
    assert!(
        ws.member_named("testgame").is_some(),
        "the test game is a member"
    );
    let errors = check_workspace(&manifest).expect("the workspace loads for every target");
    assert!(
        errors.is_empty(),
        "workspace checks failed:\n{}",
        errors.join("\n")
    );
}
