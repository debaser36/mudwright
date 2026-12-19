//! The checks over this workspace: what CI runs.

use std::path::Path;

use archcheck::{ECS, ECS_FREE, Workspace, check_workspace};

// req: ENG-ARCH-001, ENG-ARCH-011, ENG-ARCH-012, ENG-ARCH-037, ENG-ARCH-043, ENG-ARCH-046, ENG-DIAG-013, ENG-DIAG-022, ENG-DIAG-023, ENG-GOAL-001, ENG-GOAL-017
#[test]
fn this_workspace_passes_every_check() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let ws = Workspace::load(&manifest).expect("the workspace loads");
    assert!(
        ws.member_named("testgame").is_some(),
        "the test game is a member"
    );
    // The profiler check covers the test game's development and profiling builds.
    let testgame = ws
        .member_named("testgame")
        .and_then(|id| ws.package(id))
        .unwrap();
    for feature in archcheck::PROFILER_FEATURES {
        assert!(
            testgame.features.contains_key(feature),
            "the test game has the `{feature}` feature"
        );
    }
    // The ECS check skips crates that don't exist; all of them do.
    for name in ECS_FREE.iter().chain([&ECS]) {
        assert!(ws.member_named(name).is_some(), "{name} is a member");
    }
    let errors = check_workspace(&manifest).expect("the workspace loads for every target");
    assert!(
        errors.is_empty(),
        "workspace checks failed:\n{}",
        errors.join("\n")
    );
}

// req: ENG-ARCH-043
#[test]
fn the_crates_that_register_importers_are_found_and_forbid_unwrap_and_expect() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let ws = Workspace::load(&manifest).expect("the workspace loads");
    let importers = archcheck::importer_crates(&ws);
    for name in ["mudwright-physics", "mudwright-render", "mudwright-world"] {
        assert!(
            importers.contains(name),
            "{name} isn't found: {importers:?}"
        );
    }
    assert_eq!(archcheck::check_panic_lints(&ws), Vec::<String>::new());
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

// req: ENG-ARCH-012
#[test]
fn sdl_is_native_code_wrapped_by_the_platform_crate_alone() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let ws = Workspace::load(&manifest).expect("the workspace loads");
    let (sdl, _) = ws
        .packages
        .iter()
        .find(|(_, p)| p.name == "sdl3-sys")
        .expect("sdl3-sys is in the graph");
    assert_eq!(ws.package(sdl).unwrap().links.as_deref(), Some("SDL3"));
    let users: Vec<&str> = ws
        .member_packages()
        .filter(|(id, _)| ws.deps_of(id).iter().any(|(d, _)| d == sdl))
        .map(|(_, p)| p.name.as_str())
        .collect();
    assert_eq!(users, ["mudwright-platform"]);
}

// req: ENG-PHYS-002
#[test]
fn the_workspace_pins_rapier_and_parry_exactly() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let text = std::fs::read_to_string(manifest).expect("the workspace manifest reads");
    assert_eq!(archcheck::EXACT_PINS, ["rapier3d", "parry3d"]);
    assert_eq!(archcheck::check_pins(&text), Vec::<String>::new());
}
