use std::collections::BTreeMap;

use mudwright_content::RunValue;
use mudwright_core::math::Vec3;
use mudwright_core::serial::{EntryRef, FieldType, Serial, Value};
use mudwright_core::serial_struct;
use mudwright_ecs::{Transform, World};

use super::*;
use crate::ids::placed_id;
use crate::savefile::{Listing, SaveFile, SaveKind, SavedMod, encode_save};
use crate::state::{capture, encode_body, install, schema_of};
use crate::stream::Resolved;
use crate::testkit::*;

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Health { pub current: f32 }
}

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Home { pub place: EntryRef, pub rank: u8 }
}

fn register(w: &mut World) {
    w.register_serial::<Health>("health");
    w.register_serial::<Home>("home");
}

fn build() -> BuildInfo {
    BuildInfo {
        game_id: "testgame".to_owned(),
        save_version: 2,
        oldest_supported: 1,
    }
}

const GAME: &str = "{ id = \"guard\", position = [1, 0, 0] }";
const MOD: &str =
    "{ id = \"hermit\", position = [5, 0, 0] }, { id = \"idol\", position = [6, 0, 0] }";

fn game() -> String {
    place("yard", 0.0, "load_distance = 50\n", GAME, "tex/other")
}

fn modded() -> String {
    format!(
        "{}{}",
        game(),
        place("hut", 300.0, "load_distance = 50\n", MOD, "tex/other")
    )
}

fn loaded(content: &str) -> Fixture {
    let mut f = Fixture::new_with(content, register);
    f.update(0.0);
    f.settle();
    f
}

fn live(f: &Fixture, id: u64) -> mudwright_ecs::Entity {
    match f.streaming.resolve(id) {
        Resolved::Live(e) => e,
        other => panic!("{id:#x}: {other:?}"),
    }
}

fn file_of(f: &Fixture, version: u32, mods: &[SavedMod]) -> Vec<u8> {
    let schema = schema_of(&f.world);
    let state = capture(&f.world, &f.streaming, "vale", 1000);
    encode_save(&SaveFile {
        game_id: "testgame".to_owned(),
        save_version: version,
        listing: Listing {
            playthrough: [1; 16],
            kind: SaveKind::Manual,
            sequence: 1,
            made_at: 0,
            played: 0,
            build: "test".to_owned(),
            game_value: Vec::new(),
            thumbnail: None,
        },
        mods: mods.to_vec(),
        schema,
        body: encode_body(&state, &schema_of(&f.world)).unwrap(),
    })
    .0
}

struct Env {
    tables: BTreeMap<String, crate::area::AreaTable>,
    schema: Vec<SchemaEntry>,
    variables: Vec<Declared>,
    mods: Vec<SavedMod>,
    migrations: Vec<Migration>,
    entries: Vec<EntryRef>,
}

impl Env {
    fn of(content: &str) -> Self {
        let f = Fixture::new_with(content, register);
        Self {
            tables: f.tables.clone(),
            schema: schema_of(&f.world),
            variables: Vec::new(),
            mods: Vec::new(),
            migrations: Vec::new(),
            entries: vec![EntryRef {
                kind: "item".to_owned(),
                id: "sword".to_owned(),
            }],
        }
    }

    fn check(&self, bytes: &[u8]) -> Result<CheckedSave, SaveError> {
        self.check_with(bytes, false)
    }

    fn check_with(&self, bytes: &[u8], lazy: bool) -> Result<CheckedSave, SaveError> {
        let exists = |e: &EntryRef| self.entries.contains(e);
        check_save(
            bytes,
            &Current {
                build: &build(),
                schema: &self.schema,
                tables: &self.tables,
                entry_exists: &exists,
                variables: &self.variables,
                mods: &self.mods,
                migrations: &self.migrations,
                lazy,
            },
        )
    }
}

/// A modded world: the hermit live and changed, the idol stored and changed, and items
/// tied to them.
fn modded_world() -> Fixture {
    let mut f = loaded(&modded());
    f.update(300.0);
    f.settle();
    let (hermit, idol) = (placed_id("hut", "hermit"), placed_id("hut", "idol"));
    f.world.insert(live(&f, hermit), Health { current: 3.0 });
    f.world.insert(live(&f, idol), Health { current: 4.0 });
    f
}

