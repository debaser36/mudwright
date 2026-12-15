use super::*;
use crate::logic::Type;
use crate::schema::{ContentKind, Field};
use crate::value::ValueKind;

fn kinds() -> KindRegistry {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(ContentKind {
        name: "item".to_owned(),
        schema: Schema::new(vec![
            Field::optional("value", FieldType::Int),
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
            Field::optional("reward", FieldType::EntryRef("item".to_owned())),
            Field::optional("when", FieldType::Condition),
            Field::optional(
                "steps",
                FieldType::SubEntries(Schema::new(vec![Field::optional("goal", FieldType::Text)])),
            ),
        ]),
        cook_version: 1,
        check: None,
    });
    kinds
}

fn logic() -> LogicRegistry {
    let mut r = LogicRegistry::new();
    r.query("hour", vec![], Type::Int);
    r
}

fn game(files: &[(&str, &str)]) -> Layer {
    Layer {
        mod_id: None,
        files: files
            .iter()
            .map(|(f, t)| ((*f).to_owned(), (*t).to_owned()))
            .collect(),
    }
}

fn modded(id: &str, files: &[(&str, &str)]) -> Layer {
    Layer {
        mod_id: Some(id.to_owned()),
        files: files
            .iter()
            .map(|(f, t)| (format!("mods/{id}/{f}"), (*t).to_owned()))
            .collect(),
    }
}

const ITEMS: &str = "[[item]]\nid = \"sword\"\nvalue = 10\nstats = { damage = 5, speed = 3 }\n";

fn value(report: &StackReport, id: &str) -> Option<i64> {
    match report
        .content
        .get("item", id)?
        .entry
        .fields
        .get("value")?
        .kind
    {
        ValueKind::Int(v) => Some(v),
        _ => None,
    }
}

// req: ENG-DATA-009, ENG-DATA-033
#[test]
fn a_mod_with_invalid_content_is_disabled_whole() {
    let mut text = String::new();
    for i in 0..10 {
        text.push_str(&format!("[[item]]\nid = \"m{i}\"\nvalue = {i}\n"));
    }
    text.push_str("[[item]]\nid = \"broken\"\nvalue = \"lots\"\n");
    let report = validate_stack(
        &[
            game(&[("items.toml", ITEMS)]),
            modded("bad_mod", &[("items.toml", &text)]),
        ],
        &kinds(),
        &logic(),
    );
    assert_eq!(
        report.content.entries.len(),
        1,
        "none of the mod's 11 entries is active"
    );
    let status = &report.mods[0];
    assert_eq!((status.mod_id.as_str(), status.active), ("bad_mod", false));
    assert_eq!(status.errors.len(), 1);
    assert_eq!(status.errors[0].location.entry(), "broken");
    assert_eq!(status.errors[0].location.mod_id(), Some("bad_mod"));
}

// req: ENG-DATA-010, ENG-DATA-041
#[test]
fn a_mod_refers_to_earlier_content_only_and_falls_with_a_disabled_one() {
    let a = modded(
        "mod_a",
        &[("items.toml", "[[item]]\nid = \"relic\"\nvalue = 5\n")],
    );
    let b = modded(
        "mod_b",
        &[(
            "quests.toml",
            "[[quest]]\nid = \"find\"\nreward = \"relic\"\n\n[[quest]]\nid = \"also\"\nreward = \"sword\"\n",
        )],
    );
    // A before B: both cook.
    let report = validate_stack(
        &[game(&[("items.toml", ITEMS)]), a.clone(), b.clone()],
        &kinds(),
        &logic(),
    );
    assert!(report.mods.iter().all(|m| m.active), "{:?}", report.mods);
    // B before A: B can't see A's entry.
    let report = validate_stack(
        &[game(&[("items.toml", ITEMS)]), b.clone(), a],
        &kinds(),
        &logic(),
    );
    assert!(!report.mods[0].active && report.mods[1].active);
    assert!(report.mods[0].errors[0].message.contains("`relic`"));
    // A invalid: B is disabled too, naming A.
    let bad_a = modded(
        "mod_a",
        &[("items.toml", "[[item]]\nid = \"relic\"\nvalue = \"five\"\n")],
    );
    let report = validate_stack(
        &[game(&[("items.toml", ITEMS)]), bad_a, b],
        &kinds(),
        &logic(),
    );
    assert!(!report.mods[0].active && !report.mods[1].active);
    assert!(
        report.mods[1].errors[0].message.contains("`mod_a`"),
        "{}",
        report.mods[1].errors[0]
    );
}

