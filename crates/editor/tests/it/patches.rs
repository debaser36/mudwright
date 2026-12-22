//! Edits to an entry of the game's root with a test mod's root as target: patches written in
//! the mod's root, the fields they mark, reverting them, and the replacement a removal needs,
//! checked through the content stack (ENG-EDIT, Content roots; ADR-0031).

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use mudwright_content::{
    ContentKind, Field, FieldType, KindRegistry, Layer, LogicRegistry, Schema, StackReport, Value,
    ValueKind, parse_source, validate_stack,
};
use mudwright_editor::{Access, Commit, EditError, Foreign, Removal, RootFiles, Roots, Sources};

const SWORD: &str = "\
# The game's weapons.
[[item]]
id = \"sword\"
name = \"Sword\"
damage = 5
weight = 2.0

[[item.parts]]
id = \"blade\"
sharp = 3

[[item.parts]]
id = \"hilt\"
sharp = 0
";

/// A content root in the temporary directory, removed when dropped.
struct Root(PathBuf);

impl Root {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir()
            .join("mudwright-editor-patches")
            .join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let root = Self(dir);
        for (file, text) in files {
            root.write(file, text);
        }
        root
    }

    fn write(&self, file: &str, text: &str) {
        fs::write(self.0.join(file), text).unwrap();
    }

    fn read(&self, file: &str) -> Option<String> {
        fs::read_to_string(self.0.join(file)).ok()
    }

    /// Every file with its text, sorted.
    fn files(&self) -> Vec<(String, String)> {
        let mut out: Vec<_> = fs::read_dir(&self.0)
            .unwrap()
            .flatten()
            .map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                (name, fs::read_to_string(e.path()).unwrap())
            })
            .collect();
        out.sort();
        out
    }

    /// Every file with the hash of its bytes.
    fn hashes(&self) -> Vec<(String, u64)> {
        self.files()
            .into_iter()
            .map(|(name, text)| {
                let mut h = DefaultHasher::new();
                text.as_bytes().hash(&mut h);
                (name, h.finish())
            })
            .collect()
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn kinds() -> KindRegistry {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(ContentKind {
        name: "item".to_owned(),
        schema: Schema::new(vec![
            Field::required("name", FieldType::Text),
            Field::required("damage", FieldType::Int),
            Field::optional("weight", FieldType::Float),
            Field::optional(
                "parts",
                FieldType::SubEntries(Schema::new(vec![Field::optional("sharp", FieldType::Int)])),
            ),
        ]),
        cook_version: 1,
        check: None,
    });
    kinds
}

/// The game's content, then the test mod's, as the content stack merges them.
fn stack(game: &Root, modded: &Root, kinds: &KindRegistry) -> StackReport {
    let layers = [
        Layer {
            mod_id: None,
            files: game.files(),
        },
        Layer {
            mod_id: Some("tweaks".to_owned()),
            files: modded
                .files()
                .into_iter()
                .map(|(name, text)| (format!("tweaks/{name}"), text))
                .collect(),
        },
    ];
    let report = validate_stack(&layers, kinds, &LogicRegistry::new());
    assert!(
        report.content.errors.is_empty(),
        "{:?}",
        report.content.errors
    );
    assert!(
        report.mods.iter().all(|m| m.active),
        "the mod is disabled: {:?}",
        report.mods
    );
    report
}

fn merged(report: &StackReport) -> Value {
    report
        .content
        .get("item", "sword")
        .unwrap()
        .entry
        .fields
        .clone()
}

/// The sword as the editor sees it, with the mod's root as target.
fn sword(game: &Root, modded: &Root, kinds: &KindRegistry) -> Foreign {
    let report = stack(game, modded, kinds);
    let files = modded.files();
    let target = RootFiles {
        name: "tweaks",
        files: &files,
    };
    Foreign::new(
        "item",
        "sword",
        "items.toml",
        &merged(&report),
        &target,
        kinds,
    )
}

fn p(path: &str) -> Vec<String> {
    path.split('.').map(str::to_owned).collect()
}

fn get<'v>(value: &'v Value, path: &str) -> Option<&'v ValueKind> {
    let mut v = value;
    for seg in path.split('.') {
        v = match &v.kind {
            ValueKind::Array(items) => items
                .iter()
                .find(|i| i.get("id").and_then(Value::as_str) == Some(seg))?,
            _ => v.get(seg)?,
        };
    }
    Some(&v.kind)
}