// req: ENG-SAVE-005, ENG-SAVE-053, ENG-ARCH-031
#[test]
fn placed_entities_whose_content_is_gone_are_dropped_and_resolve_unknown() {
    let mut f = modded_world();
    // The idol's area unloads, so it is stored.
    let idol = placed_id("hut", "idol");
    f.world.teleport(
        live(&f, idol),
        Transform::from_translation(Vec3::new(305.0, 0.0, 0.0)),
    );
    f.update(0.0);
    f.settle();
    let hermit = placed_id("hut", "hermit");
    f.update(300.0);
    f.settle();
    f.update(0.0);
    let bytes = file_of(&f, 2, &[]);
    let checked = Env::of(&game()).check(&bytes).unwrap();
    assert!(
        checked
            .state
            .entities()
            .all(|r| r.id != hermit && r.id != idol)
    );
    let w: Vec<&String> = checked
        .warnings
        .iter()
        .filter(|w| w.contains("placed entities"))
        .collect();
    assert_eq!(w.len(), 1);
    assert!(
        w[0].starts_with("2 ")
            && w[0].contains(&format!("{hermit:#x}"))
            && w[0].contains(&format!("{idol:#x}")),
        "{}",
        w[0]
    );
    // Installed, references to them resolve to "unknown".
    let mut g = Fixture::new_with(&game(), register);
    g.streaming.set_placed_index(
        g.tables
            .values()
            .flat_map(|t| t.placed.keys().copied())
            .collect(),
    );
    let table = g.tables["vale"].clone();
    install(&checked.state, &mut g.world, &mut g.streaming, &table);
    assert_eq!(g.streaming.resolve(hermit), Resolved::Unknown);
    // A placed entity of present content in an unloaded area: "not loaded".
    assert_eq!(
        g.streaming.resolve(placed_id("yard", "guard")),
        Resolved::NotLoaded
    );
}

// req: ENG-SAVE-064, ENG-SAVE-032
#[test]
fn destroyed_entries_whose_content_is_gone_are_removed() {
    let mut f = modded_world();
    let idol = placed_id("hut", "idol");
    f.streaming.destroy(&mut f.world, idol);
    let checked = Env::of(&game()).check(&file_of(&f, 2, &[])).unwrap();
    assert!(!checked.state.destroyed.contains(&idol));
    // A save made after this load holds nothing that was dropped.
    let mut g = Fixture::new_with(&game(), register);
    let table = g.tables["vale"].clone();
    install(&checked.state, &mut g.world, &mut g.streaming, &table);
    let again = capture(&g.world, &g.streaming, "vale", 1000);
    assert!(again.entities().all(|r| r.id != placed_id("hut", "hermit")));
    assert!(!again.destroyed.contains(&idol));
}

// req: ENG-SAVE-065, ENG-SAVE-040, ENG-SAVE-058
#[test]
fn spawned_carried_and_child_entities_fall_with_what_they_depend_on() {
    let mut f = modded_world();
    let hermit = placed_id("hut", "hermit");
    // An item spawned from an entry that the mod brings.
    let relic = 600;
    f.streaming.spawn_at(
        &mut f.world,
        relic,
        Transform::from_translation(Vec3::new(301.0, 0.0, 0.0)),
    );
    f.streaming.extras.get_or_default(relic);
    let mut state = capture(&f.world, &f.streaming, "vale", 1000);
    // Mark the relic as spawned from the mod's entry, and give the hermit a carried game
    // item and a child.
    for r in state.sections.values_mut().flatten() {
        if r.id == relic {
            r.entry = Some(EntryRef {
                kind: "item".to_owned(),
                id: "relic".to_owned(),
            });
        }
    }
    let carried = crate::state::EntityRecord {
        id: 601,
        entry: None,
        parent: None,
        carrier: Some(hermit),
        components: vec![("transform".to_owned(), Transform::IDENTITY.to_value())],
        lost: Vec::new(),
        raw: None,
    };
    let child = crate::state::EntityRecord {
        id: 602,
        entry: None,
        parent: Some(hermit),
        carrier: None,
        components: vec![("transform".to_owned(), Transform::IDENTITY.to_value())],
        lost: Vec::new(),
        raw: None,
    };
    let section = state.sections.values_mut().next().unwrap();
    section.push(carried);
    section.push(child);
    let mut env = Env::of(&game());
    let exists = |e: &EntryRef| env.entries.contains(e);
    let warnings = resolve(
        &mut state,
        &Current {
            build: &build(),
            schema: &env.schema,
            tables: &env.tables,
            entry_exists: &exists,
            variables: &env.variables,
            mods: &env.mods,
            migrations: &env.migrations,
            lazy: false,
        },
    )
    .unwrap();
    let ids: Vec<u64> = state.entities().map(|r| r.id).collect();
    for gone in [hermit, relic, 601, 602] {
        assert!(!ids.contains(&gone), "{gone:#x} stayed");
    }
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("carrier") && w.contains("0x259"))
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("parent") && w.contains("0x25a"))
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("entry is gone") && w.contains("0x258"))
    );
    env.entries.clear();
}

