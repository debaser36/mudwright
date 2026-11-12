use std::sync::atomic::{AtomicU32, Ordering};

use super::*;
use crate::schema::{ContentKind, Field, FieldType, Schema};

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-content-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn kinds() -> KindRegistry {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(ContentKind {
        name: "item".to_owned(),
        schema: Schema::new(vec![
            Field::optional("value", FieldType::Int),
            Field::optional("weight", FieldType::Float),
            Field::optional("name", FieldType::PlayerText),
        ]),
        cook_version: 1,
        check: None,
    });
    kinds.register(ContentKind {
        name: "quest".to_owned(),
        schema: Schema::new(vec![
            Field::optional("reward", FieldType::EntryRef("item".to_owned())),
            Field::optional("when", FieldType::Condition),
            Field::optional("effects", FieldType::Effects),
            Field::optional(
                "steps",
                FieldType::SubEntries(Schema::new(vec![Field::optional(
                    "when",
                    FieldType::Condition,
                )])),
            ),
        ]),
        cook_version: 1,
        check: None,
    });
    kinds
}

fn logic() -> LogicRegistry {
    let mut r = LogicRegistry::new();
    r.query("has_item", vec![Type::Entry("item".to_owned())], Type::Bool);
    r.query("hour", vec![], Type::Int);
    r.effect("give_item", vec![Type::Entry("item".to_owned())]);
    r
}

const ITEMS: &str = "[[item]]\nid = \"sword\"\nvalue = 10\nweight = 2.5\nname = \"Sword\"\n\n[[item]]\nid = \"letter\"\n";
const QUESTS: &str = r#"[[quest]]
id = "smith"
reward = "sword"
vars = { tries = 0, asked = false }
when = 'has_item(letter) and (hour() > 8 or not asked) and tries + 1 <= 3'
effects = ['give_item(sword)', 'tries = tries + 1', 'asked = true']
steps = [{ id = "ask", when = 'asked' }, { id = "fetch" }]

[[condition]]
id = "is_night"
when = 'hour() > 20'
"#;

fn validated(files: &[(&str, &str)]) -> Validated {
    let files: Vec<(String, String)> = files
        .iter()
        .map(|(f, t)| ((*f).to_owned(), (*t).to_owned()))
        .collect();
    let v = validate(&files, &kinds(), &logic());
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    v
}

// req: ENG-DATA-026
#[test]
fn a_cooked_entry_decodes_to_the_same_compiled_logic() {
    let v = validated(&[("items.toml", ITEMS), ("quests.toml", QUESTS)]);
    for checked in v.entries.values() {
        let bytes = encode(checked);
        let back = decode(&bytes, "pkg").unwrap();
        assert_eq!(back.conditions, checked.conditions);
        assert_eq!(back.effects, checked.effects);
        assert_eq!(back.entry.kind, checked.entry.kind);
        assert_eq!(back.entry.id, checked.entry.id);
        assert_eq!(
            back.entry
                .sub_entries
                .iter()
                .map(|s| (&s.field, &s.id))
                .collect::<Vec<_>>(),
            checked
                .entry
                .sub_entries
                .iter()
                .map(|s| (&s.field, &s.id))
                .collect::<Vec<_>>()
        );
        assert_eq!(back.vars.len(), checked.vars.len());
        assert_eq!(encode(&back), bytes, "the field tree and variables survive");
    }
    let quest = v.get("quest", "smith").unwrap();
    assert_eq!(quest.effects[0].1.len(), 3);
}

// req: ENG-DATA-003
#[test]
fn moving_an_entry_to_another_file_changes_neither_its_key_nor_its_bytes() {
    let a = validated(&[("items.toml", ITEMS), ("quests.toml", QUESTS)]);
    let b = validated(&[
        ("misc/other.toml", ITEMS),
        ("places/smithy/quests.toml", QUESTS),
    ]);
    let kinds = KindRegistry::with_engine_kinds();
    let (a, b) = (cook_entries(&a, &kinds), cook_entries(&b, &kinds));
    assert_eq!(a, b);
    assert!(a.iter().any(|x| x.id == entry_key("quest", "smith")));
}

