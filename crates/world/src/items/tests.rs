use std::collections::BTreeSet;
use std::sync::Arc;

use mudwright_content::{KindRegistry, LogicRegistry, Validated, validate};
use mudwright_core::math::Vec3;
use mudwright_core::serial::EntryRef;
use mudwright_core::serial_struct;
use mudwright_ecs::{Transform, World};

use super::*;
use crate::define::{ComponentTypes, EntityKinds};
use crate::ids::placed_id;
use crate::place::{NoBounds, register_world_kinds};
use crate::state::capture;
use crate::stream::{Persistent, Resolved};
use crate::testkit::*;

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Edge { pub sharp: i32 }
}

fn register(w: &mut World) {
    w.register_serial::<Edge>("edge");
}

fn kinds() -> KindRegistry {
    let mut world = World::new();
    crate::stream::register_components(&mut world);
    register(&mut world);
    world.end_startup();
    let mut kinds = KindRegistry::with_engine_kinds();
    register_world_kinds(&mut kinds, Arc::new(NoBounds));
    EntityKinds::new(ComponentTypes::of(&world)).register(&mut kinds);
    kinds
}

fn run(text: &str) -> Validated {
    let files = vec![
        (
            "r.toml".to_owned(),
            "[[region]]\nid = \"vale\"\n".to_owned(),
        ),
        ("c.toml".to_owned(), text.to_owned()),
    ];
    validate(&files, &kinds(), &LogicRegistry::new())
}

fn errors(v: &Validated) -> Vec<String> {
    v.errors.iter().map(|e| e.to_string()).collect()
}

fn item(id: &str, extra: &str) -> String {
    format!("[[item]]\nid = \"{id}\"\nname = \"{id}\"\nmesh = \"items/{id}\"\n{extra}\n")
}

fn guard(items: &str) -> String {
    format!(
        "[[character]]\nid = \"guard\"\nname = \"Guard\"\nbody = \"bodies/guard\"\ncomponents = {{ carrier = {{}} }}\nitems = [{items}]\n\n"
    )
}

// req: ENG-ENT-048
#[test]
fn an_item_without_name_or_mesh_and_a_character_without_name_or_body_fail() {
    for (text, entry) in [
        ("[[item]]\nid = \"rock\"\nname = \"Rock\"\n", "rock"),
        ("[[item]]\nid = \"rock\"\nmesh = \"items/rock\"\n", "rock"),
        ("[[slot]]\nid = \"head\"\n", "head"),
        (
            "[[character]]\nid = \"monk\"\nbody = \"bodies/monk\"\n",
            "monk",
        ),
        ("[[character]]\nid = \"monk\"\nname = \"Monk\"\n", "monk"),
    ] {
        let e = errors(&run(text));
        assert_eq!(e.len(), 1, "{text}: {e:?}");
        assert!(e[0].contains(&format!("entry `{entry}`")), "{e:?}");
    }
}

// req: ENG-ENT-017
#[test]
fn starting_ids_are_stable_and_ignore_the_order_of_the_list() {
    let content = |rows: &str| {
        format!(
            "{}{}{}",
            item("sword", ""),
            item("gold", "stack_limit = 100"),
            guard(rows)
        )
    };
    let ids = |text: &str| -> BTreeSet<u64> {
        let v = run(text);
        assert!(v.errors.is_empty(), "{:?}", errors(&v));
        let index = ItemIndex::of(v.entries.values());
        index
            .stacks("yard#g1", index.rows_of("guard"))
            .iter()
            .map(|s| s.id)
            .collect()
    };
    let a = ids(&content(
        "{ item = \"sword\" }, { item = \"gold\", count = 12 }",
    ));
    let b = ids(&content(
        "{ item = \"sword\" }, { item = \"gold\", count = 12 }",
    ));
    let reordered = ids(&content(
        "{ item = \"gold\", count = 12 }, { item = \"sword\" }",
    ));
    assert_eq!(a.len(), 2);
    assert_eq!(a, b, "two cooks");
    assert_eq!(a, reordered);
    assert!(a.contains(&crate::ids::derived_id("yard#g1/sword")));
    // One entry listed twice is invalid, at the second row.
    let e = errors(&run(&content("{ item = \"sword\" }, { item = \"sword\" }")));
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(
        e[0].contains("c.toml, line") && e[0].contains("`sword` is listed twice"),
        "{e:?}"
    );
}