// req: ENG-SAVE-036
#[test]
fn a_save_whose_region_is_gone_fails() {
    let f = loaded(&game());
    let bytes = file_of(&f, 2, &[]);
    let mut env = Env::of(&game());
    env.tables.clear();
    let e = env.check(&bytes).unwrap_err();
    assert!(e.detail.contains("`vale`"), "{e}");
    assert_eq!(e.problem, SaveProblem::RegionGone);
}

// req: ENG-SAVE-037, ENG-SAVE-038, ENG-SAVE-039, ENG-SAVE-069
#[test]
fn variables_follow_their_current_declarations() {
    let mut f = loaded(&game());
    let mut vars = crate::effects::WorldVars::default();
    vars.0.insert("quest.a.gone".to_owned(), RunValue::Int(1));
    vars.0.insert("quest.a.tries".to_owned(), RunValue::Int(3));
    vars.0.insert(
        "quest.a.carried".to_owned(),
        RunValue::Entry("item".to_owned(), "relic".to_owned()),
    );
    vars.0.insert("quest.a.kept".to_owned(), RunValue::Int(7));
    f.world.insert_resource(vars);
    let mut env = Env::of(&game());
    env.variables = vec![
        Declared {
            name: "quest.a.tries".to_owned(),
            default: RunValue::Bool(false),
        },
        Declared {
            name: "quest.a.carried".to_owned(),
            default: RunValue::Entry("item".to_owned(), "sword".to_owned()),
        },
        Declared {
            name: "quest.a.kept".to_owned(),
            default: RunValue::Int(0),
        },
        Declared {
            name: "quest.a.new".to_owned(),
            default: RunValue::Int(42),
        },
    ];
    let checked = env.check(&file_of(&f, 2, &[])).unwrap();
    let v: BTreeMap<String, RunValue> = checked.state.variables.into_iter().collect();
    assert!(!v.contains_key("quest.a.gone"));
    assert_eq!(v["quest.a.tries"], RunValue::Bool(false));
    assert_eq!(
        v["quest.a.carried"],
        RunValue::Entry("item".to_owned(), "sword".to_owned())
    );
    assert_eq!(v["quest.a.kept"], RunValue::Int(7));
    assert_eq!(v["quest.a.new"], RunValue::Int(42));
    let w = &checked.warnings;
    assert!(
        w.iter()
            .any(|w| w.contains("no longer declared") && w.contains("quest.a.gone"))
    );
    assert!(
        w.iter()
            .any(|w| w.contains("type changed") && w.contains("quest.a.tries"))
    );
    assert!(
        w.iter()
            .any(|w| w.contains("entry is gone") && w.contains("relic"))
    );
    assert!(
        !w.iter().any(|w| w.contains("quest.a.new")),
        "no warning for a new variable"
    );
}