// req: ENG-DATA-023, ENG-DATA-038
#[test]
fn adding_an_existing_entry_without_a_marker_is_invalid_naming_both() {
    let clash = modded(
        "clash",
        &[("items.toml", "[[item]]\nid = \"sword\"\nvalue = 99\n")],
    );
    let report = validate_stack(&[game(&[("items.toml", ITEMS)]), clash], &kinds(), &logic());
    assert!(!report.mods[0].active);
    let text = report.mods[0].errors[0].to_string();
    assert!(
        text.contains("mods/clash/items.toml") && text.contains("items.toml, line 2"),
        "{text}"
    );
    assert_eq!(
        value(&report, "sword"),
        Some(10),
        "the game's item stays unchanged"
    );
    // Two mods each adding `relic`: the later one is invalid.
    let one = modded(
        "one",
        &[("i.toml", "[[item]]\nid = \"relic\"\nvalue = 1\n")],
    );
    let two = modded(
        "two",
        &[("i.toml", "[[item]]\nid = \"relic\"\nvalue = 2\n")],
    );
    let report = validate_stack(&[game(&[]), one, two], &kinds(), &logic());
    assert!(report.mods[0].active && !report.mods[1].active);
    let text = report.mods[1].errors[0].to_string();
    assert!(
        text.contains("mods/one/i.toml") && text.contains("mods/two/i.toml"),
        "{text}"
    );
}

// req: ENG-DATA-024
#[test]
fn a_replace_marker_with_nothing_to_replace_is_invalid() {
    let typo = modded(
        "typo",
        &[(
            "i.toml",
            "[[item]]\nid = \"swrod\"\nreplace = true\nvalue = 1\n",
        )],
    );
    let report = validate_stack(&[game(&[("items.toml", ITEMS)]), typo], &kinds(), &logic());
    assert!(!report.mods[0].active);
    assert_eq!(report.mods[0].errors[0].location.entry(), "swrod");
}

// req: ENG-DATA-025
#[test]
fn a_replace_marker_in_the_games_content_is_invalid() {
    let report = validate_stack(
        &[game(&[(
            "items.toml",
            "[[item]]\nid = \"sword\"\nreplace = true\nvalue = 1\n",
        )])],
        &kinds(),
        &logic(),
    );
    assert_eq!(report.content.errors.len(), 1);
    assert_eq!(report.content.errors[0].location.entry(), "sword");
}

#[test]
fn a_replacement_replaces_and_a_patch_merges() {
    let replace = modded(
        "rep",
        &[(
            "i.toml",
            "[[item]]\nid = \"sword\"\nreplace = true\nvalue = 50\n",
        )],
    );
    let report = validate_stack(
        &[game(&[("items.toml", ITEMS)]), replace],
        &kinds(),
        &logic(),
    );
    assert_eq!(value(&report, "sword"), Some(50));
    assert!(
        report
            .content
            .get("item", "sword")
            .unwrap()
            .entry
            .fields
            .get("stats")
            .is_none()
    );
    // A patch changes only what it names, key by key, and merges sub-entries by ID.
    let patch = modded(
        "pat",
        &[(
            "i.toml",
            "[[item]]\nid = \"sword\"\npatch = true\nstats = { damage = 8 }\n",
        )],
    );
    let report = validate_stack(&[game(&[("items.toml", ITEMS)]), patch], &kinds(), &logic());
    let fields = &report.content.get("item", "sword").unwrap().entry.fields;
    assert_eq!(value(&report, "sword"), Some(10));
    let stats = fields.get("stats").unwrap();
    assert_eq!(
        stats.get("damage").map(|v| &v.kind),
        Some(&ValueKind::Int(8))
    );
    assert_eq!(
        stats.get("speed").map(|v| &v.kind),
        Some(&ValueKind::Int(3))
    );
}

// req: ENG-DATA-053
#[test]
fn a_mod_replacing_a_named_condition_affects_the_games_entries_that_use_it() {
    let base = game(&[
        (
            "c.toml",
            "[[condition]]\nid = \"is_night\"\nwhen = 'hour() > 20'\n",
        ),
        ("q.toml", "[[quest]]\nid = \"smith\"\nwhen = 'is_night'\n"),
    ]);
    let night = modded(
        "night",
        &[(
            "c.toml",
            "[[condition]]\nid = \"is_night\"\nreplace = true\nwhen = 'hour() > 18'\n",
        )],
    );
    let report = validate_stack(&[base, night], &kinds(), &logic());
    assert!(report.mods[0].active);
    // The quest's condition stays a reference; the condition it names is the mod's.
    let quest = report.content.get("quest", "smith").unwrap();
    assert!(
        matches!(quest.conditions[0].1.tree, crate::logic::Compiled::Named(ref n) if n == "is_night")
    );
    let condition = report.content.get("condition", "is_night").unwrap();
    assert!(condition.entry.file.starts_with("mods/night/"));
}