// req: ENG-ENT-042
#[test]
fn a_row_past_the_stack_limit_gives_several_stacks_each_with_its_own_id() {
    let text = format!(
        "{}{}{}",
        item("torch", ""),
        item("arrow", "stack_limit = 20"),
        guard("{ item = \"torch\", count = 3 }, { item = \"arrow\", count = 50 }")
    );
    let stacks = |text: &str| {
        let v = run(text);
        assert!(v.errors.is_empty(), "{:?}", errors(&v));
        let index = ItemIndex::of(v.entries.values());
        index.stacks("yard#g1", index.rows_of("guard"))
    };
    let first = stacks(&text);
    assert_eq!(first, stacks(&text), "equal across two cooks");
    let torches: Vec<&StartingStack> = first.iter().filter(|s| s.item == "torch").collect();
    assert_eq!(torches.len(), 3);
    assert_eq!(
        torches.iter().map(|s| s.id).collect::<BTreeSet<_>>().len(),
        3,
        "distinct IDs"
    );
    assert_eq!(torches[1].key, "yard#g1/torch/2");
    let arrows: Vec<u32> = first
        .iter()
        .filter(|s| s.item == "arrow")
        .map(|s| s.count)
        .collect();
    assert_eq!(arrows, [20, 20, 10]);
    // More than 1,024 stacks is invalid.
    let too_many = format!(
        "{}{}",
        item("torch", ""),
        guard("{ item = \"torch\", count = 1025 }")
    );
    let e = errors(&run(&too_many));
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(e[0].contains("1024 stacks"), "{e:?}");
}

// req: ENG-ENT-052
#[test]
fn items_carry_only_through_accepts_and_carriers_need_the_component() {
    let text = format!(
        "{}{}",
        item("bag", "components = { carrier = {} }"),
        place_entry("{ id = \"crate\", position = [1, 0, 0], items = [{ item = \"bag\" }] }")
    );
    let e = errors(&run(&text));
    assert_eq!(e.len(), 2, "{e:?}");
    assert!(
        e.iter().any(|e| e.contains("only through `accepts`")),
        "{e:?}"
    );
    assert!(
        e.iter().any(|e| e.contains("no carrier component")),
        "{e:?}"
    );
}

fn place_entry(entities: &str) -> String {
    format!(
        "[[place]]\nid = \"yard\"\nregion = \"vale\"\nload_distance = 50\nentities = [{entities}]\n\n"
    )
}

const KIT: &str = r#"[[item]]
id = "sword"
name = "Sword"
mesh = "items/sword"
components = { edge = { sharp = 5 } }

[[item]]
id = "gold"
name = "Gold"
mesh = "items/gold"
stack_limit = 100

[[item]]
id = "key"
name = "Key"
mesh = "items/key"
tags = ["key"]

[[item]]
id = "keyring"
name = "Keyring"
mesh = "items/keyring"
accepts = ["key"]
items = [{ item = "key", count = 2 }]

[[character]]
id = "guard"
name = "Guard"
body = "bodies/guard"
components = { carrier = {} }
items = [{ item = "sword" }, { item = "gold", count = 12 }]

"#;

fn npcs(n: usize) -> String {
    let list: Vec<String> = (0..n)
        .map(|i| format!("{{ id = \"g{i}\", position = [{i}, 0, 0], defines = \"guard\" }}"))
        .collect();
    format!(
        "{KIT}{}",
        place(
            "yard",
            0.0,
            "load_distance = 50\n",
            &format!(
                "{}, {{ id = \"chest\", position = [30, 0, 0], components = {{ carrier = {{}} }}, items = [{{ item = \"keyring\" }}] }}",
                list.join(", ")
            ),
            "tex/other",
        )
    )
}