// req: ENG-SAVE-061
#[test]
fn the_check_names_every_mod_difference() {
    let f = loaded(&game());
    let m = |id: &str, v: &str| SavedMod {
        id: id.to_owned(),
        version: v.to_owned(),
    };
    let bytes = file_of(&f, 2, &[m("a", "1"), m("b", "1")]);
    let mut env = Env::of(&game());
    env.mods = vec![m("b", "1"), m("c", "1")];
    let c = env.check(&bytes).unwrap().mods;
    assert_eq!(
        (c.added.as_slice(), c.removed.as_slice()),
        (&["c".to_owned()][..], &["a".to_owned()][..])
    );
    env.mods = vec![m("b", "1"), m("a", "1")];
    assert_eq!(env.check(&bytes).unwrap().mods.reordered, ["a", "b"]);
    env.mods = vec![m("a", "1"), m("b", "2")];
    let c = env.check(&bytes).unwrap().mods;
    assert_eq!(
        c.updated,
        [("b".to_owned(), "1".to_owned(), "2".to_owned())]
    );
}

/// A save made by an older build whose `health` had another shape.
fn old_save(old_health: FieldType, value: Value, version: u32) -> Vec<u8> {
    let f = loaded(&game());
    let guard = placed_id("yard", "guard");
    let mut state = capture(&f.world, &f.streaming, "vale", 1000);
    state.sections.insert(
        crate::state::SectionKey::Area("yard".to_owned()),
        vec![crate::state::EntityRecord {
            id: guard,
            entry: None,
            parent: None,
            carrier: None,
            components: vec![
                ("health".to_owned(), value),
                ("ghost".to_owned(), Value::U8(1)),
            ],
            lost: Vec::new(),
            raw: None,
        }],
    );
    let mut schema = schema_of(&f.world);
    for e in &mut schema {
        if e.name == "health" {
            e.ty = old_health.clone();
        }
    }
    schema.push(SchemaEntry {
        category: crate::savefile::SchemaCategory::Component,
        name: "ghost".to_owned(),
        ty: FieldType::U8,
    });
    encode_save(&SaveFile {
        game_id: "testgame".to_owned(),
        save_version: version,
        listing: Listing {
            playthrough: [1; 16],
            kind: SaveKind::Manual,
            sequence: 1,
            made_at: 0,
            played: 0,
            build: "old".to_owned(),
            game_value: Vec::new(),
            thumbnail: None,
        },
        mods: Vec::new(),
        body: encode_body(&state, &schema).unwrap(),
        schema,
    })
    .0
}

fn health_of(c: &CheckedSave) -> Value {
    c.state
        .entities()
        .find(|r| r.id == placed_id("yard", "guard"))
        .and_then(|r| r.components.iter().find(|(n, _)| n == "health"))
        .map(|(_, v)| v.clone())
        .unwrap()
}

// req: ENG-SAVE-008, ENG-SAVE-009, ENG-SAVE-011, ENG-SAVE-012
#[test]
fn fields_match_by_name_and_unknown_components_drop_with_a_warning() {
    // The old build had `current` as an integer, and a `max` field this build lacks.
    let old = FieldType::Struct(vec![
        ("current".to_owned(), FieldType::I32),
        ("max".to_owned(), FieldType::F32),
    ]);
    let value = Value::Struct(vec![
        ("current".to_owned(), Value::I32(5)),
        ("max".to_owned(), Value::F32(9.0)),
    ]);
    let checked = Env::of(&game()).check(&old_save(old, value, 2)).unwrap();
    assert_eq!(
        health_of(&checked),
        Value::Struct(vec![("current".to_owned(), Value::Absent)])
    );
    let w = &checked.warnings;
    assert!(
        w.iter()
            .any(|w| w.contains("current") && w.contains("type")),
        "{w:?}"
    );
    assert!(w.iter().any(|w| w.contains("`ghost`")), "{w:?}");
    // A removed field drops; an added one is absent; the other keeps its value.
    let old = FieldType::Struct(vec![
        ("max".to_owned(), FieldType::F32),
        ("current".to_owned(), FieldType::F32),
    ]);
    let value = Value::Struct(vec![
        ("max".to_owned(), Value::F32(9.0)),
        ("current".to_owned(), Value::F32(2.5)),
    ]);
    let checked = Env::of(&game()).check(&old_save(old, value, 2)).unwrap();
    assert_eq!(
        health_of(&checked),
        Value::Struct(vec![("current".to_owned(), Value::F32(2.5))])
    );
}

