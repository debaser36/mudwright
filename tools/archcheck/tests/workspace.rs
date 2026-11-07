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

// req: ENG-CORE-047
#[test]
fn glam_is_a_direct_dependency_of_core_only() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let ws = Workspace::load(&manifest).expect("the workspace loads");
    let declaring: Vec<&str> = ws
        .member_packages()
        .filter(|(_, p)| p.declared.iter().any(|d| d.name == archcheck::GLAM))
        .map(|(_, p)| p.name.as_str())
        .collect();
    assert_eq!(declaring, [archcheck::GLAM_OWNER]);
    assert_eq!(archcheck::check_glam(&ws), Vec::<String>::new());
}
