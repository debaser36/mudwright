use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use super::*;
use crate::cooked::cook_content_mode;
use crate::logic::Type;
use crate::schema::{ContentKind, Field, FieldType, Schema};
use crate::value::ValueKind;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-mod-cook-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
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
            Field::optional(
                "stats",
                FieldType::Table(Schema::new(vec![
                    Field::optional("damage", FieldType::Int),
                    Field::optional("speed", FieldType::Int),
                ])),
            ),
        ]),
        cook_version: 1,
        check: None,
    });
    kinds.register(ContentKind {
        name: "quest".to_owned(),
        schema: Schema::new(vec![
            Field::optional("when", FieldType::Condition),
            Field::optional("effects", FieldType::Effects),
        ]),
        cook_version: 1,
        check: None,
    });
    kinds
}

fn logic(give_takes_an_item: bool) -> LogicRegistry {
    let mut r = LogicRegistry::new();
    r.query("hour", vec![], Type::Int);
    let param = if give_takes_an_item {
        Type::Entry("item".to_owned())
    } else {
        Type::Int
    };
    r.effect("give_item", vec![param]);
    r
}

const GAME: &str = "[[item]]\nid = \"sword\"\nvalue = 10\nweight = 2.5\nname = \"Sword\"\nstats = { damage = 5, speed = 3 }\n\n[[quest]]\nid = \"smith\"\nwhen = 'hour() > 8'\n";

/// The game's content as a release build has it: cooked into a package, no sources.
fn shipped(dir: &Dir) -> Vec<Checked> {
    let root = dir.0.join("sources");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("game.toml"), GAME).unwrap();
    let package = dir.0.join("game.mwpk");
    cook_content_mode(&root, &kinds(), &logic(true), &package).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    read_all(&Package::open(&package).unwrap()).unwrap()
}

fn layer(id: &str, text: &str) -> Layer {
    Layer {
        mod_id: Some(id.to_owned()),
        files: vec![(format!("mods/{id}/content.toml"), text.to_owned())],
    }
}

fn field<'a>(content: &'a [Checked], id: &str, key: &str) -> Option<&'a ValueKind> {
    let c = content.iter().find(|c| c.entry.id == id)?;
    c.entry.fields.get(key).map(|v| &v.kind)
}

// req: ENG-DATA-058
#[test]
fn a_patch_merges_into_a_shipped_entry_from_its_cooked_form() {
    let dir = Dir::new();
    let shipped = shipped(&dir);
    let patch = layer(
        "heavier",
        "[[item]]\nid = \"sword\"\npatch = true\nweight = 4.0\nstats = { speed = 1 }\n",
    );
    let cook = cook_mods(
        &shipped,
        &[patch],
        &kinds(),
        &logic(true),
        &dir.0.join("cache"),
    );
    assert!(cook.mods[0].active, "{:?}", cook.mods[0].errors);
    let content = &cook.content;
    assert_eq!(
        field(content, "sword", "weight"),
        Some(&ValueKind::Float(4.0))
    );
    assert_eq!(field(content, "sword", "value"), Some(&ValueKind::Int(10)));
    assert_eq!(
        field(content, "sword", "name"),
        Some(&ValueKind::String("Sword".to_owned()))
    );
    let stats = content
        .iter()
        .find(|c| c.entry.id == "sword")
        .and_then(|c| c.entry.fields.get("stats"))
        .unwrap();
    assert_eq!(
        stats.get("damage").map(|v| &v.kind),
        Some(&ValueKind::Int(5))
    );
    assert_eq!(
        stats.get("speed").map(|v| &v.kind),
        Some(&ValueKind::Int(1))
    );
    // The game's other entries keep their compiled logic.
    let quest = content.iter().find(|c| c.entry.id == "smith").unwrap();
    assert_eq!(quest.conditions.len(), 1);
}

// req: ENG-DATA-049
#[test]
fn a_cooked_mod_is_reused_until_the_game_build_changes() {
    let dir = Dir::new();
    let shipped = shipped(&dir);
    let cache = dir.0.join("cache");
    let gift = layer(
        "gift",
        "[[quest]]\nid = \"gift\"\neffects = ['give_item(sword)']\n",
    );
    let first = cook_mods(
        &shipped,
        std::slice::from_ref(&gift),
        &kinds(),
        &logic(true),
        &cache,
    );
    assert!(!first.reused && first.mods[0].active, "{:?}", first.mods);
    // A restart with nothing changed reuses the cooked mod.
    let again = cook_mods(
        &shipped,
        std::slice::from_ref(&gift),
        &kinds(),
        &logic(true),
        &cache,
    );
    assert!(again.reused);
    assert_eq!(again.mods, first.mods);
    let ids = |c: &ModCook| {
        let mut ids: Vec<String> = c.content.iter().map(|c| c.entry.id.clone()).collect();
        ids.sort();
        ids
    };
    assert_eq!(ids(&again), ids(&first));
    // A changed mod source cooks again.
    let edited = layer(
        "gift",
        "[[quest]]\nid = \"gift\"\neffects = ['give_item(sword)', 'give_item(sword)']\n",
    );
    assert!(
        !cook_mods(
            &shipped,
            std::slice::from_ref(&edited),
            &kinds(),
            &logic(true),
            &cache
        )
        .reused
    );
    // A new game build whose effect signature changed cooks it again and reports the
    // mismatch as invalid content.
    let new_build = cook_mods(
        &shipped,
        std::slice::from_ref(&edited),
        &kinds(),
        &logic(false),
        &cache,
    );
    assert!(!new_build.reused);
    assert!(!new_build.mods[0].active);
    let error = &new_build.mods[0].errors[0];
    assert_eq!(
        (error.location.entry(), error.location.mod_id()),
        ("gift", Some("gift"))
    );
    assert!(error.message.contains("`sword`"), "{error}");
    // That result is cached too, errors included.
    let cached = cook_mods(
        &shipped,
        std::slice::from_ref(&edited),
        &kinds(),
        &logic(false),
        &cache,
    );
    assert!(cached.reused);
    assert_eq!(cached.mods, new_build.mods);
}
