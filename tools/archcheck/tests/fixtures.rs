//! The checks over fixture workspaces that hold the crates they are about.

mod fixture;

use archcheck::{check_ecs_free, check_game_names, check_layers, check_panic_lints};
use fixture::Fixture;

// req: ENG-ARCH-001
#[test]
fn engine_crates_depend_only_on_lower_layers_of_every_kind() {
    let fx = Fixture::new("layers");
    fx.krate("core", "layer = 0", &[]);
    fx.krate("ecs", "layer = 1", &[("dependencies", "core")]);
    fx.krate("assets", "layer = 1", &[("dev-dependencies", "ecs")]);
    fx.krate(
        "world",
        "layer = 3",
        &[("build-dependencies", "ecs"), ("dependencies", "core")],
    );
    fx.krate("render", "layer = 2", &[("dev-dependencies", "world")]);
    fx.krate("game", "kind = \"game\"", &[("dependencies", "world")]);
    let errors = check_layers(&fx.load());
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(
        errors[0].starts_with(
            "assets depends on ecs (dev), which is layer 1, not below its own layer 1"
        )
    );
    assert!(errors[1].starts_with("render depends on world (dev), which is layer 3"));
}

// req: ENG-ARCH-001
#[test]
fn engine_crates_never_depend_on_games_or_tools() {
    let fx = Fixture::new("games-and-tools");
    fx.krate("game", "kind = \"game\"", &[("dependencies", "tool")]);
    fx.krate("tool", "kind = \"tool\"", &[]);
    fx.krate("core", "layer = 0", &[("dev-dependencies", "game")]);
    fx.krate("ecs", "layer = 1", &[("build-dependencies", "tool")]);
    let errors = check_layers(&fx.load());
    assert_eq!(errors.len(), 3, "{errors:?}");
    assert!(errors[0].starts_with("core depends on game (dev), which is a game crate"));
    assert!(errors[1].starts_with("ecs depends on tool (build), which is a tool crate"));
    assert!(errors[2].starts_with("game depends on tool (normal), which is a tool crate"));
}

// req: ENG-ARCH-001
#[test]
fn a_crate_without_a_declaration_fails() {
    let fx = Fixture::new("undeclared");
    fx.krate("plain", "", &[]);
    fx.krate("both", "layer = 1\nkind = \"game\"", &[]);
    fx.krate("odd", "kind = \"plugin\"", &[]);
    fx.krate("negative", "layer = -1", &[]);
    let errors = check_layers(&fx.load());
    assert_eq!(errors.len(), 4, "{errors:?}");
    assert!(errors[0].starts_with("both: invalid"), "{errors:?}");
    assert!(errors[1].starts_with("negative: invalid"), "{errors:?}");
    assert!(errors[2].starts_with("odd: invalid"), "{errors:?}");
    assert!(errors[3].starts_with("plain: no [package.metadata.mudwright] declaration"));
}

// req: ENG-ARCH-037
#[test]
fn render_audio_physics_and_ui_reach_no_ecs_by_any_kind() {
    let fx = Fixture::new("ecs-free");
    fx.krate("mudwright-core", "layer = 0", &[]);
    fx.krate(
        "mudwright-ecs",
        "layer = 1",
        &[("dependencies", "mudwright-core")],
    );
    fx.krate(
        "mudwright-helper",
        "layer = 1",
        &[("dependencies", "mudwright-ecs")],
    );
    fx.krate(
        "mudwright-render",
        "layer = 2",
        &[("dependencies", "mudwright-core")],
    );
    fx.krate(
        "mudwright-audio",
        "layer = 2",
        &[("dev-dependencies", "mudwright-helper")],
    );
    fx.krate(
        "mudwright-physics",
        "layer = 2",
        &[("build-dependencies", "mudwright-ecs")],
    );
    fx.krate(
        "mudwright-ui",
        "layer = 2",
        &[("dependencies", "mudwright-ecs")],
    );
    let errors = check_ecs_free(&fx.load());
    assert_eq!(
        errors,
        [
            "mudwright-audio depends on mudwright-ecs, directly or indirectly",
            "mudwright-physics depends on mudwright-ecs, directly or indirectly",
            "mudwright-ui depends on mudwright-ecs, directly or indirectly",
        ]
    );
}

