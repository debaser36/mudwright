//! Patches and conflicts across the stack (ENG-MOD, Patches and conflicts; ADR-0031).

use mudwright_core::Position;

use super::*;
use crate::cooked::{CookFailure, cook_content_mode};
use crate::index::check_root;
use crate::schema::{ContentKind, Field};
use crate::testlog::{capture_log, take_logged};
use crate::validate::validate_entries;

fn kinds() -> KindRegistry {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(ContentKind {
        name: "slot".to_owned(),
        schema: Schema::default(),
        cook_version: 1,
        check: None,
    });
    kinds.register(ContentKind {
        name: "item".to_owned(),
        schema: Schema::new(vec![
            Field::optional("name", FieldType::Text),
            Field::optional("model", FieldType::Text),
            Field::optional("weight", FieldType::Int),
            Field::optional(
                "slots",
                FieldType::List(Box::new(FieldType::EntryRef("slot".to_owned()))),
            ),
            Field::optional("components", FieldType::Components),
        ]),
        cook_version: 1,
        check: None,
    });
    kinds.register(ContentKind {
        name: "quest".to_owned(),
        schema: Schema::new(vec![
            Field::optional("tags", FieldType::List(Box::new(FieldType::Text))),
            Field::optional("components", FieldType::Components),
            Field::optional(
                "steps",
                FieldType::SubEntries(Schema::new(vec![
                    Field::optional("goal", FieldType::Text),
                    Field::optional("count", FieldType::Int),
                ])),
            ),
        ]),
        cook_version: 1,
        check: None,
    });
    kinds
}

fn game_with(weight: i64) -> Layer {
    Layer {
        mod_id: None,
        files: vec![(
            "game/items.toml".to_owned(),
            format!(
                "[[slot]]\nid = \"hand\"\n\n[[item]]\nid = \"iron_sword\"\nname = \"Iron sword\"\n\
                 model = \"models/sword.glb\"\nweight = {weight}\nslots = [\"hand\"]\n\
                 components = {{ game_weapon = {{ damage = 10, speed = 2 }} }}\n"
            ),
        )],
    }
}

fn game() -> Layer {
    game_with(3)
}

fn mod_layer(id: &str, text: &str) -> Layer {
    Layer {
        mod_id: Some(id.to_owned()),
        files: vec![(format!("mods/{id}/items.toml"), text.to_owned())],
    }
}

const PATCH_DAMAGE_14: &str = "[[item]]\nid = \"iron_sword\"\npatch = true\n\
                               components = { game_weapon = { damage = 14 } }\n";

fn run(layers: &[Layer]) -> StackReport {
    validate_stack(layers, &kinds(), &LogicRegistry::new())
}

fn sword(report: &StackReport) -> &Value {
    &report
        .content
        .get("item", "iron_sword")
        .unwrap()
        .entry
        .fields
}

fn damage(report: &StackReport) -> &ValueKind {
    &sword(report)
        .get("components")
        .and_then(|c| c.get("game_weapon"))
        .and_then(|w| w.get("damage"))
        .unwrap()
        .kind
}

fn int(v: Option<&Value>) -> Option<i64> {
    match v?.kind {
        ValueKind::Int(i) => Some(i),
        _ => None,
    }
}

/// Every field of an entry but `components`, as the game has them, with spans dropped.
fn plain(fields: &Value) -> Vec<(String, String)> {
    let ValueKind::Table(t) = &fields.kind else {
        return Vec::new();
    };
    t.iter()
        .filter(|(k, _, _)| !matches!(k.as_str(), "components" | "patch"))
        .map(|(k, _, v)| (k.clone(), format!("{:?}", strip(v))))
        .collect()
}

fn strip(v: &Value) -> ValueKind {
    match &v.kind {
        ValueKind::Array(items) => ValueKind::Array(
            items
                .iter()
                .map(|i| Value {
                    kind: strip(i),
                    span: 0..0,
                })
                .collect(),
        ),
        k => k.clone(),
    }
}

