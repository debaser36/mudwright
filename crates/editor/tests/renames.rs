//! Renames of entries, sub-entries, and assets: every reference in the target root rewritten
//! as one commit of span edits, references in other roots listed, and refused renames, on
//! files in temporary content roots (ENG-EDIT, Renames).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mudwright_assets::{AssetKind, CookOutput, KindRegistry as AssetKinds};
use mudwright_content::{
    ContentKind, Field, FieldType, KindRegistry, LogicRegistry, Schema, Type, entry_texts,
    parse_po, parse_source, validate,
};
use mudwright_ecs::World;
use mudwright_editor::{
    Commit, EditError, RenameError, RenameIndex, RenamePlan, Renamed, RootFiles, SettingChange,
    Sources,
};
use mudwright_world::define::{ComponentTypes, EntityKinds};
use mudwright_world::place::{NoBounds, register_world_kinds};

/// A content root in the temporary directory, removed when dropped.
struct Root(PathBuf);

impl Root {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir()
            .join("mudwright-editor-renames")
            .join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let root = Self(dir);
        for (file, text) in files {
            let path = root.0.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        root
    }

    /// Every file, relative to the root with `/` between components, sorted.
    fn files(&self) -> Vec<(String, String)> {
        fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, String)>) {
            for e in fs::read_dir(dir).unwrap().flatten() {
                let path = e.path();
                if path.is_dir() {
                    walk(&path, base, out);
                } else {
                    let rel = path.strip_prefix(base).unwrap().to_string_lossy();
                    let rel = rel.replace('\\', "/");
                    out.push((rel, fs::read_to_string(&path).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.0, &self.0, &mut out);
        out.sort();
        out
    }

    fn set_read_only(&self, file: &str, yes: bool) {
        let path = self.0.join(file);
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(yes);
        fs::set_permissions(path, perms).unwrap();
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn kinds() -> KindRegistry {
    let mut world = World::new();
    mudwright_world::stream::register_components(&mut world);
    world.end_startup();
    let mut kinds = KindRegistry::with_engine_kinds();
    register_world_kinds(&mut kinds, Arc::new(NoBounds));
    EntityKinds::new(ComponentTypes::of(&world)).register(&mut kinds);
    kinds.register(ContentKind {
        name: "ware".to_owned(),
        schema: Schema::new(vec![Field::required("name", FieldType::PlayerText)]),
        cook_version: 1,
        check: None,
    });
    let stage = Schema::new(vec![Field::required("journal", FieldType::PlayerText)]);
    kinds.register(ContentKind {
        name: "errand".to_owned(),
        schema: Schema::new(vec![Field::required(
            "stages",
            FieldType::SubEntries(stage),
        )]),
        cook_version: 1,
        check: None,
    });
    kinds.register(ContentKind {
        name: "shop".to_owned(),
        schema: Schema::new(vec![
            Field::required(
                "sells",
                FieldType::List(Box::new(FieldType::EntryRef("ware".to_owned()))),
            ),
            Field::optional("open_if", FieldType::Condition),
            Field::optional("on_buy", FieldType::Effects),
            Field::optional("after", FieldType::SubEntryRef("errand".to_owned())),
        ]),
        cook_version: 1,
        check: None,
    });
    kinds
}

fn logic() -> LogicRegistry {
    let mut logic = LogicRegistry::new();
    logic.query("has", vec![Type::Entry("ware".to_owned())], Type::Bool);
    logic.query(
        "reached",
        vec![Type::SubEntry("errand".to_owned())],
        Type::Bool,
    );
    logic.effect("give", vec![Type::Entry("ware".to_owned())]);
    logic.query("heard", vec![Type::Asset], Type::Bool);
    logic
}

const ITEMS: &str = r#"# Weapons first.
[[ware]]
id = "iron_sword"   # the starter weapon
name = "Iron Sword"

[[ware]]
id = "bread"
name = "Bread"
"#;

const QUESTS: &str = r#"[[errand]]
id = "main"

[[errand.stages]]
id = "start"
journal = "It begins."

[[errand.stages]]
id = "found_iron_sword"
journal = "Found it."
"#;

const SHOPS: &str = r#"[[shop]]
id = "smithy"
# Sells the iron_sword, which the text here doesn't count as a reference.
sells = ["bread", "iron_sword"]
open_if = "has(iron_sword) and not has(bread)"
on_buy = ["give(iron_sword)", "give(bread)"]
after = "main#start"
"#;

const CHARACTERS: &str = r#"[[character]]
id = "smith"
name = "Smith"
body = "bodies/smith"
"#;

const TALK: &str = r#"dialogue smith_talk

topic ask_sword for smith
  when has(iron_sword) and reached(main#start)
  menu "About this sword..."                    #line:p2x8rm
  speaker: Keep it sharp.                       #line:k3f9qa
  do give(iron_sword)
"#;

const PO: &str = r#"msgid ""
msgstr ""
"Language: de\n"

msgctxt "ware.iron_sword.name"
msgid "Iron Sword"
msgstr "Eisenschwert"

msgctxt "ware.bread.name"
msgid "Bread"
msgstr "Brot"

msgctxt "errand.main.start.journal"
msgid "It begins."
msgstr "Es beginnt."
"#;

const MOD_SHOP: &str = r#"[[shop]]
id = "mod_stall"
sells = ["iron_sword"]
"#;

fn game() -> Root {
    Root::new(
        "game",
        &[
            ("characters.toml", CHARACTERS),
            ("items.toml", ITEMS),
            ("quests.toml", QUESTS),
            ("shops.toml", SHOPS),
            ("smith.dlg", TALK),
            ("lang/de/game.po", PO),
        ],
    )
}

fn sources(files: &[(String, String)]) -> Vec<(String, String)> {
    files
        .iter()
        .filter(|(f, _)| f.ends_with(".toml") || f.ends_with(".dlg"))
        .cloned()
        .collect()
}

/// Validates the sources, and checks every translated key of the PO files is the key of a
/// text of the content.
fn cook_errors(files: &[(String, String)], kinds: &KindRegistry) -> Vec<String> {
    let sources = sources(files);
    let v = validate(&sources, kinds, &logic());
    let mut errors: Vec<String> = v.errors.iter().map(ToString::to_string).collect();
    let keys: Vec<String> = sources
        .iter()
        .flat_map(|(f, t)| parse_source(f, t, kinds).entries)
        .flat_map(|e| entry_texts(&e, kinds))
        .map(|t| t.key)
        .collect();
    for (file, text) in files.iter().filter(|(f, _)| f.ends_with(".po")) {
        for e in parse_po(text).unwrap().entries {
            if let Some(key) = e.context
                && !keys.contains(&key)
            {
                errors.push(format!("{file}: no text has the key `{key}`"));
            }
        }
    }
    errors
}

fn plan(
    roots: &[(&str, &[(String, String)])],
    target: &str,
    what: &Renamed,
    new: &str,
) -> Result<RenamePlan, RenameError> {
    let kinds = kinds();
    let logic = logic();
    let roots: Vec<RootFiles<'_>> = roots
        .iter()
        .map(|(name, files)| RootFiles { name, files })
        .collect();
    RenameIndex::new(&roots, &kinds, &logic).plan(target, what, new)
}

fn item(id: &str) -> Renamed {
    Renamed::Entry {
        kind: "ware".to_owned(),
        id: id.to_owned(),
    }
}

/// Checks that `after` differs from `before` only inside the ranges, each of which now
/// holds `new`.
fn changed_only_inside(before: &str, after: &str, ranges: &[std::ops::Range<usize>], new: &str) {
    let mut at = 0;
    let mut at_after = 0;
    for r in ranges {
        let kept = &before[at..r.start];
        assert_eq!(&after[at_after..at_after + kept.len()], kept);
        at_after += kept.len();
        assert_eq!(&after[at_after..at_after + new.len()], new);
        at_after += new.len();
        at = r.end;
    }
    assert_eq!(&after[at_after..], &before[at..]);
}

// req: ENG-EDIT-010, ENG-EDIT-011
#[test]
fn renaming_an_entry_rewrites_every_reference_only_in_its_ranges_as_one_undo_step() {
    let root = game();
    let kinds = kinds();
    let before = root.files();
    assert_eq!(cook_errors(&before, &kinds), Vec::<String>::new());

    let plan = plan(
        &[("game", &before)],
        "game",
        &item("iron_sword"),
        "steel_sword",
    )
    .unwrap();
    let touched: Vec<&str> = plan.commit.files();
    assert_eq!(
        touched,
        ["items.toml", "lang/de/game.po", "shops.toml", "smith.dlg"]
    );
    // The declaration, the TOML field, the condition, the effect, the dialogue's condition
    // and effect, and the PO key; not the comment or the sub-entry `found_iron_sword`.
    assert_eq!(plan.changes.len(), 7, "{:?}", plan.changes);
    assert!(plan.broken.is_empty());

    let mut sources = Sources::new(&root.0);
    let batch = sources.commit(&plan.commit).unwrap();
    assert_eq!(batch.len(), 4);
    assert_eq!(sources.undo_len(), 1);
    let after = root.files();
    assert_eq!(cook_errors(&after, &kinds), Vec::<String>::new());
    let shops = &after.iter().find(|(f, _)| f == "shops.toml").unwrap().1;
    assert!(shops.contains(r#"open_if = "has(steel_sword) and not has(bread)""#));
    assert!(shops.contains("# Sells the iron_sword, which"));

    // ENG-EDIT-011: each touched file changed only inside the old ID's ranges.
    for (file, old) in &before {
        let new = &after.iter().find(|(f, _)| f == file).unwrap().1;
        let ranges: Vec<_> = plan
            .changes
            .iter()
            .filter(|r| r.file == *file)
            .map(|r| r.range.clone())
            .collect();
        changed_only_inside(old, new, &ranges, "steel_sword");
    }

    sources.undo().unwrap();
    assert_eq!(root.files(), before);
}

// req: ENG-EDIT-010
#[test]
fn renaming_a_sub_entry_rewrites_its_references_and_its_text_keys() {
    let root = game();
    let kinds = kinds();
    let before = root.files();
    let stage = Renamed::SubEntry {
        kind: "errand".to_owned(),
        entry: "main".to_owned(),
        sub: "start".to_owned(),
    };
    let plan = plan(&[("game", &before)], "game", &stage, "arrival").unwrap();
    assert!(plan.save_warning);
    // The declaration, the sub-entry field, the dialogue's condition, and the PO key.
    assert_eq!(plan.changes.len(), 4, "{:?}", plan.changes);
    Sources::new(&root.0).commit(&plan.commit).unwrap();
    let after = root.files();
    assert_eq!(cook_errors(&after, &kinds), Vec::<String>::new());
    let po = &after
        .iter()
        .find(|(f, _)| f == "lang/de/game.po")
        .unwrap()
        .1;
    assert!(po.contains(r#"msgctxt "errand.main.arrival.journal""#));
}

// req: ENG-EDIT-012
#[test]
fn a_rename_lists_the_references_in_other_roots_and_warns_about_saves() {
    let game = game();
    let game_files = game.files();
    let mod_files = vec![("shops.toml".to_owned(), MOD_SHOP.to_owned())];
    let plan = plan(
        &[("game", &game_files), ("a_mod", &mod_files)],
        "game",
        &item("iron_sword"),
        "steel_sword",
    )
    .unwrap();
    assert_eq!(plan.broken.len(), 1);
    let broken = &plan.broken[0];
    assert_eq!(
        (broken.root.as_str(), broken.file.as_str()),
        ("a_mod", "shops.toml")
    );
    assert_eq!(&MOD_SHOP[broken.range.clone()], "iron_sword");
    assert!(plan.save_warning);
    assert!(plan.changes.iter().all(|r| r.root == "game"));
}

// req: ENG-EDIT-010
#[test]
fn references_in_component_tables_are_found_by_the_components_types() {
    let mut kinds = kinds();
    kinds.register(ContentKind {
        name: "stall".to_owned(),
        schema: Schema::new(vec![Field::required("components", FieldType::Components)]),
        cook_version: 1,
        check: None,
    });
    let stall = "[[stall]]\nid = \"corner\"\ncomponents.stock = { wares = [\"iron_sword\"] }\n";
    let files = vec![
        ("items.toml".to_owned(), ITEMS.to_owned()),
        ("stalls.toml".to_owned(), stall.to_owned()),
    ];
    let stock = Schema::new(vec![Field::required(
        "wares",
        FieldType::List(Box::new(FieldType::EntryRef("ware".to_owned()))),
    )]);
    let types = [("stock".to_owned(), FieldType::Table(stock))].into();
    let logic = logic();
    let roots = [RootFiles {
        name: "game",
        files: &files,
    }];
    let plan = RenameIndex::new(&roots, &kinds, &logic)
        .with_components(types)
        .plan("game", &item("iron_sword"), "steel_sword")
        .unwrap();
    assert_eq!(plan.commit.files(), ["items.toml", "stalls.toml"]);
    let found = plan
        .changes
        .iter()
        .find(|r| r.file == "stalls.toml")
        .unwrap();
    assert_eq!(&stall[found.range.clone()], "iron_sword");
}

// req: ENG-EDIT-035
#[test]
fn renames_to_a_taken_or_invalid_id_and_of_another_roots_entries_are_refused() {
    let root = game();
    let before = root.files();
    let taken = plan(&[("game", &before)], "game", &item("iron_sword"), "bread");
    assert_eq!(
        taken,
        Err(RenameError::Exists {
            id: "bread".to_owned()
        })
    );
    assert!(taken.unwrap_err().to_string().contains("already exists"));
    let invalid = plan(
        &[("game", &before)],
        "game",
        &item("iron_sword"),
        "Iron-Sword",
    );
    assert_eq!(
        invalid,
        Err(RenameError::InvalidId {
            id: "Iron-Sword".to_owned()
        })
    );
    assert!(
        invalid
            .unwrap_err()
            .to_string()
            .contains("isn't a valid ID")
    );
    assert_eq!(root.files(), before);

    // With a mod as the target, the rename command on a game entry is disabled.
    let mod_files = vec![("shops.toml".to_owned(), MOD_SHOP.to_owned())];
    let kinds = kinds();
    let logic = logic();
    let roots = [
        RootFiles {
            name: "game",
            files: &before,
        },
        RootFiles {
            name: "a_mod",
            files: &mod_files,
        },
    ];
    let index = RenameIndex::new(&roots, &kinds, &logic);
    let other = RenameError::OtherRoot {
        root: "game".to_owned(),
    };
    assert_eq!(
        index.can_rename("a_mod", &item("iron_sword")),
        Err(other.clone())
    );
    assert_eq!(
        index.plan("a_mod", &item("iron_sword"), "steel_sword"),
        Err(other)
    );
    let shop = Renamed::Entry {
        kind: "shop".to_owned(),
        id: "mod_stall".to_owned(),
    };
    assert_eq!(index.can_rename("a_mod", &shop), Ok(()));
}

// req: ENG-EDIT-032
#[test]
fn a_rename_over_five_files_with_the_third_read_only_changes_none() {
    let shop = |id: &str| format!("[[shop]]\nid = \"{id}\"\nsells = [\"iron_sword\"]\n");
    let (b, c, d, e) = (shop("b"), shop("c"), shop("d"), shop("e"));
    let root = Root::new(
        "five",
        &[
            ("a.toml", ITEMS),
            ("b.toml", &b),
            ("c.toml", &c),
            ("d.toml", &d),
            ("e.toml", &e),
        ],
    );
    let before = root.files();
    let plan = plan(
        &[("game", &before)],
        "game",
        &item("iron_sword"),
        "steel_sword",
    )
    .unwrap();
    assert_eq!(
        plan.commit.files(),
        ["a.toml", "b.toml", "c.toml", "d.toml", "e.toml"]
    );
    root.set_read_only("c.toml", true);
    let mut sources = Sources::new(&root.0);
    let err = sources.commit(&plan.commit).unwrap_err();
    assert!(
        matches!(&err, EditError::Io { file, .. } if file == "c.toml"),
        "{err}"
    );
    assert_eq!(sources.undo_len(), 0);
    root.set_read_only("c.toml", false);
    assert_eq!(root.files(), before);
}

/// A model kind with one import setting, and a rules file that sets it under `bodies/`.
fn asset_kinds() -> AssetKinds {
    let mut kinds = AssetKinds::new();
    kinds.register(AssetKind {
        name: "model".to_owned(),
        extensions: vec!["glb".to_owned()],
        cook_version: 1,
        settings: BTreeMap::from([
            ("scale".to_owned(), toml::Value::Float(1.0)),
            ("collide".to_owned(), toml::Value::Boolean(true)),
        ]),
        cook: Box::new(|_, _| Ok(CookOutput::default())),
        load: None,
        placeholder: false,
        adds_to: None,
    });
    kinds
}

const BODY_RULES: &str = "[[rule]]\nfiles = \"*.glb\"\nscale = 2.0\n";

const HEARING: &str = r#"[[shop]]
id = "booth"
sells = ["bread"]
open_if = "heard(\"bodies/smith#idle\") or heard(\"bodies/smithy\")"
"#;

const MOD_CHARACTER: &str = r#"[[character]]
id = "mod_smith"
name = "Smith's Twin"
body = "bodies/smith"
"#;

/// The game root with a model under `bodies/` and its rules file, in a directory of its own
/// for each test.
fn game_with_assets(name: &str) -> Root {
    Root::new(
        name,
        &[
            ("characters.toml", CHARACTERS),
            ("items.toml", ITEMS),
            ("quests.toml", QUESTS),
            ("booth.toml", HEARING),
            ("bodies/smith.glb", "glTF model bytes"),
            ("bodies/smithy.glb", "another model"),
            ("bodies/import-rules.toml", BODY_RULES),
        ],
    )
}

fn asset_plan(
    roots: &[(&str, &[(String, String)])],
    assets: &[(&str, &[String])],
    target: &str,
    path: &str,
    new: &str,
) -> Result<RenamePlan, RenameError> {
    let kinds = kinds();
    let logic = logic();
    let asset_kinds = asset_kinds();
    let roots: Vec<RootFiles<'_>> = roots
        .iter()
        .map(|(name, files)| RootFiles { name, files })
        .collect();
    let what = Renamed::Asset {
        path: path.to_owned(),
    };
    RenameIndex::new(&roots, &kinds, &logic)
        .with_assets(&asset_kinds, assets)
        .plan(target, &what, new)
}

fn glbs(files: &[(String, String)]) -> Vec<String> {
    files
        .iter()
        .filter(|(f, _)| f.ends_with(".glb"))
        .map(|(f, _)| f.clone())
        .collect()
}

// req: ENG-EDIT-012, ENG-EDIT-010, ENG-EDIT-011
#[test]
fn renaming_an_asset_moves_its_file_rewrites_its_references_and_warns_about_no_save() {
    let root = game_with_assets("asset-rename");
    let before = root.files();
    let game_assets = glbs(&before);
    let mod_files = vec![("characters.toml".to_owned(), MOD_CHARACTER.to_owned())];
    let plan = asset_plan(
        &[("game", &before), ("a_mod", &mod_files)],
        &[("game", &game_assets), ("a_mod", &[])],
        "game",
        "bodies/smith",
        "creatures/smith",
    )
    .unwrap();
    assert!(!plan.save_warning, "saves hold no asset paths");
    assert_eq!(
        plan.moved,
        Some((
            "bodies/smith.glb".to_owned(),
            "creatures/smith.glb".to_owned()
        ))
    );
    // `bodies/`'s rule no longer applies; the setting it doesn't name stays as it was.
    assert_eq!(
        plan.settings,
        [SettingChange {
            name: "scale".to_owned(),
            before: toml::Value::Float(2.0),
            after: toml::Value::Float(1.0),
        }]
    );
    // The character's body and the condition's sub-asset, not the other model's path that
    // starts with the same text.
    let changed: Vec<_> = plan
        .changes
        .iter()
        .map(|r| (r.file.as_str(), r.position.to_string()))
        .collect();
    assert_eq!(
        changed,
        [
            ("booth.toml", "line 4, column 20".to_owned()),
            ("characters.toml", "line 4, column 9".to_owned())
        ]
    );
    assert_eq!(plan.broken.len(), 1);
    assert_eq!(
        (plan.broken[0].root.as_str(), plan.broken[0].file.as_str()),
        ("a_mod", "characters.toml")
    );
    assert_eq!(&MOD_CHARACTER[plan.broken[0].range.clone()], "bodies/smith");

    let mut sources = Sources::new(&root.0);
    let batch = sources.commit(&plan.commit).unwrap();
    assert_eq!(sources.undo_len(), 1, "one commit, one undo step");
    // The reload batch holds the texts; the moved model reaches the game by asset hot reload.
    let mut reloaded: Vec<_> = batch.iter().map(|(f, _)| f.as_str()).collect();
    reloaded.sort_unstable();
    assert_eq!(reloaded, ["booth.toml", "characters.toml"]);
    let after = root.files();
    let text = |files: &[(String, String)], name: &str| {
        files
            .iter()
            .find(|(f, _)| f == name)
            .map(|(_, t)| t.clone())
    };
    assert_eq!(text(&after, "bodies/smith.glb"), None);
    assert_eq!(
        text(&after, "creatures/smith.glb").as_deref(),
        Some("glTF model bytes")
    );
    for file in ["booth.toml", "characters.toml"] {
        let ranges: Vec<_> = plan
            .changes
            .iter()
            .filter(|r| r.file == file)
            .map(|r| r.range.clone())
            .collect();
        changed_only_inside(
            &text(&before, file).unwrap(),
            &text(&after, file).unwrap(),
            &ranges,
            "creatures/smith",
        );
    }
    assert!(
        text(&after, "booth.toml")
            .unwrap()
            .contains(r#"heard(\"creatures/smith#idle\")"#)
    );
    assert_eq!(cook_errors(&after, &kinds()), Vec::<String>::new());

    sources.undo().unwrap();
    assert_eq!(
        root.files(),
        before,
        "one undo restores every file and the move"
    );
    sources.redo().unwrap();
    assert_eq!(root.files(), after);
}

// req: ENG-EDIT-012
#[test]
fn renaming_a_placed_entity_warns_about_saves() {
    let place = "[[place]]\nid = \"yard\"\nregion = \"vale\"\nload_distance = 50\n\n[[place.entities]]\nid = \"well\"\nposition = [1.0, 0.0, 2.0]\n";
    let files = vec![("yard.toml".to_owned(), place.to_owned())];
    let well = Renamed::SubEntry {
        kind: "place".to_owned(),
        entry: "yard".to_owned(),
        sub: "well".to_owned(),
    };
    let plan = plan(&[("game", &files)], "game", &well, "fountain").unwrap();
    assert!(plan.save_warning, "a placed entity's persistent ID changes");
    assert_eq!(plan.changes.len(), 1);
    assert_eq!(&place[plan.changes[0].range.clone()], "well");
    assert_eq!(plan.moved, None);
}

// req: ENG-EDIT-035
#[test]
fn asset_renames_to_a_taken_or_invalid_path_and_of_another_roots_assets_are_refused() {
    let root = game_with_assets("asset-refused");
    let files = root.files();
    let assets = glbs(&files);
    let mod_assets = vec!["bodies/troll.glb".to_owned()];
    let roots: [(&str, &[(String, String)]); 2] = [("game", &files), ("a_mod", &[])];
    let both: [(&str, &[String]); 2] = [("game", &assets), ("a_mod", &mod_assets)];
    let refused = |target: &str, path: &str, new: &str| {
        asset_plan(&roots, &both, target, path, new).unwrap_err()
    };
    assert_eq!(
        refused("game", "bodies/smith", "bodies/smithy"),
        RenameError::Exists {
            id: "bodies/smithy".to_owned()
        }
    );
    assert_eq!(
        refused("game", "bodies/smith", "bodies/troll"),
        RenameError::Exists {
            id: "bodies/troll".to_owned()
        },
        "another root's asset has the path"
    );
    assert!(matches!(
        refused("game", "bodies/smith", "Bodies/Smith"),
        RenameError::InvalidPath { .. }
    ));
    assert_eq!(
        refused("a_mod", "bodies/smith", "bodies/smith2"),
        RenameError::OtherRoot {
            root: "game".to_owned()
        }
    );
    assert_eq!(
        refused("game", "bodies/ghost", "bodies/spirit"),
        RenameError::NotFound
    );
    assert_eq!(root.files(), files, "nothing is written");
}

// req: ENG-EDIT-032
#[test]
fn a_commit_that_moves_a_file_and_cannot_write_another_changes_none() {
    let root = game_with_assets("asset-move-fails");
    let before = root.files();
    root.set_read_only("items.toml", true);
    let commit = Commit::new("move and edit")
        .move_file("bodies/smith.glb", "creatures/smith.glb")
        .replace("items.toml", ITEMS, vec![(0..1, "%".to_owned())]);
    let mut sources = Sources::new(&root.0);
    let error = sources.commit(&commit).unwrap_err();
    assert_eq!(error.file(), Some("items.toml"));
    root.set_read_only("items.toml", false);
    assert_eq!(root.files(), before, "the model is back where it was");
    assert_eq!(sources.undo_len(), 0);
    // A move onto an existing file is refused before anything moves.
    let onto = Commit::new("move").move_file("bodies/smith.glb", "bodies/smithy.glb");
    assert!(matches!(
        sources.commit(&onto),
        Err(EditError::Invalid { .. })
    ));
    assert_eq!(root.files(), before);
}
