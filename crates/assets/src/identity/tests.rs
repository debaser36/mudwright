use std::path::PathBuf;

use super::*;

const IDS: &str = include_str!("ids.txt");

/// 1,000 logical paths of varied shape.
fn paths() -> Vec<String> {
    let words = [
        "wood", "stone", "orc", "tree_01", "sky-dome", "ui", "a", "x9",
    ];
    (0..1000)
        .map(|i| {
            let depth = 1 + i % 4;
            (0..depth)
                .map(|d| {
                    format!(
                        "{}{}",
                        words[(i * 7 + d * 3) % words.len()],
                        (i * 31 + d) % 97
                    )
                })
                .collect::<Vec<_>>()
                .join("/")
        })
        .collect()
}

// req: ENG-ASSET-001
#[test]
fn a_logical_path_gives_the_stored_id_on_every_build() {
    // XXH3's published value for empty input.
    assert_eq!(AssetId::of("").0, 0x2d06_8005_38d3_94c2);
    let computed: Vec<String> = paths()
        .iter()
        .map(|p| format!("{p} {}", LogicalPath::new(p).unwrap().id()))
        .collect();
    if std::env::var_os("MUDWRIGHT_BLESS").is_some() {
        let file = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/identity/ids.txt");
        std::fs::write(file, computed.join("\n") + "\n").unwrap();
        return;
    }
    let stored: Vec<&str> = IDS.lines().collect();
    assert_eq!(stored.len(), 1000);
    assert_eq!(computed, stored);
}

// req: ENG-ASSET-002
#[test]
fn a_path_against_the_naming_rules_is_invalid_naming_the_file() {
    let file = std::path::Path::new("textures/Wood_01.png");
    let (_, errors) = check_sources(&[file], LogicalPath::id);
    assert_eq!(errors.len(), 1);
    assert!(
        errors[0].to_string().contains("textures/Wood_01.png"),
        "{}",
        errors[0]
    );
    assert!(LogicalPath::new("textures/wood_01").is_ok());
    assert!(LogicalPath::new("textures//wood").is_err());
    assert!(LogicalPath::new("a b").is_err());
}

// req: ENG-ASSET-003
#[test]
fn two_files_with_one_logical_path_are_invalid_naming_both() {
    let a = std::path::Path::new("textures/wood_01.png");
    let b = std::path::Path::new("textures/wood_01.tga");
    let (paths, errors) = check_sources(&[a, b], LogicalPath::id);
    assert_eq!(paths.len(), 1);
    let text = errors[0].to_string();
    assert!(
        text.contains("wood_01.png") && text.contains("wood_01.tga"),
        "{text}"
    );
}

// req: ENG-ASSET-004
#[test]
fn two_paths_with_one_id_are_invalid_naming_both() {
    let a = std::path::Path::new("textures/wood.png");
    let b = std::path::Path::new("sounds/door.ogg");
    // A test hook forces the IDs to collide.
    let (_, errors) = check_sources(&[a, b], |_| AssetId(42));
    assert_eq!(errors.len(), 1);
    let text = errors[0].to_string();
    assert!(
        text.contains("textures/wood") && text.contains("sounds/door"),
        "{text}"
    );
}

fn cooked(file: &str, path: &str, subs: &[&str], refs: &[&str]) -> CookedFile {
    CookedFile {
        file: file.to_owned(),
        path: LogicalPath::new(path).unwrap(),
        sub_assets: subs.iter().map(|s| (*s).to_owned()).collect(),
        references: refs.iter().map(|r| AssetRef::parse(r).unwrap()).collect(),
    }
}

// req: ENG-ASSET-005
#[test]
fn a_reference_to_a_missing_asset_is_invalid_naming_both() {
    let files = [
        cooked(
            "props/crate.gltf",
            "props/crate",
            &[],
            &["textures/missing"],
        ),
        cooked("textures/wood.png", "textures/wood", &[], &[]),
    ];
    let errors = check_references(&files);
    assert_eq!(errors.len(), 1);
    let text = errors[0].to_string();
    assert!(
        text.contains("props/crate.gltf") && text.contains("textures/missing"),
        "{text}"
    );
}

// req: ENG-ASSET-030
#[test]
fn a_sub_asset_has_its_own_id() {
    let r = AssetRef::parse("models/orc#idle").unwrap();
    assert_eq!(r.path().as_str(), "models/orc");
    assert_eq!(r.sub_asset(), Some("idle"));
    assert_eq!(r.id(), AssetId::of("models/orc#idle"));
    assert_ne!(r.id(), r.path().id());
}

// req: ENG-ASSET-031
#[test]
fn a_reference_to_a_missing_sub_asset_is_invalid() {
    let orc = cooked("models/orc.gltf", "models/orc", &["idle", "walk"], &[]);
    let user = cooked("npcs/guard.ron", "npcs/guard", &[], &["models/orc#missing"]);
    let errors = check_references(&[orc, user.clone()]);
    let text = errors[0].to_string();
    assert!(
        text.contains("npcs/guard.ron") && text.contains("models/orc#missing"),
        "{text}"
    );
    // A mod's replacement without `idle`, while content refers to it.
    let replaced = cooked("mods/m/models/orc.gltf", "models/orc", &["walk"], &[]);
    let user = cooked("npcs/guard.ron", "npcs/guard", &[], &["models/orc#idle"]);
    let errors = check_references(&[replaced, user]);
    assert!(errors[0].to_string().contains("models/orc#idle"));
}

// req: ENG-ASSET-032
#[test]
fn two_names_that_normalize_alike_are_invalid() {
    assert_eq!(normalize_name("Armature|Idle"), "armature_idle");
    let error = sub_asset_names("models/orc.gltf", &["Idle", "Walk", "idle"]).unwrap_err();
    let text = error.to_string();
    assert!(
        text.contains("models/orc.gltf") && text.contains("`Idle`") && text.contains("`idle`"),
        "{text}"
    );
    assert_eq!(
        sub_asset_names("models/orc.gltf", &["Idle", "Walk"]).unwrap(),
        ["idle", "walk"]
    );
}