// req: ENG-DATA-008
#[test]
fn a_cook_with_invalid_content_fails_and_writes_no_package() {
    let root = Dir::new();
    root.write("items.toml", ITEMS);
    root.write(
        "quests/q.toml",
        "[[quest]]\nid = \"smith\"\nreward = \"hammer\"\n",
    );
    let out = Dir::new();
    let package = out.0.join("content.mwpk");
    let Err(CookFailure::Invalid(errors)) =
        cook_content_mode(&root.0, &kinds(), &logic(), &package)
    else {
        panic!("the cook succeeds");
    };
    assert_eq!(errors.len(), 1);
    assert!(
        errors[0].to_string().contains("quests/q.toml"),
        "{}",
        errors[0]
    );
    assert!(!package.exists(), "no package is created");
    // An existing package stays unchanged.
    std::fs::write(&package, b"earlier package").unwrap();
    assert!(cook_content_mode(&root.0, &kinds(), &logic(), &package).is_err());
    assert_eq!(std::fs::read(&package).unwrap(), b"earlier package");
    // Fixed, the cook writes the package.
    root.write("quests/q.toml", QUESTS);
    assert_eq!(
        cook_content_mode(&root.0, &kinds(), &logic(), &package).unwrap(),
        4
    );
    let p = Package::open(&package).unwrap();
    let smith = read_entry(&p, "quest", "smith").unwrap();
    assert_eq!(smith.effects.len(), 1);
    assert_eq!(read_all(&p).unwrap().len(), 4);
}

// req: ENG-ASSET-047
#[test]
fn a_failed_read_of_an_entry_returns_an_error_naming_it() {
    let root = Dir::new();
    root.write("items.toml", ITEMS);
    let out = Dir::new();
    let package = out.0.join("content.mwpk");
    cook_content_mode(&root.0, &kinds(), &logic(), &package).unwrap();
    let block = {
        let p = Package::open(&package).unwrap();
        p.entry(entry_key("item", "sword")).unwrap().parts[0].blocks[0]
    };
    let mut bytes = std::fs::read(&package).unwrap();
    bytes[block.offset as usize + 2] ^= 0xff;
    std::fs::write(&package, bytes).unwrap();
    let p = Package::open(&package).unwrap();
    let e = read_entry(&p, "item", "sword").unwrap_err();
    assert_eq!(e.entry, "item:sword");
    assert!(e.to_string().contains("`item:sword`"), "{e}");
    assert!(
        read_entry(&p, "item", "letter").is_ok(),
        "other entries read"
    );
    let e = read_entry(&p, "item", "shield").unwrap_err();
    assert!(e.to_string().contains("`item:shield`"), "{e}");
    // Bytes that pass the checksum but don't decode fail the same way.
    assert!(decode(&[FORMAT, 9, 0, 0, 0], "pkg").is_err());
    let mut deep = vec![FORMAT, 0, 0, 0, 0, 0, 0, 0, 0];
    deep.extend(std::iter::repeat_n(5u8, 0).chain([5, 1, 0, 0, 0].repeat(10_000)));
    assert!(
        decode(&deep, "pkg")
            .unwrap_err()
            .contains("nests too deeply")
    );
}

// req: ENG-DATA-001
#[test]
fn three_items_in_one_file_cook_and_read_back_by_id() {
    let root = Dir::new();
    root.write(
        "items.toml",
        "[[item]]\nid = \"sword\"\nvalue = 1\n\n[[item]]\nid = \"shield\"\nvalue = 2\n\n[[item]]\nid = \"letter\"\nvalue = 3\n",
    );
    let out = Dir::new();
    let package = out.0.join("content.mwpk");
    assert_eq!(
        cook_content_mode(&root.0, &kinds(), &logic(), &package).unwrap(),
        3
    );
    let p = Package::open(&package).unwrap();
    for (id, value) in [("sword", 1), ("shield", 2), ("letter", 3)] {
        let entry = read_entry(&p, "item", id).unwrap();
        assert_eq!(
            entry.entry.fields.get("value").map(|v| &v.kind),
            Some(&ValueKind::Int(value))
        );
    }
}
