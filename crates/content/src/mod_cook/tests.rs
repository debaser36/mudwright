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

// req: ENG-DATA-049
#[test]
fn a_bumped_cook_version_cooks_the_mods_again() {
    let dir = Dir::new();
    let shipped = shipped(&dir);
    let cache = dir.0.join("cache");
    let gift = layer("gift", "[[item]]\nid = \"gem\"\nvalue = 3\n");
    let mods = std::slice::from_ref(&gift);
    assert!(!cook_mods(&shipped, mods, &kinds(), &logic(true), &cache).reused);
    assert!(cook_mods(&shipped, mods, &kinds(), &logic(true), &cache).reused);
    // The same kinds, but one kind's cook version is bumped, as a changed check function
    // requires.
    let mut bumped = KindRegistry::with_engine_kinds();
    let mut item = None;
    for k in ["item", "quest"] {
        let mut kind = kinds().get(k).unwrap().clone();
        if k == "item" {
            kind.cook_version += 1;
            item = Some(kind.cook_version);
        }
        bumped.register(kind);
    }
    assert_eq!(item, Some(2));
    assert!(!cook_mods(&shipped, mods, &bumped, &logic(true), &cache).reused);
}

// req: ENG-DATA-053, ENG-DATA-054
#[test]
fn with_no_game_sources_a_mod_is_checked_against_the_decoded_game_entries() {
    let dir = Dir::new();
    let root = dir.0.join("sources");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("game.toml"),
        "[[quest]]\nid = \"smith\"\nvars = { tries = 0 }\n\n[[quest]]\nid = \"talk\"\nwhen = 'quest.smith.tries > 2 and is_late'\n\n[[condition]]\nid = \"is_late\"\nwhen = 'hour() > 20'\n",
    )
    .unwrap();
    let package = dir.0.join("game.mwpk");
    cook_content_mode(&root, &kinds(), &logic(true), &package).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    let shipped = read_all(&Package::open(&package).unwrap()).unwrap();
    // A mod that retypes the variable the game's quest uses is disabled naming that quest.
    let retype = layer(
        "retype",
        "[[quest]]\nid = \"smith\"\nreplace = true\nvars = { tries = false }\n",
    );
    let cook = cook_mods(
        &shipped,
        &[retype],
        &kinds(),
        &logic(true),
        &dir.0.join("c1"),
    );
    assert!(!cook.mods[0].active);
    let e = &cook.mods[0].errors[0];
    assert_eq!(e.location.entry(), "talk", "{e}");
    // A mod that replaces the named condition changes it for the game's quest, which keeps
    // using it by name.
    let late = layer(
        "late",
        "[[condition]]\nid = \"is_late\"\nreplace = true\nwhen = 'hour() > 18'\n",
    );
    let cook = cook_mods(&shipped, &[late], &kinds(), &logic(true), &dir.0.join("c2"));
    assert!(cook.mods[0].active, "{:?}", cook.mods[0].errors);
    let talk = cook.content.iter().find(|c| c.entry.id == "talk").unwrap();
    assert!(
        talk.conditions[0]
            .1
            .named
            .iter()
            .any(|(n, _)| n == "is_late")
    );
    let late = cook
        .content
        .iter()
        .find(|c| c.entry.id == "is_late")
        .unwrap();
    assert!(late.entry.file.starts_with("mods/late/"));
}

// req: ENG-MOD-013
#[test]
fn a_reused_mod_cook_keeps_and_logs_its_conflicts() {
    let dir = Dir::new();
    let shipped = shipped(&dir);
    let mods = [
        layer(
            "a",
            "[[item]]\nid = \"sword\"\npatch = true\nstats = { damage = 7 }\n",
        ),
        layer(
            "b",
            "[[item]]\nid = \"sword\"\npatch = true\nstats = { damage = 9 }\n",
        ),
    ];
    let cache = dir.0.join("cache");
    let first = cook_mods(&shipped, &mods, &kinds(), &logic(true), &cache);
    assert!(!first.reused);
    assert_eq!(first.conflicts.len(), 1);
    assert_eq!(first.conflicts[0].path, "stats.damage");
    crate::testlog::capture_log();
    let again = cook_mods(&shipped, &mods, &kinds(), &logic(true), &cache);
    assert!(again.reused);
    assert_eq!(again.conflicts, first.conflicts);
    assert!(
        crate::testlog::take_logged()
            .iter()
            .any(|(_, m)| m.contains("conflict") && m.contains("`stats.damage`"))
    );
}

// req: ENG-MOD-018
#[test]
fn reordering_mods_cooks_their_data_content_again() {
    let dir = Dir::new();
    let shipped = shipped(&dir);
    let cache = dir.0.join("cache");
    let a = layer("mod_a", "[[quest]]\nid = \"a_quest\"\n");
    let b = layer("mod_b", "[[quest]]\nid = \"b_quest\"\n");
    let cook = |mods: &[Layer]| cook_mods(&shipped, mods, &kinds(), &logic(true), &cache);
    let first = cook(&[a.clone(), b.clone()]);
    assert!(
        !first.reused && first.mods.iter().all(|m| m.active),
        "{:?}",
        first.mods
    );
    assert!(cook(&[a.clone(), b.clone()]).reused);
    // The swapped list validates and merges every mod again, in its new order.
    let swapped = cook(&[b, a]);
    assert!(!swapped.reused);
    let order: Vec<&str> = swapped.mods.iter().map(|m| m.mod_id.as_str()).collect();
    assert_eq!(order, ["mod_b", "mod_a"]);
}