fn loaded(n: usize) -> Fixture {
    let mut f = Fixture::new_with(&npcs(n), register);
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

// req: ENG-ENT-016
#[test]
fn pristine_starting_items_add_nothing_to_a_save() {
    let mut f = loaded(20);
    // Each guard carries its sword and a stack of 12 gold.
    let g0 = placed_id("yard", "g0");
    let sword = crate::ids::derived_id("yard#g0/sword");
    let s = live(&f, sword);
    assert_eq!(f.world.parent(s), Some(live(&f, g0)));
    assert_eq!(f.world.get::<Edge>(s).unwrap().sharp, 5);
    let gold = live(&f, crate::ids::derived_id("yard#g0/gold"));
    assert_eq!(f.world.get::<Stack>(gold).unwrap().count, 12);
    let state = capture(&f.world, &f.streaming, "vale", 0);
    assert_eq!(
        state.entities().count(),
        0,
        "{:?}",
        state.entities().collect::<Vec<_>>()
    );
    assert!(state.area_record.is_empty());
    // A guard spawned during play adds one record per starting stack.
    let mut next = 100;
    let (id, _) = f
        .streaming
        .spawn_defined(
            &mut f.world,
            &mut || {
                next += 1;
                next
            },
            &EntryRef {
                kind: "character".to_owned(),
                id: "guard".to_owned(),
            },
            Transform::from_translation(Vec3::new(5.0, 0.0, 0.0)),
        )
        .unwrap();
    f.streaming.set_counter(1000);
    let state = capture(&f.world, &f.streaming, "vale", 1000);
    let records: Vec<_> = state.entities().collect();
    assert_eq!(records.len(), 3, "the guard and its 2 stacks: {records:?}");
    let carried: Vec<_> = records.iter().filter(|r| r.carrier == Some(id)).collect();
    assert_eq!(carried.len(), 2);
    assert_eq!(
        state
            .area_record
            .values()
            .filter(|h| **h == crate::state::Held::Carrier(id))
            .count(),
        2,
        "{:?}",
        state.area_record
    );
}

// req: ENG-ENT-043
#[test]
fn a_container_items_starting_items_spawn_with_it_and_add_nothing_to_a_save() {
    let f = loaded(1);
    let chest = placed_id("yard", "chest");
    let ring = crate::ids::derived_id("yard#chest/keyring");
    let keys = [
        crate::ids::derived_id("yard#chest/keyring/key"),
        crate::ids::derived_id("yard#chest/keyring/key/2"),
    ];
    assert_eq!(f.world.parent(live(&f, ring)), Some(live(&f, chest)));
    for k in keys {
        assert_eq!(f.world.parent(live(&f, k)), Some(live(&f, ring)));
    }
    let state = capture(&f.world, &f.streaming, "vale", 0);
    assert!(
        state
            .entities()
            .all(|r| r.id != ring && !keys.contains(&r.id)),
        "{:?}",
        state.entities().collect::<Vec<_>>()
    );
    // A starting item the container doesn't accept is invalid.
    let bad = npcs(1).replace(
        "items = [{ item = \"key\", count = 2 }]",
        "items = [{ item = \"sword\" }]",
    );
    let e = errors(&run(&bad));
    assert!(e.iter().any(|e| e.contains("`sword` has no tag")), "{e:?}");
}

#[test]
fn a_changed_starting_item_stays_with_its_carrier_through_an_unload() {
    let mut f = loaded(1);
    let sword = crate::ids::derived_id("yard#g0/sword");
    let gold = crate::ids::derived_id("yard#g0/gold");
    let s = live(&f, sword);
    f.world.get_mut::<Edge>(s).unwrap().sharp = 1;
    f.update(1000.0);
    f.settle();
    assert_eq!(f.world.query::<&Persistent>().count(), 0);
    // The unchanged gold is pristine again; the sword is stored with the guard.
    assert!(f.streaming.state_of(gold).is_none() && !f.streaming.extras.contains_key(&gold));
    let state = capture(&f.world, &f.streaming, "vale", 0);
    let rec = state.entities().find(|r| r.id == sword).unwrap();
    assert_eq!(rec.carrier, Some(placed_id("yard", "g0")));
    f.update(0.0);
    f.settle();
    let s = live(&f, sword);
    assert_eq!(f.world.get::<Edge>(s).unwrap().sharp, 1);
    assert_eq!(f.world.parent(s), Some(live(&f, placed_id("yard", "g0"))));
    assert_eq!(f.world.get::<Stack>(live(&f, gold)).unwrap().count, 12);
}

#[test]
fn starting_items_are_in_the_placed_id_index() {
    let f = loaded(2);
    let placed = &f.tables["vale"].placed;
    for key in [
        "yard#g1/sword",
        "yard#g1/gold",
        "yard#chest/keyring",
        "yard#chest/keyring/key/2",
    ] {
        assert_eq!(
            placed.get(&crate::ids::derived_id(key)).map(String::as_str),
            Some("yard"),
            "{key}"
        );
    }
}

// req: ENG-ENT-021
#[test]
fn a_container_that_can_hold_a_container_is_invalid_and_the_later_entry_fails() {
    let bag = item("bag", "tags = [\"bag\"]\naccepts = [\"coin\"]");
    let sack = item("sack", "accepts = [\"bag\"]");
    let v = run(&format!("{bag}{sack}"));
    let e = errors(&v);
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(
        e[0].contains("entry `sack`") && e[0].contains("`bag`"),
        "the later one, naming both: {e:?}"
    );
    assert!(v.get("item", "bag").is_some());
    // A mod adding such an item is the one disabled; the game's entry stays.
    let layers = [
        mudwright_content::Layer {
            mod_id: None,
            files: vec![
                (
                    "r.toml".to_owned(),
                    "[[region]]\nid = \"vale\"\n".to_owned(),
                ),
                ("g.toml".to_owned(), bag.clone()),
            ],
        },
        mudwright_content::Layer {
            mod_id: Some("sacks".to_owned()),
            files: vec![("a.toml".to_owned(), sack.clone())],
        },
    ];
    let report = mudwright_content::validate_stack(&layers, &kinds(), &LogicRegistry::new());
    assert!(!report.mods[0].active, "{:?}", report.mods);
    assert!(report.content.get("item", "bag").is_some());
    assert!(report.content.get("item", "sack").is_none());
}

// req: ENG-ENT-056
#[test]
fn the_cooker_leaves_a_characters_notes_out() {
    let text = "[[character]]\nid = \"monk\"\nname = \"Monk\"\nbody = \"bodies/monk\"\nnotes = \"SECRET-PLOT-NOTE\"\n";
    let v = run(text);
    assert!(v.errors.is_empty(), "{:?}", errors(&v));
    assert!(v.get("character", "monk").is_some());
    let assets = mudwright_content::cook_entries(&v, &kinds());
    let bytes: Vec<u8> = assets
        .iter()
        .flat_map(|a| a.parts.iter().flatten().copied())
        .collect();
    let needle = b"SECRET-PLOT-NOTE";
    assert!(!bytes.windows(needle.len()).any(|w| w == needle));
}