// req: ENG-SAVE-010, ENG-SAVE-034
#[test]
fn a_migration_step_edits_generic_records() {
    // Version 1 had `hp` as an integer; version 2 calls it `current`, a float.
    let old = FieldType::Struct(vec![("hp".to_owned(), FieldType::I32)]);
    let bytes = old_save(
        old,
        Value::Struct(vec![("hp".to_owned(), Value::I32(7))]),
        1,
    );
    let mut env = Env::of(&game());
    env.migrations.push(Migration {
        version: 2,
        name: "hp to current".to_owned(),
        step: Box::new(|m: &mut Migrating<'_>| {
            for r in m.state.sections.values_mut().flatten() {
                for (name, v) in &mut r.components {
                    if name == "health"
                        && let Value::Struct(fields) = v
                    {
                        let hp = match fields.iter().find(|(n, _)| n == "hp") {
                            Some((_, Value::I32(i))) => *i as f32,
                            _ => return Err("health without hp".to_owned()),
                        };
                        *fields = vec![("current".to_owned(), Value::F32(hp))];
                    }
                }
            }
            for e in m.schema.iter_mut().filter(|e| e.name == "health") {
                e.ty = FieldType::Struct(vec![("current".to_owned(), FieldType::F32)]);
            }
            Ok(())
        }),
    });
    let checked = env.check(&bytes).unwrap();
    assert_eq!(health_of(&checked), Health { current: 7.0 }.to_value());
    // A step that fails fails the check, naming the step.
    let mut env = Env::of(&game());
    env.migrations.push(Migration {
        version: 2,
        name: "broken".to_owned(),
        step: Box::new(|_| Err("no".to_owned())),
    });
    let e = env.check(&bytes).unwrap_err();
    assert!(e.detail.contains("`broken`"), "{e}");
    assert_eq!(e.problem, SaveProblem::MigrationFailed);
}