/// The keys of the mod's entry for the sword, as its file holds them.
fn mod_entry(modded: &Root, kinds: &KindRegistry) -> Option<Value> {
    let text = modded.read("items.toml")?;
    parse_source("items.toml", &text, kinds)
        .entries
        .into_iter()
        .find(|e| e.kind == "item" && e.id == "sword")
        .map(|e| e.fields)
}

/// A table's keys, sorted.
fn keys(value: &Value) -> Vec<&str> {
    let mut out: Vec<&str> = match &value.kind {
        ValueKind::Table(fields) => fields.iter().map(|(k, _, _)| k.as_str()).collect(),
        _ => Vec::new(),
    };
    out.sort_unstable();
    out
}

/// The marked field paths, sorted.
fn marks(item: &Foreign) -> Vec<Vec<String>> {
    let mut out = item.marks();
    out.sort();
    out
}

// req: ENG-EDIT-009
#[test]
fn the_editor_writes_only_inside_its_target_root() {
    let kinds = kinds();
    let game = Root::new("only-inside-game", &[("items.toml", SWORD)]);
    let modded = Root::new("only-inside-mod", &[]);
    let before = game.hashes();
    // With the mod's root as target, a game entry is edited through a patch.
    let roots = Roots::new("game", &["tweaks"], "tweaks");
    assert_eq!(roots.access("game"), Access::Patch);
    assert_eq!(roots.access("tweaks"), Access::Own);
    let mut sources = Sources::new(modded.path());
    let commit = sword(&game, &modded, &kinds)
        .set(&p("damage"), ValueKind::Int(7))
        .unwrap();
    let batch = sources.commit(&commit).unwrap();
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].0, "items.toml");
    let patch = mod_entry(&modded, &kinds).expect("a patch entry in the mod's root");
    assert_eq!(get(&patch, "patch"), Some(&ValueKind::Bool(true)));
    // Every further edit, its revert, and its undo leave the game's root as it was.
    let commit = sword(&game, &modded, &kinds)
        .set(&p("parts.blade.sharp"), ValueKind::Int(9))
        .unwrap();
    sources.commit(&commit).unwrap();
    let commit = sword(&game, &modded, &kinds).revert(&p("damage")).unwrap();
    sources.commit(&commit).unwrap();
    sources.undo().unwrap();
    assert_eq!(game.hashes(), before);

    // With the game's root as target and the mod active, a mod entry offers no edit or
    // copy command.
    let roots = Roots::new("game", &["tweaks"], "game");
    let access = roots.access("tweaks");
    assert_eq!(access, Access::ReadOnly);
    assert!(!access.can_edit());
    assert!(!access.can_copy());
    // A root the load order doesn't hold is read-only too.
    assert_eq!(roots.access("other"), Access::ReadOnly);
}

// req: ENG-EDIT-009
#[test]
fn a_file_name_leading_outside_the_target_root_is_refused_and_writes_nothing() {
    let modded = Root::new("outside-mod", &[]);
    let parent = modded.path().parent().unwrap().to_owned();
    let mut sources = Sources::new(modded.path());
    for file in [
        "../x.toml",
        "a/../../b.toml",
        "./x.toml",
        "a//x.toml",
        "..\\x.toml",
        "C:x.toml",
        "",
    ] {
        let commit = Commit::new("escape").replace(file, "", vec![(0..0, "x = 1\n".to_owned())]);
        let err = sources.commit(&commit).unwrap_err();
        assert!(
            matches!(&err, EditError::OutsideRoot { file: f } if f == file),
            "{file:?}: {err:?}"
        );
    }
    assert!(!parent.join("x.toml").exists());
    assert!(!parent.join("b.toml").exists());
    assert!(!parent.parent().unwrap().join("b.toml").exists());
    assert!(modded.files().is_empty());
    assert_eq!(sources.undo_len(), 0);
}