// req: ENG-DATA-054
#[test]
fn a_mod_that_breaks_a_use_by_game_content_is_disabled_naming_it() {
    let base = game(&[
        (
            "q.toml",
            "[[quest]]\nid = \"smith\"\nvars = { tries = 0 }\n",
        ),
        (
            "d.toml",
            "[[quest]]\nid = \"talk\"\nwhen = 'quest.smith.tries > 2'\n",
        ),
    ]);
    let retype = modded(
        "retype",
        &[(
            "q.toml",
            "[[quest]]\nid = \"smith\"\nreplace = true\nvars = { tries = false }\n",
        )],
    );
    let report = validate_stack(&[base, retype], &kinds(), &logic());
    assert!(!report.mods[0].active);
    assert!(
        report.mods[0]
            .errors
            .iter()
            .any(|e| e.location.entry() == "talk"),
        "{:?}",
        report.mods[0].errors
    );
    // The game's own content is unchanged.
    assert!(report.content.get("quest", "talk").is_some());
}

#[test]
fn a_patch_needs_none_of_the_kinds_required_fields() {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(ContentKind {
        name: "tool".to_owned(),
        schema: Schema::new(vec![
            Field::required("name", FieldType::Text),
            Field::optional("weight", FieldType::Int),
        ]),
        cook_version: 1,
        check: None,
    });
    let layers = [
        Layer {
            mod_id: None,
            files: vec![(
                "g.toml".to_owned(),
                "[[tool]]\nid = \"saw\"\nname = \"Saw\"\nweight = 2\n".to_owned(),
            )],
        },
        Layer {
            mod_id: Some("m".to_owned()),
            files: vec![(
                "m.toml".to_owned(),
                "[[tool]]\nid = \"saw\"\npatch = true\nweight = 3\n".to_owned(),
            )],
        },
    ];
    let report = validate_stack(&layers, &kinds, &LogicRegistry::new());
    assert!(report.mods[0].active, "{:?}", report.mods);
    let saw = &report.content.get("tool", "saw").unwrap().entry;
    assert_eq!(saw.fields.get("name").and_then(Value::as_str), Some("Saw"));
    assert!(matches!(
        saw.fields.get("weight").unwrap().kind,
        ValueKind::Int(3)
    ));
}

// req: ENG-MOD-033
#[test]
fn mods_validated_in_rounds_each_see_only_the_running_mods_before_them() {
    let item = |id: &str, value: &str| format!("[[item]]\nid = \"{id}\"\nvalue = {value}\n");
    let quest =
        |id: &str, reward: &str| format!("[[quest]]\nid = \"{id}\"\nreward = \"{reward}\"\n");
    let texts = [
        item("relic", "1"),
        // Refers to an entry of a later mod.
        quest("early", "gem"),
        item("gem", "2"),
        item("broken", "\"lots\""),
        // Refers to the disabled mod's entry.
        quest("lost", "broken"),
        "[[item]]\nid = \"relic\"\npatch = true\nvalue = 5\n".to_owned(),
        "[[item]]\nid = \"sword\"\nreplace = true\nvalue = 20\n".to_owned(),
        "[[item]]\nid = \"relic\"\npatch = true\nvalue = 7\n".to_owned(),
        quest("late", "gem"),
        item("coin", "3"),
    ];
    let mut layers = vec![game(&[("items.toml", ITEMS)])];
    for (i, text) in texts.iter().enumerate() {
        layers.push(modded(&format!("m{i}"), &[("content.toml", text)]));
    }
    let report = validate_stack(&layers, &kinds(), &logic());
    let active: Vec<bool> = report.mods.iter().map(|m| m.active).collect();
    assert_eq!(
        active,
        [
            true, false, true, false, false, true, true, true, true, true
        ],
        "{:?}",
        report.mods
    );
    assert!(report.mods[1].errors[0].message.contains("`gem`"));
    assert!(
        report.mods[4].errors[0]
            .message
            .contains("disabled mod `m3`"),
        "{}",
        report.mods[4].errors[0]
    );
    assert_eq!(value(&report, "relic"), Some(7));
    assert_eq!(value(&report, "sword"), Some(20));
    assert_eq!(value(&report, "coin"), Some(3));
    assert!(report.content.get("quest", "late").is_some());
    assert!(report.content.get("quest", "early").is_none());
    assert_eq!(report.content.entries.len(), 5);
    let pairs: Vec<(&str, &str)> = report
        .conflicts
        .iter()
        .map(|c| (c.earlier.as_str(), c.later.as_str()))
        .collect();
    assert_eq!(pairs, [("m5", "m7")]);
}