// req: ENG-ARCH-043
#[test]
fn untrusted_input_crates_deny_unwrap_and_expect() {
    let fx = Fixture::new("panic-lints");
    for name in ["mudwright-content", "mudwright-assets", "mudwright-terrain"] {
        fx.krate(name, "layer = 1", &[]);
    }
    let deny = "#![deny(clippy::unwrap_used, clippy::expect_used)]\n";
    fx.file("crates/mudwright-content/src/lib.rs", deny);
    fx.file(
        "crates/mudwright-assets/src/lib.rs",
        "#![deny(clippy::unwrap_used)]\n",
    );
    let errors = check_panic_lints(&fx.load());
    assert_eq!(errors.len(), 3, "{errors:?}");
    assert!(
        errors[0].starts_with("mudwright-assets:") && errors[0].ends_with("clippy::expect_used")
    );
    assert!(
        errors[1].starts_with("mudwright-terrain:") && errors[1].ends_with("clippy::unwrap_used")
    );
    assert!(
        errors[2].starts_with("mudwright-terrain:") && errors[2].ends_with("clippy::expect_used")
    );

    // A commit adding an `unwrap` call to such a crate fails Clippy, as CI runs it.
    let clippy = [
        "clippy",
        "--quiet",
        "--workspace",
        "--offline",
        "--",
        "-D",
        "warnings",
    ];
    let (ok, stderr) = fx.cargo(&clippy);
    assert!(ok, "the fixture fails Clippy before the unwrap:\n{stderr}");
    let unwrap = "pub fn parse(s: &str) -> u32 { s.parse().unwrap() }\n";
    fx.file(
        "crates/mudwright-content/src/lib.rs",
        &format!("{deny}{unwrap}"),
    );
    let (ok, stderr) = fx.cargo(&clippy);
    assert!(!ok, "an unwrap in mudwright-content passes Clippy");
    assert!(stderr.contains("clippy::unwrap_used"), "{stderr}");
}

// req: ENG-GOAL-001
#[test]
fn engine_crates_name_no_game_in_features_or_cfg_flags() {
    let fx = Fixture::new("game-names");
    fx.krate(
        "mud-grave",
        "kind = \"game\"",
        &[("dependencies", "mudwright-core")],
    );
    fx.krate("mudwright-core", "layer = 0", &[]);
    fx.krate("mudwright-ecs", "layer = 1", &[]);
    fx.krate("mudwright-ui", "layer = 2", &[]);
    let core = "[package]\nname = \"mudwright-core\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
                [package.metadata.mudwright]\nlayer = 0\n\n[features]\nfast = []\nMud_Grave-hud = []\n";
    fx.file("crates/mudwright-core/Cargo.toml", core);
    fx.file(
        "crates/mudwright-ecs/src/lib.rs",
        "#[cfg(mud_grave)]\npub fn f() {}\n",
    );
    fx.file(
        "crates/mudwright-ui/build.rs",
        "fn main() { println!(\"cargo::rustc-cfg=for_mud_grave\"); }\n",
    );
    fx.file(
        "crates/mud-grave/src/lib.rs",
        "#[cfg(mud_grave)]\npub fn g() {}\n",
    );
    let errors = check_game_names(&fx.load());
    assert_eq!(errors.len(), 3, "{errors:?}");
    assert_eq!(
        errors[0],
        "mudwright-core: feature `Mud_Grave-hud` names game mud_grave"
    );
    assert!(
        errors[1].ends_with("lib.rs:1: cfg flag `mud_grave` names game mud_grave"),
        "{errors:?}"
    );
    assert!(
        errors[2].ends_with("build.rs:1: cfg flag `for_mud_grave` names game mud_grave"),
        "{errors:?}"
    );
}