// req: ENG-EDIT-027
#[test]
fn a_patch_holds_only_the_changed_field_and_survives_a_game_update() {
    let kinds = kinds();
    let game = Root::new("only-changed-game", &[("items.toml", SWORD)]);
    let modded = Root::new("only-changed-mod", &[]);
    let mut sources = Sources::new(modded.path());
    let commit = sword(&game, &modded, &kinds)
        .set(&p("damage"), ValueKind::Int(7))
        .unwrap();
    sources.commit(&commit).unwrap();
    let patch = mod_entry(&modded, &kinds).unwrap();
    assert_eq!(keys(&patch), ["damage", "id", "patch"]);
    assert_eq!(get(&patch, "id"), Some(&ValueKind::String("sword".into())));
    assert_eq!(get(&patch, "patch"), Some(&ValueKind::Bool(true)));
    assert_eq!(get(&patch, "damage"), Some(&ValueKind::Int(7)));

    // A later edit to the same entry extends that patch.
    let commit = sword(&game, &modded, &kinds)
        .set(&p("parts.hilt.sharp"), ValueKind::Int(1))
        .unwrap();
    sources.commit(&commit).unwrap();
    let patch = mod_entry(&modded, &kinds).unwrap();
    assert_eq!(keys(&patch), ["damage", "id", "parts", "patch"]);
    assert_eq!(get(&patch, "parts.blade"), None);

    // A game update changes a different field: the merged item has both changes.
    game.write("items.toml", &SWORD.replace("weight = 2.0", "weight = 3.5"));
    let item = merged(&stack(&game, &modded, &kinds));
    assert_eq!(get(&item, "damage"), Some(&ValueKind::Int(7)));
    assert_eq!(get(&item, "weight"), Some(&ValueKind::Float(3.5)));
    assert_eq!(get(&item, "parts.hilt.sharp"), Some(&ValueKind::Int(1)));
    assert_eq!(get(&item, "parts.blade.sharp"), Some(&ValueKind::Int(3)));
}

// req: ENG-EDIT-028
#[test]
fn the_inspector_marks_the_patched_fields_and_reverting_the_last_deletes_the_patch() {
    let kinds = kinds();
    let game = Root::new("marks-game", &[("items.toml", SWORD)]);
    let modded = Root::new("marks-mod", &[]);
    let unpatched = merged(&stack(&game, &modded, &kinds));
    let mut sources = Sources::new(modded.path());
    assert!(sword(&game, &modded, &kinds).marks().is_empty());

    // Two fields changed, one of them inside a sub-entry: exactly those two are marked.
    for (path, value) in [
        ("damage", ValueKind::Int(7)),
        ("parts.blade.sharp", ValueKind::Int(9)),
    ] {
        let commit = sword(&game, &modded, &kinds).set(&p(path), value).unwrap();
        sources.commit(&commit).unwrap();
    }
    let item = sword(&game, &modded, &kinds);
    assert!(item.is_patched());
    assert_eq!(marks(&item), [p("damage"), p("parts.blade.sharp")]);
    assert!(item.is_marked(&p("parts")));
    assert!(!item.is_marked(&p("weight")));
    assert!(!item.is_marked(&p("parts.hilt.sharp")));
    // Reverting a field the patch doesn't set is refused.
    assert!(item.revert(&p("weight")).is_err());

    // Reverting both restores the game's values and leaves no patch for the item.
    sources
        .commit(&item.revert(&p("parts.blade.sharp")).unwrap())
        .unwrap();
    let item = sword(&game, &modded, &kinds);
    assert_eq!(item.marks(), [p("damage")]);
    assert_eq!(
        get(&merged(&stack(&game, &modded, &kinds)), "parts.blade.sharp"),
        Some(&ValueKind::Int(3))
    );
    sources.commit(&item.revert(&p("damage")).unwrap()).unwrap();
    assert_eq!(mod_entry(&modded, &kinds), None);
    assert!(modded.files().is_empty(), "the patch's file is left empty");
    assert_eq!(merged(&stack(&game, &modded, &kinds)), unpatched);
    assert!(sword(&game, &modded, &kinds).marks().is_empty());
}