fn noop_step() -> Migration {
    Migration {
        version: 2,
        name: "to 2".to_owned(),
        step: Box::new(|_: &mut Migrating<'_>| Ok(())),
    }
}

/// The hermit's health after installing a checked save into a fresh modded world.
fn hermit_after_install(checked: &CheckedSave) -> Option<Health> {
    let mut g = Fixture::new_with(&modded(), register);
    let table = g.tables["vale"].clone();
    let warnings = install(&checked.state, &mut g.world, &mut g.streaming, &table);
    assert!(warnings.is_empty(), "{warnings:?}");
    g.update(300.0);
    g.settle();
    let e = live(&g, placed_id("hut", "hermit"));
    g.world.get::<Health>(e).map(|h| h.clone())
}

// req: ENG-SAVE-026
#[test]
fn loading_never_changes_the_file_and_a_reenabled_mod_gets_its_state_back() {
    let f = modded_world();
    let dir = Dir::new();
    let path = dir.0.join("manual-1");
    let m = SavedMod {
        id: "hut".to_owned(),
        version: "1".to_owned(),
    };
    // A save of version 1, which needs the step to version 2.
    let bytes = file_of(&f, 1, std::slice::from_ref(&m));
    std::fs::write(&path, &bytes).unwrap();
    // The mod disabled: its entities are dropped from the prepared state only.
    let mut env = Env::of(&game());
    env.migrations.push(noop_step());
    let checked = env.check(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(checked.mods.removed, ["hut".to_owned()]);
    assert!(
        checked
            .state
            .entities()
            .all(|r| r.id != placed_id("hut", "hermit"))
    );
    assert_eq!(std::fs::read(&path).unwrap(), bytes, "byte-identical");
    // The mod enabled again: the file still holds its state.
    let mut env = Env::of(&modded());
    env.migrations.push(noop_step());
    env.mods = vec![m];
    let checked = env.check(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(
        hermit_after_install(&checked),
        Some(Health { current: 3.0 })
    );
}

// req: ENG-SAVE-035
#[test]
fn a_checked_save_holds_its_state_whatever_happens_to_the_file() {
    let f = modded_world();
    let dir = Dir::new();
    let path = dir.0.join("manual-1");
    std::fs::write(&path, file_of(&f, 2, &[])).unwrap();
    let env = Env::of(&modded());
    // The file is replaced after the check: the checked state loads.
    let checked = env.check(&std::fs::read(&path).unwrap()).unwrap();
    let other = {
        let mut g = modded_world();
        let e = live(&g, placed_id("hut", "hermit"));
        g.world.insert(e, Health { current: 99.0 });
        file_of(&g, 2, &[])
    };
    std::fs::write(&path, other).unwrap();
    assert_eq!(
        hermit_after_install(&checked),
        Some(Health { current: 3.0 })
    );
    // A second run: the file is deleted after the check.
    std::fs::write(&path, file_of(&f, 2, &[])).unwrap();
    let checked = env.check(&std::fs::read(&path).unwrap()).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(
        hermit_after_install(&checked),
        Some(Health { current: 3.0 })
    );
}

// req: ENG-SAVE-076
#[test]
fn a_component_naming_a_gone_entry_reverts_to_content() {
    let mut f = loaded(&game());
    let guard = placed_id("yard", "guard");
    f.world.insert(
        live(&f, guard),
        Home {
            place: EntryRef {
                kind: "item".to_owned(),
                id: "relic".to_owned(),
            },
            rank: 2,
        },
    );
    f.world.insert(live(&f, guard), Health { current: 7.0 });
    let checked = Env::of(&game()).check(&file_of(&f, 2, &[])).unwrap();
    let rec = checked.state.entities().find(|r| r.id == guard).unwrap();
    let names: Vec<&str> = rec.components.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        ["health"],
        "`home` left the delta; content has none, so it is absent"
    );
    assert_eq!(
        checked
            .warnings
            .iter()
            .filter(|w| w.contains("gone entries"))
            .count(),
        1
    );
}

// req: ENG-ARCH-025, ENG-DATA-003
#[test]
fn placed_ids_survive_another_cook_with_an_unrelated_entry_added() {
    let mut f = loaded(&game());
    let guard = placed_id("yard", "guard");
    f.world.insert(live(&f, guard), Health { current: 7.0 });
    let bytes = file_of(&f, 2, &[]);
    // The second cook: the place entry gained an unrelated entity and moved to another file.
    let recooked = game().replace(
        GAME,
        &format!("{GAME}, {{ id = \"well\", position = [9, 0, 0] }}"),
    );
    let env = Env::of(&recooked);
    let checked = env.check(&bytes).unwrap();
    assert!(checked.warnings.is_empty(), "{:?}", checked.warnings);
    let mut g = Fixture::new_with(&recooked, register);
    let table = g.tables["vale"].clone();
    install(&checked.state, &mut g.world, &mut g.streaming, &table);
    g.update(0.0);
    g.settle();
    assert_eq!(
        g.world.get::<Health>(live(&g, guard)).map(|h| h.clone()),
        Some(Health { current: 7.0 })
    );
}

// req: ENG-SAVE-080
#[test]
fn inconsistent_data_with_matching_checksums_fails() {
    use crate::state::{EntityRecord, SectionKey};
    let f = loaded(&game());
    let schema = schema_of(&f.world);
    let record = |id: u64, parent: Option<u64>| EntityRecord {
        id,
        entry: None,
        parent,
        carrier: None,
        components: Vec::new(),
        lost: Vec::new(),
        raw: None,
    };
    let save = |state: &crate::state::WorldState| {
        encode_save(&SaveFile {
            game_id: "testgame".to_owned(),
            save_version: 2,
            listing: Listing {
                playthrough: [1; 16],
                kind: SaveKind::Manual,
                sequence: 1,
                made_at: 0,
                played: 0,
                build: "t".to_owned(),
                game_value: Vec::new(),
                thumbnail: None,
            },
            mods: Vec::new(),
            schema: schema.clone(),
            body: encode_body(state, &schema).unwrap(),
        })
        .0
    };
    let base = capture(&f.world, &f.streaming, "vale", 1000);
    // One persistent ID in two sections.
    let mut twice = base.clone();
    twice
        .sections
        .insert(SectionKey::Area("a".to_owned()), vec![record(9, None)]);
    twice
        .sections
        .insert(SectionKey::Area("b".to_owned()), vec![record(9, None)]);
    let e = Env::of(&game()).check(&save(&twice)).unwrap_err();
    assert!(e.detail.contains("twice"), "{e}");
    assert_eq!(e.problem, SaveProblem::Damaged);
    // A parent cycle.
    let mut cycle = base.clone();
    cycle.sections.insert(
        SectionKey::Area("a".to_owned()),
        vec![record(7, Some(8)), record(8, Some(7))],
    );
    let e = Env::of(&game()).check(&save(&cycle)).unwrap_err();
    assert!(e.detail.contains("cycle"), "{e}");
    assert_eq!(e.problem, SaveProblem::Damaged);
}

// req: ENG-SAVE-077
#[test]
fn an_unchanged_release_check_decodes_no_component() {
    use std::sync::atomic::Ordering;
    let mut f = loaded(&game());
    let guard = placed_id("yard", "guard");
    f.world.insert(live(&f, guard), Health { current: 7.0 });
    let bytes = file_of(&f, 2, &[]);
    let env = Env::of(&game());
    let before = crate::state::COMPONENT_DECODES.load(Ordering::Relaxed);
    let checked = env.check_with(&bytes, true).unwrap();
    assert_eq!(
        crate::state::COMPONENT_DECODES.load(Ordering::Relaxed),
        before,
        "no component decoded"
    );
    // Loading decodes them when it installs the state.
    let mut g = Fixture::new_with(&game(), register);
    let table = g.tables["vale"].clone();
    install(checked.state(), &mut g.world, &mut g.streaming, &table);
    g.update(0.0);
    g.settle();
    assert_eq!(
        g.world.get::<Health>(live(&g, guard)).map(|h| h.clone()),
        Some(Health { current: 7.0 })
    );
    // With other mods, the check decodes.
    let mut modded = Env::of(&game());
    modded.mods = vec![SavedMod {
        id: "m".to_owned(),
        version: "1".to_owned(),
    }];
    modded.check_with(&bytes, true).unwrap();
    assert!(crate::state::COMPONENT_DECODES.load(Ordering::Relaxed) > before);
}

/// `health` as a later build has it, with an added `max` whose default is 100.
#[derive(Debug, Clone, PartialEq)]
struct HealthMax {
    current: f32,
    max: f32,
}

impl Serial for HealthMax {
    fn field_type() -> FieldType {
        FieldType::Struct(vec![
            ("current".to_owned(), FieldType::F32),
            ("max".to_owned(), FieldType::F32),
        ])
    }
    fn to_value(&self) -> Value {
        Value::Struct(vec![
            ("current".to_owned(), Value::F32(self.current)),
            ("max".to_owned(), Value::F32(self.max)),
        ])
    }
    fn from_value(v: &Value) -> Option<Self> {
        Some(Self {
            current: f32::from_value(v.field("current")?)?,
            max: f32::from_value(v.field("max")?)?,
        })
    }
    fn default_value() -> Value {
        HealthMax {
            current: 0.0,
            max: 100.0,
        }
        .to_value()
    }
}

fn register_max(w: &mut World) {
    w.register_serial::<HealthMax>("health");
    w.register_serial::<Home>("home");
}

// req: ENG-SAVE-008, ENG-SAVE-012
#[test]
fn an_added_field_spawns_with_its_default_and_no_step_runs() {
    let mut f = loaded(&game());
    let guard = placed_id("yard", "guard");
    let g = live(&f, guard);
    f.world.insert(g, Health { current: 3.0 });
    let home = Home {
        place: EntryRef {
            kind: "item".to_owned(),
            id: "sword".to_owned(),
        },
        rank: 2,
    };
    f.world.insert(g, home.clone());
    let wanderer = 900;
    let w = f.streaming.spawn_at(
        &mut f.world,
        wanderer,
        Transform::from_translation(Vec3::new(2.0, 0.0, 0.0)),
    );
    f.world.insert(w, Health { current: 4.0 });
    let bytes = file_of(&f, 2, &[]);
    // The later build: `health` has a field more; no migration step is registered.
    let mut later = Fixture::new_with(&game(), register_max);
    let mut env = Env::of(&game());
    env.schema = schema_of(&later.world);
    let checked = env.check(&bytes).unwrap();
    assert!(checked.warnings.is_empty(), "{:?}", checked.warnings);
    let table = later.tables["vale"].clone();
    let warnings = install(
        &checked.state,
        &mut later.world,
        &mut later.streaming,
        &table,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    later.update(0.0);
    later.settle();
    // Content gives the placed guard no health, so both take the field's default; the
    // saved fields and the other components keep their values.
    let health = |id| {
        later
            .world
            .get::<HealthMax>(live(&later, id))
            .map(|h| h.clone())
    };
    assert_eq!(
        health(guard),
        Some(HealthMax {
            current: 3.0,
            max: 100.0
        })
    );
    assert_eq!(
        health(wanderer),
        Some(HealthMax {
            current: 4.0,
            max: 100.0
        })
    );
    assert_eq!(
        later
            .world
            .get::<Home>(live(&later, guard))
            .map(|h| h.clone()),
        Some(home)
    );
}

// req: ENG-SAVE-049
#[test]
fn a_large_save_with_every_schema_changed_checks_within_the_load_budget() {
    // Scaled: 16 MiB of world state, every record under an older `health` schema, so each
    // needs field matching; the 64 MiB median runs on the reference machine.
    let f = loaded(&game());
    let mut state = capture(&f.world, &f.streaming, "vale", 0);
    let old = FieldType::Struct(vec![
        ("current".to_owned(), FieldType::I32),
        ("max".to_owned(), FieldType::F32),
        ("note".to_owned(), FieldType::String),
    ]);
    let note = "x".repeat(40);
    let records: Vec<crate::state::EntityRecord> = (1..=250_000u64)
        .map(|id| crate::state::EntityRecord {
            id,
            entry: None,
            parent: None,
            carrier: None,
            components: vec![
                (
                    "transform".to_owned(),
                    Transform::from_translation(Vec3::new(1.0, 0.0, 0.0)).to_value(),
                ),
                (
                    "health".to_owned(),
                    Value::Struct(vec![
                        ("current".to_owned(), Value::I32(5)),
                        ("max".to_owned(), Value::F32(9.0)),
                        ("note".to_owned(), Value::String(note.clone())),
                    ]),
                ),
            ],
            lost: Vec::new(),
            raw: None,
        })
        .collect();
    state.counter = 250_000;
    state
        .sections
        .insert(crate::state::SectionKey::Region("vale".to_owned()), records);
    let mut schema = schema_of(&f.world);
    for e in &mut schema {
        if e.name == "health" {
            e.ty = old.clone();
        }
    }
    let body = encode_body(&state, &schema).unwrap();
    assert!(body.len() >= 16 << 20, "{} bytes", body.len());
    let bytes = encode_save(&SaveFile {
        game_id: "testgame".to_owned(),
        save_version: 2,
        listing: Listing {
            playthrough: [1; 16],
            kind: SaveKind::Manual,
            sequence: 1,
            made_at: 0,
            played: 0,
            build: "old".to_owned(),
            game_value: Vec::new(),
            thumbnail: None,
        },
        mods: Vec::new(),
        body,
        schema,
    })
    .0;
    let env = Env::of(&game());
    let start = std::time::Instant::now();
    let checked = env.check(&bytes).unwrap();
    let took = start.elapsed();
    eprintln!("checked 16 MiB with every record matched in {took:?}");
    assert!(took < std::time::Duration::from_secs(10), "{took:?}");
    assert_eq!(checked.state.entities().count(), 250_000);
    assert!(checked.state.entities().all(|r| {
        r.components
            .iter()
            .any(|(n, v)| n == "health" && v.field("current") == Some(&Value::Absent))
    }));
}
