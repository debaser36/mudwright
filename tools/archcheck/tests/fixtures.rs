//! The checks over fixture workspaces that hold the crates they are about.

mod fixture;

use archcheck::{
    Allowlist, RELEASE_TARGETS, check_dev_only_features, check_ecs_free, check_game_names,
    check_glam, check_layers, check_native, check_panic_lints, check_release_tree,
};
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
    fx.krate("game", "kind = \"game\"", &[("dependencies", "tools/tool")]);
    fx.tool("tool", &[]);
    fx.krate("core", "layer = 0", &[("dev-dependencies", "game")]);
    fx.krate("ecs", "layer = 1", &[("build-dependencies", "tools/tool")]);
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
    fx.krate("sneaky", "kind = \"tool\"", &[]);
    let errors = check_layers(&fx.load());
    assert_eq!(errors.len(), 5, "{errors:?}");
    assert_eq!(errors[4], "sneaky: declares kind = \"tool\" outside tools/");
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
    let renamed = Fixture::new("ecs-renamed");
    renamed.krate("mudwright-entities", "layer = 1", &[]);
    renamed.krate(
        "mudwright-render",
        "layer = 2",
        &[("dependencies", "mudwright-entities")],
    );
    assert_eq!(
        check_ecs_free(&renamed.load()),
        ["mudwright-render exists, but no mudwright-ecs crate to check it against"]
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
fn untrusted_input_crates_forbid_unwrap_and_expect() {
    let fx = Fixture::new("panic-lints");
    for name in ["mudwright-content", "mudwright-assets", "mudwright-terrain"] {
        fx.krate(name, "layer = 1", &[]);
    }
    let forbid = "#![forbid(clippy::unwrap_used, clippy::expect_used)]\n";
    fx.file("crates/mudwright-content/src/lib.rs", forbid);
    fx.file(
        "crates/mudwright-assets/src/lib.rs",
        "#![forbid(clippy::unwrap_used)]\n",
    );
    let deny = "#![deny(clippy::unwrap_used, clippy::expect_used)]\n";
    fx.file("crates/mudwright-terrain/src/lib.rs", deny);
    // A crate that registers an importer joins them; one that makes an asset kind only in
    // its tests doesn't.
    let kind = "#[allow(dead_code)]\npub struct AssetKind {\n    pub name: u8,\n}\n\n\
                pub fn kind() -> AssetKind {\n    AssetKind { name: 1 }\n}\n";
    fx.krate("mudwright-render", "layer = 2", &[]);
    fx.file("crates/mudwright-render/src/lib.rs", "pub mod mesh;\n");
    fx.file("crates/mudwright-render/src/mesh.rs", kind);
    fx.krate("mudwright-audio", "layer = 2", &[]);
    fx.file(
        "crates/mudwright-audio/src/lib.rs",
        "#[cfg(test)]\nmod tests;\n",
    );
    fx.file(
        "crates/mudwright-audio/src/tests.rs",
        &format!("#![allow(dead_code)]\n{kind}"),
    );
    let errors = check_panic_lints(&fx.load());
    assert_eq!(errors.len(), 5, "{errors:?}");
    let expected = [
        ("mudwright-assets:", "clippy::expect_used"),
        ("mudwright-render:", "clippy::unwrap_used"),
        ("mudwright-render:", "clippy::expect_used"),
        ("mudwright-terrain:", "clippy::unwrap_used"),
        ("mudwright-terrain:", "clippy::expect_used"),
    ];
    for (error, (krate, lint)) in errors.iter().zip(expected) {
        assert!(error.starts_with(krate) && error.ends_with(lint), "{error}");
    }
    fx.file(
        "crates/mudwright-render/src/lib.rs",
        &format!("{forbid}pub mod mesh;\n"),
    );

    // Clippy as CI runs it, with the workspace's clippy.toml, which lets test code unwrap.
    let clippy = [
        "clippy",
        "--quiet",
        "--workspace",
        "--all-targets",
        "--offline",
        "--",
        "-D",
        "warnings",
    ];
    let clippy_toml =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../clippy.toml"))
            .expect("the workspace has a clippy.toml");
    fx.file("clippy.toml", &clippy_toml);
    let tests = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {\n        \
                 assert_eq!(\"1\".parse::<u32>().unwrap(), 1);\n    }\n}\n";
    fx.file(
        "crates/mudwright-content/src/lib.rs",
        &format!("{forbid}{tests}"),
    );
    let (ok, stderr) = fx.cargo(&clippy);
    assert!(ok, "the fixture fails Clippy before the unwrap:\n{stderr}");

    // A commit adding an `unwrap` call to such a crate fails Clippy, and so does one that
    // also allows the lint where it adds the call.
    let unwrap = "pub fn parse(s: &str) -> u32 { s.parse().unwrap() }\n";
    fx.file(
        "crates/mudwright-content/src/lib.rs",
        &format!("{forbid}{unwrap}{tests}"),
    );
    let (ok, stderr) = fx.cargo(&clippy);
    assert!(!ok, "an unwrap in mudwright-content passes Clippy");
    assert!(stderr.contains("clippy::unwrap_used"), "{stderr}");
    let allowed = format!("{forbid}#[allow(clippy::unwrap_used)]\n{unwrap}");
    fx.file("crates/mudwright-content/src/lib.rs", &allowed);
    let (ok, stderr) = fx.cargo(&clippy);
    assert!(!ok, "an allowed unwrap in mudwright-content passes Clippy");
    assert!(stderr.contains("forbid"), "{stderr}");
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

// req: ENG-ARCH-012
#[test]
fn native_code_crates_are_wrapped_once_per_target() {
    let fx = Fixture::new("native");
    fx.vendor("cc", None, &[]);
    fx.vendor("zlib-sys", Some("z"), &[]);
    fx.vendor("gl-sys", None, &[("build-dependencies", "cc")]);
    fx.vendor("gl", None, &[("dependencies", "gl-sys")]);
    fx.vendor("glue-sys", Some("glue"), &[]);
    fx.vendor("glue", None, &[("dependencies", "glue-sys")]);
    fx.vendor("spread-sys", Some("spread"), &[]);
    fx.vendor("shared-sys", Some("shared"), &[]);
    fx.vendor("win-sys", Some("win"), &[]);
    let windows = "target.'cfg(windows)'.dependencies";
    fx.krate("core", "layer = 0", &[]);
    let assets = [
        ("dependencies", "vendor/zlib-sys"),
        ("dependencies", "vendor/shared-sys"),
        (windows, "vendor/win-sys"),
    ];
    fx.krate("assets", "layer = 1", &assets);
    fx.krate("render", "layer = 2", &[("dependencies", "vendor/gl")]);
    let audio = [
        ("dependencies", "vendor/spread-sys"),
        ("dependencies", "vendor/glue"),
    ];
    fx.krate("audio", "layer = 2", &audio);
    let physics = [
        ("dependencies", "vendor/spread-sys"),
        ("dependencies", "vendor/shared-sys"),
        ("dependencies", "vendor/glue"),
    ];
    fx.krate("physics", "layer = 2", &physics);
    let ui = [
        ("dev-dependencies", "vendor/zlib-sys"),
        (windows, "vendor/win-sys"),
    ];
    fx.krate("ui", "layer = 2", &ui);
    fx.tool("xtask", &[("dependencies", "vendor/zlib-sys")]);
    let allow = Allowlist::parse(
        "tools = [\"cc\"]\n[shared]\nshared-sys = \"used by assets and physics\"\n",
    )
    .expect("allowlist parses");

    let linux = check_native(&fx.load_for(RELEASE_TARGETS[0]), &allow, "linux");
    assert_eq!(linux.len(), 2, "{linux:?}");
    assert!(
        linux[0].starts_with(
            "linux: native-code crate glue-sys is used by glue (used by audio, physics)"
        )
    );
    assert!(linux[1].starts_with("linux: native-code crate spread-sys is used by audio, physics"));
    let windows = check_native(&fx.load_for(RELEASE_TARGETS[1]), &allow, "windows");
    assert_eq!(windows.len(), 3, "{windows:?}");
    assert!(windows[2].starts_with("windows: native-code crate win-sys is used by assets, ui"));

    // gl-sys counts as native only through its build-dependency on a listed tool.
    let no_tools = Allowlist {
        tools: Default::default(),
        shared: allow.shared.clone(),
    };
    let mut other = check_native(&fx.load_for(RELEASE_TARGETS[0]), &no_tools, "linux");
    other.retain(|e| e.contains("gl-sys") && !e.contains("glue"));
    assert!(other.is_empty(), "{other:?}");
    fx.krate("world", "layer = 3", &[("dependencies", "vendor/gl-sys")]);
    let errors = check_native(&fx.load_for(RELEASE_TARGETS[0]), &allow, "linux");
    assert!(
        errors
            .iter()
            .any(|e| e.contains("crate gl-sys is used by world, gl,")),
        "{errors:?}"
    );
}

/// A facade with an optional editor, and a game with an `editor` feature of its own.
fn editor_fixture(name: &str, facade_features: &str, game: &str) -> Fixture {
    let fx = Fixture::new(name);
    let package = |name: &str, decl: &str, rest: &str| {
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [package.metadata.mudwright]\n{decl}\n{rest}"
        )
    };
    fx.krate("mudwright-editor", "layer = 4", &[]);
    let facade = format!(
        "[dependencies]\nmudwright-editor = {{ path = \"../mudwright-editor\", optional = true }}\n\n\
         [features]\neditor = [\"dep:mudwright-editor\"]\n{facade_features}"
    );
    fx.file(
        "crates/mudwright/Cargo.toml",
        &package("mudwright", "layer = 5", &facade),
    );
    fx.file("crates/mudwright/src/lib.rs", "");
    fx.file(
        "crates/game/Cargo.toml",
        &package("game", "kind = \"game\"", game),
    );
    fx.file("crates/game/src/main.rs", "fn main() {}\n");
    fx
}

// req: ENG-ARCH-046, ENG-GOAL-017
#[test]
fn the_editor_is_only_an_optional_feature_of_the_facade() {
    let game = "[dependencies]\nmudwright = { path = \"../mudwright\" }\n\n\
                [features]\neditor = [\"mudwright/editor\"]\n";
    let fx = editor_fixture("editor-ok", "", game);
    let errors = check_dev_only_features(&fx.load());
    assert!(errors.is_empty(), "{errors:?}");

    // Building the workspace with the game's editor feature on doesn't put the editor into
    // the game's release build.
    let build = [
        "build",
        "--quiet",
        "--workspace",
        "--features",
        "game/editor",
        "--offline",
    ];
    let (ok, stderr) = fx.cargo(&build);
    assert!(ok, "the fixture builds:\n{stderr}");
    let errors = check_release_tree(&fx.root.join("Cargo.toml"), "game");
    assert!(errors.is_empty(), "{errors:?}");
}

// req: ENG-ARCH-046, ENG-GOAL-017
#[test]
fn an_editor_reachable_another_way_fails() {
    let game = "[dependencies]\nmudwright = { path = \"../mudwright\" }\n\n\
                [features]\ndefault = [\"tools\"]\ntools = [\"editor\"]\neditor = [\"mudwright/editor\"]\n";
    let fx = editor_fixture("editor-leaks", "extra = [\"dep:mudwright-editor\"]\n", game);
    fx.krate("game2", "kind = \"game\"", &[]);
    fx.file(
        "crates/game2/Cargo.toml",
        "[package]\nname = \"game2\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
         [package.metadata.mudwright]\nkind = \"game\"\n\n\
         [dependencies]\nmudwright = { path = \"../mudwright\", features = [\"editor\"] }\n",
    );
    fx.krate(
        "mudwright-screens",
        "layer = 4",
        &[("dependencies", "mudwright-editor")],
    );
    let errors = check_dev_only_features(&fx.load());
    assert_eq!(
        errors,
        [
            "mudwright-screens depends on mudwright-editor; only mudwright may",
            "mudwright: feature `extra` enables mudwright-editor; only `editor` may",
            "game: the default features enable mudwright's `editor` feature",
            "game2: enables mudwright's `editor` feature always",
        ]
    );
    let errors = check_release_tree(&fx.root.join("Cargo.toml"), "game");
    assert_eq!(errors, ["the release build of game links mudwright-editor"]);
}

// req: ENG-DIAG-013
#[test]
fn devtools_and_egui_stay_out_of_a_release_build() {
    let fx = Fixture::new("devtools");
    let package = |name: &str, decl: &str, rest: &str| {
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [package.metadata.mudwright]\n{decl}\n{rest}"
        )
    };
    fx.vendor("egui", None, &[]);
    fx.krate(
        "mudwright-devtools",
        "layer = 4",
        &[("dependencies", "vendor/egui")],
    );
    fx.krate("mudwright-screens", "layer = 4", &[]);
    let facade = "[dependencies]\nmudwright-devtools = { path = \"../mudwright-devtools\", optional = true }\n\
                  mudwright-screens = { path = \"../mudwright-screens\" }\n\n\
                  [features]\neditor = [\"devtools\"]\ndevtools = [\"dep:mudwright-devtools\"]\n";
    fx.file(
        "crates/mudwright/Cargo.toml",
        &package("mudwright", "layer = 5", facade),
    );
    fx.file("crates/mudwright/src/lib.rs", "");
    let game = "[dependencies]\nmudwright = { path = \"../mudwright\" }\n\n\
                [features]\neditor = [\"mudwright/editor\"]\n";
    fx.file(
        "crates/game/Cargo.toml",
        &package("game", "kind = \"game\"", game),
    );
    fx.file("crates/game/src/main.rs", "fn main() {}\n");
    let errors = check_dev_only_features(&fx.load());
    assert!(errors.is_empty(), "{errors:?}");
    // The workspace built with the development tools on leaves them, and egui, out of the
    // game's release build.
    let build = [
        "build",
        "--quiet",
        "--workspace",
        "--features",
        "game/editor",
        "--offline",
    ];
    let (ok, stderr) = fx.cargo(&build);
    assert!(ok, "the fixture builds:\n{stderr}");
    let errors = check_release_tree(&fx.root.join("Cargo.toml"), "game");
    assert!(errors.is_empty(), "{errors:?}");

    // A game that turns them on by default through the facade's `editor` feature, and egui
    // reached through another crate, fail.
    fx.file(
        "crates/game/Cargo.toml",
        &package(
            "game",
            "kind = \"game\"",
            &format!("{game}default = [\"editor\"]\n"),
        ),
    );
    fx.krate(
        "mudwright-screens",
        "layer = 4",
        &[("dependencies", "vendor/egui")],
    );
    let errors = check_dev_only_features(&fx.load());
    assert_eq!(
        errors,
        ["game: the default features enable mudwright's `editor` feature"]
    );
    let errors = check_release_tree(&fx.root.join("Cargo.toml"), "game");
    assert_eq!(
        errors,
        [
            "the release build of game links mudwright-devtools",
            "the release build of game links egui",
        ]
    );
}

// req: ENG-CORE-047
#[test]
fn only_core_depends_on_glam_by_any_kind() {
    let fx = Fixture::new("glam");
    fx.vendor("glam", None, &[]);
    fx.krate(
        "mudwright-core",
        "layer = 0",
        &[("dependencies", "vendor/glam")],
    );
    fx.krate(
        "mudwright-ecs",
        "layer = 1",
        &[
            ("dependencies", "mudwright-core"),
            ("dev-dependencies", "vendor/glam"),
        ],
    );
    fx.krate(
        "mudwright-render",
        "layer = 2",
        &[
            ("dependencies", "mudwright-core"),
            ("build-dependencies", "vendor/glam"),
        ],
    );
    fx.krate(
        "game",
        "kind = \"game\"",
        &[("dependencies", "vendor/glam")],
    );
    fx.krate(
        "mudwright-ui",
        "layer = 3",
        &[("dependencies", "mudwright-core")],
    );
    let errors = check_glam(&fx.load());
    assert_eq!(
        errors,
        [
            "game depends on glam (normal); only mudwright-core may, the others use its re-exports",
            "mudwright-ecs depends on glam (dev); only mudwright-core may, the others use its re-exports",
            "mudwright-render depends on glam (build); only mudwright-core may, the others use its re-exports",
        ]
    );
}