// req: ENG-EDIT-029
#[test]
fn removing_a_sub_entry_of_a_patched_item_asks_before_replacing_the_patch() {
    let kinds = kinds();
    let game = Root::new("removal-game", &[("items.toml", SWORD)]);
    let modded = Root::new("removal-mod", &[]);
    let mut sources = Sources::new(modded.path());
    let commit = sword(&game, &modded, &kinds)
        .set(&p("damage"), ValueKind::Int(7))
        .unwrap();
    sources.commit(&commit).unwrap();
    let patched = modded.read("items.toml").unwrap();

    // The removal shows a confirmation; cancelling it leaves the patch unchanged.
    let removal = sword(&game, &modded, &kinds)
        .remove(&p("parts.hilt"))
        .unwrap();
    let Removal::Confirm(confirm) = removal else {
        panic!("removing from a patched entry commits without asking: {removal:?}");
    };
    assert!(
        confirm.message.contains("parts.hilt"),
        "{}",
        confirm.message
    );
    drop(confirm);
    assert_eq!(modded.read("items.toml").unwrap(), patched);
    assert_eq!(sources.undo_len(), 1);

    // Confirming writes a replacement holding the merged entry without that sub-entry.
    let Removal::Confirm(confirm) = sword(&game, &modded, &kinds)
        .remove(&p("parts.hilt"))
        .unwrap()
    else {
        panic!("no confirmation");
    };
    sources.commit(&confirm.commit).unwrap();
    let copy = mod_entry(&modded, &kinds).unwrap();
    assert_eq!(get(&copy, "replace"), Some(&ValueKind::Bool(true)));
    assert_eq!(get(&copy, "patch"), None);
    let item = merged(&stack(&game, &modded, &kinds));
    assert_eq!(get(&item, "damage"), Some(&ValueKind::Int(7)));
    assert_eq!(get(&item, "name"), Some(&ValueKind::String("Sword".into())));
    assert_eq!(get(&item, "weight"), Some(&ValueKind::Float(2.0)));
    assert_eq!(get(&item, "parts.blade.sharp"), Some(&ValueKind::Int(3)));
    assert_eq!(get(&item, "parts.hilt"), None);

    // From then on the entry is a replacement: every field is marked as the mod's, and a
    // further removal commits without asking.
    let item = sword(&game, &modded, &kinds);
    assert!(item.is_replaced());
    assert_eq!(
        marks(&item),
        [p("damage"), p("name"), p("parts.blade.sharp"), p("weight")]
    );
    let Removal::Commit(commit) = item.remove(&p("weight")).unwrap() else {
        panic!("a replacement's removal asks");
    };
    sources.commit(&commit).unwrap();
    let item = merged(&stack(&game, &modded, &kinds));
    assert_eq!(get(&item, "weight"), None);
    assert_eq!(get(&item, "damage"), Some(&ValueKind::Int(7)));
}

// req: ENG-EDIT-029
#[test]
fn removing_a_field_of_an_unpatched_entry_asks_too() {
    let kinds = kinds();
    let game = Root::new("removal-plain-game", &[("items.toml", SWORD)]);
    let modded = Root::new("removal-plain-mod", &[]);
    let Removal::Confirm(confirm) = sword(&game, &modded, &kinds).remove(&p("weight")).unwrap()
    else {
        panic!("no confirmation");
    };
    assert!(modded.files().is_empty());
    Sources::new(modded.path()).commit(&confirm.commit).unwrap();
    let item = merged(&stack(&game, &modded, &kinds));
    assert_eq!(get(&item, "weight"), None);
    assert_eq!(get(&item, "parts.hilt.sharp"), Some(&ValueKind::Int(0)));
}