// req: ENG-MOD-008
#[test]
fn a_patch_changes_only_its_fields_and_follows_a_game_update() {
    let base = run(&[game()]);
    let report = run(&[game(), mod_layer("sharp", PATCH_DAMAGE_14)]);
    assert!(report.mods[0].active, "{:?}", report.mods);
    assert_eq!(damage(&report), &ValueKind::Int(14));
    // Every other field equals the game's, the weapon's speed included.
    let mut game_plain = plain(sword(&base));
    let mut modded_plain = plain(sword(&report));
    game_plain.sort();
    modded_plain.sort();
    assert_eq!(modded_plain, game_plain);
    let speed = |r: &StackReport| {
        int(sword(r)
            .get("components")
            .and_then(|c| c.get("game_weapon"))
            .and_then(|w| w.get("speed")))
    };
    assert_eq!(speed(&report), Some(2));

    // A game update changes the weight; the mod stays active and the new weight shows.
    let updated = run(&[game_with(5), mod_layer("sharp", PATCH_DAMAGE_14)]);
    assert!(updated.mods[0].active);
    assert_eq!(int(sword(&updated).get("weight")), Some(5));
    assert_eq!(damage(&updated), &ValueKind::Int(14));
}

// req: ENG-MOD-009
#[test]
fn a_patch_merges_tables_by_key_sub_entries_by_id_and_replaces_arrays() {
    let game = Layer {
        mod_id: None,
        files: vec![(
            "game/quests.toml".to_owned(),
            "[[quest]]\nid = \"hunt\"\ntags = [\"a\", \"b\", \"c\"]\n\
             components = { game_track = { color = \"red\", icon = \"x\" } }\n\
             steps = [{ id = \"s1\", goal = \"Find\", count = 1 }, { id = \"s2\", goal = \"Kill\", count = 2 }]\n"
                .to_owned(),
        )],
    };
    let patch = mod_layer(
        "more",
        "[[quest]]\nid = \"hunt\"\npatch = true\ntags = [\"z\"]\n\
         components = { game_track = { color = \"blue\" } }\n\
         steps = [{ id = \"s1\", count = 5 }, { id = \"s3\", goal = \"Return\" }]\n",
    );
    let report = run(&[game, patch]);
    assert!(report.mods[0].active, "{:?}", report.mods);
    let quest = &report.content.get("quest", "hunt").unwrap().entry;
    let track = quest
        .fields
        .get("components")
        .and_then(|c| c.get("game_track"))
        .unwrap();
    assert_eq!(track.get("color").and_then(Value::as_str), Some("blue"));
    assert_eq!(track.get("icon").and_then(Value::as_str), Some("x"));
    let ValueKind::Array(steps) = &quest.fields.get("steps").unwrap().kind else {
        panic!("steps aren't a list");
    };
    let step = |id: &str| {
        steps
            .iter()
            .find(|s| s.get("id").and_then(Value::as_str) == Some(id))
            .unwrap()
    };
    assert_eq!(step("s1").get("goal").and_then(Value::as_str), Some("Find"));
    assert_eq!(int(step("s1").get("count")), Some(5));
    assert_eq!(step("s2").get("goal").and_then(Value::as_str), Some("Kill"));
    assert_eq!(int(step("s2").get("count")), Some(2));
    assert_eq!(
        step("s3").get("goal").and_then(Value::as_str),
        Some("Return")
    );
    assert_eq!(steps.len(), 3);
    assert!(quest.sub_entries.iter().any(|s| s.id == "s3"));
    let tags: Vec<&str> = match &quest.fields.get("tags").unwrap().kind {
        ValueKind::Array(t) => t.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    assert_eq!(tags, ["z"]);
}

// req: ENG-MOD-010
#[test]
fn a_patch_with_nothing_to_patch_both_markers_or_in_the_game_is_invalid() {
    let typo = mod_layer(
        "typo",
        "[[item]]\nid = \"iron_swrod\"\npatch = true\nweight = 1\n",
    );
    let both = mod_layer(
        "both",
        "[[item]]\nid = \"iron_sword\"\npatch = true\nreplace = true\nweight = 1\n",
    );
    let report = run(&[game(), typo, both]);
    for (m, id) in report.mods.iter().zip(["iron_swrod", "iron_sword"]) {
        assert!(!m.active, "{m:?}");
        assert!(
            m.errors.iter().any(|e| e.location.entry() == id),
            "{:?}",
            m.errors
        );
    }

    // Cook mode on a game root holding a patch fails, naming it.
    let dir = std::env::temp_dir().join(format!("mudwright-patch-cook-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("content")).unwrap();
    std::fs::write(
        dir.join("content/items.toml"),
        "[[item]]\nid = \"iron_sword\"\nweight = 3\n\n[[item]]\nid = \"axe\"\npatch = true\nweight = 2\n",
    )
    .unwrap();
    let result = cook_content_mode(
        &dir.join("content"),
        &kinds(),
        &LogicRegistry::new(),
        &dir.join("content.mwpk"),
    );
    let _ = std::fs::remove_dir_all(&dir);
    match result {
        Err(CookFailure::Invalid(errors)) => assert!(
            errors
                .iter()
                .any(|e| e.location.entry() == "axe" && e.message.contains("patch")),
            "{errors:?}"
        ),
        other => panic!("cook mode accepted a patch in the game: {other:?}"),
    }
}

// req: ENG-MOD-011
#[test]
fn an_invalid_merged_entry_disables_the_mod_naming_the_patched_field() {
    let report = run(&[
        game(),
        mod_layer(
            "slots",
            "[[item]]\nid = \"iron_sword\"\npatch = true\nweight = 4\nslots = [\"back\"]\n",
        ),
    ]);
    let m = &report.mods[0];
    assert!(!m.active);
    let e = m
        .errors
        .iter()
        .find(|e| e.message.contains("`back`"))
        .unwrap_or_else(|| panic!("{:?}", m.errors));
    assert_eq!(e.location.file(), "mods/slots/items.toml");
    assert!(
        matches!(e.location.position(), Position::LineColumn { line: 5, .. }),
        "{e}"
    );
    assert!(e.message.contains("`slots"), "{e}");
    // The game's sword stays as it was.
    assert_eq!(int(sword(&report).get("weight")), Some(3));
}

// req: ENG-MOD-011
#[test]
fn an_error_in_a_field_the_patch_did_not_set_names_the_earlier_file() {
    let kinds = kinds();
    let game_files = vec![(
        "game/items.toml".to_owned(),
        "[[item]]\nid = \"iron_sword\"\nname = \"Iron sword\"\nslots = [\"gone\"]\n".to_owned(),
    )];
    let mod_files = vec![(
        "mods/m/items.toml".to_owned(),
        "[[item]]\nid = \"iron_sword\"\npatch = true\nweight = 4\n".to_owned(),
    )];
    let key = ("item".to_owned(), "iron_sword".to_owned());
    let old = check_root(&game_files, &kinds)
        .entries
        .remove(&key)
        .unwrap();
    let patch = check_root(&mod_files, &kinds).entries.remove(&key).unwrap();
    let schema = kinds.get("item").unwrap().schema.clone();
    let merged = merge_entry(&old, &patch, &schema);
    let mut files = game_files.clone();
    files.extend(mod_files);
    let validated = validate_entries(
        &BTreeMap::from([(key, merged)]),
        Vec::new(),
        &files,
        &kinds,
        &LogicRegistry::new(),
    );
    let e = validated
        .errors
        .iter()
        .find(|e| e.message.contains("`gone`"))
        .unwrap();
    assert_eq!(e.location.file(), "game/items.toml");
    assert!(
        matches!(e.location.position(), Position::LineColumn { line: 4, .. }),
        "{e}"
    );
}

// req: ENG-MOD-012
#[test]
fn patches_to_different_fields_both_apply_without_a_conflict() {
    capture_log();
    let report = run(&[
        game(),
        mod_layer("a", PATCH_DAMAGE_14),
        mod_layer(
            "b",
            "[[item]]\nid = \"iron_sword\"\npatch = true\nweight = 9\n",
        ),
    ]);
    assert!(report.mods.iter().all(|m| m.active), "{:?}", report.mods);
    assert_eq!(damage(&report), &ValueKind::Int(14));
    assert_eq!(int(sword(&report).get("weight")), Some(9));
    assert!(report.conflicts.is_empty(), "{:?}", report.conflicts);
    assert!(!take_logged().iter().any(|(_, m)| m.contains("conflict")),);
}

// req: ENG-MOD-013
#[test]
fn overlapping_changes_report_one_conflict_each_and_the_later_mod_wins() {
    let conflict = |path: &str, earlier: &str, later: &str| Conflict {
        kind: "item".to_owned(),
        entry: "iron_sword".to_owned(),
        path: path.to_owned(),
        earlier: earlier.to_owned(),
        later: later.to_owned(),
    };
    capture_log();
    let report = run(&[
        game(),
        mod_layer("a", PATCH_DAMAGE_14),
        mod_layer(
            "b",
            "[[item]]\nid = \"iron_sword\"\npatch = true\n\
             components = { game_weapon = { damage = 20 } }\n",
        ),
    ]);
    assert_eq!(damage(&report), &ValueKind::Int(20));
    assert_eq!(
        report.conflicts,
        [conflict("components.game_weapon.damage", "a", "b")]
    );
    let logged = take_logged();
    let lines: Vec<&String> = logged
        .iter()
        .map(|(_, m)| m)
        .filter(|m| m.contains("conflict"))
        .collect();
    assert_eq!(lines.len(), 1, "{logged:?}");
    for part in [
        "`item`",
        "`iron_sword`",
        "`components.game_weapon.damage`",
        "`a`",
        "`b`",
    ] {
        assert!(lines[0].contains(part), "{} lacks {part}", lines[0]);
    }

    // A replacement conflicts at the whole entry.
    let replace_b = mod_layer(
        "b",
        "[[item]]\nid = \"iron_sword\"\nreplace = true\nweight = 1\n",
    );
    capture_log();
    let report = run(&[game(), mod_layer("a", PATCH_DAMAGE_14), replace_b.clone()]);
    assert_eq!(report.conflicts, [conflict("", "a", "b")]);
    assert!(
        take_logged()
            .iter()
            .any(|(_, m)| m.contains("the whole entry"))
    );

    // A chain of three: B with A, then C with B, never C with A.
    let report = run(&[
        game(),
        mod_layer("a", PATCH_DAMAGE_14),
        replace_b,
        mod_layer("c", PATCH_DAMAGE_14),
    ]);
    assert!(report.mods.iter().all(|m| m.active), "{:?}", report.mods);
    assert_eq!(
        report.conflicts,
        [conflict("", "a", "b"), conflict("", "b", "c")]
    );
    assert_eq!(damage(&report), &ValueKind::Int(14));
}

// req: ENG-MOD-012, ENG-MOD-013
#[test]
fn a_disabled_mod_makes_no_conflict() {
    let report = run(&[
        game(),
        mod_layer("a", PATCH_DAMAGE_14),
        mod_layer(
            "b",
            "[[item]]\nid = \"iron_sword\"\npatch = true\n\
             components = { game_weapon = { damage = 20 } }\nslots = [\"back\"]\n",
        ),
    ]);
    assert!(!report.mods[1].active);
    assert!(report.conflicts.is_empty(), "{:?}", report.conflicts);
    assert_eq!(damage(&report), &ValueKind::Int(14));
}
