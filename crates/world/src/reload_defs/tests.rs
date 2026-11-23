use std::sync::Arc;

use mudwright_core::serial_struct;
use mudwright_ecs::{Transform, World};

use crate::define::Definitions;
use crate::ids::{derived_id, placed_id};
use crate::inventory::Dest;
use crate::items::{Carrier, Stack};
use crate::stream::Resolved;
use crate::testkit::*;

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Edge { pub sharp: i32 }
}

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Heft { pub kg: i32 }
}

fn register(w: &mut World) {
    w.register_serial::<Edge>("edge");
    w.register_serial::<Heft>("heft");
}

const KIT: &str = r#"[[slot]]
id = "hand"
name = "Hand"

[[item]]
id = "sword"
name = "Sword"
mesh = "items/sword"
slots = ["hand"]
components = { edge = { sharp = 5 }, heft = { kg = 1 } }

[[item]]
id = "gold"
name = "Gold"
mesh = "items/gold"
stack_limit = 100

[[item]]
id = "bread"
name = "Bread"
mesh = "items/bread"

[[character]]
id = "guard"
name = "Guard"
body = "bodies/guard"
components = { carrier = {} }
items = [{ item = "gold", count = 12 }, { item = "sword" }]

"#;

fn content(kit: &str) -> String {
    format!(
        "{kit}{}{}",
        place(
            "yard",
            0.0,
            "load_distance = 50\n",
            "{ id = \"blade\", position = [2, 0, 0], defines = \"sword\" }, { id = \"g\", position = [4, 0, 0], defines = \"guard\" }",
            "tex/other",
        ),
        place(
            "far",
            600.0,
            "load_distance = 50\n",
            "{ id = \"chest\", position = [600, 0, 0], components = { carrier = {} }, items = [{ item = \"sword\" }] }",
            "tex/other",
        )
    )
}

fn defs(text: &str) -> Arc<Definitions> {
    Fixture::new_with(text, register)
        .streaming
        .definitions()
        .clone()
}

fn live(f: &Fixture, id: u64) -> mudwright_ecs::Entity {
    match f.streaming.resolve(id) {
        Resolved::Live(e) => e,
        other => panic!("{id:#x}: {other:?}"),
    }
}

fn sharp(f: &Fixture, id: u64) -> Option<i32> {
    match f.streaming.resolve(id) {
        Resolved::Live(e) => f.world.get::<Edge>(e).map(|x| x.sharp),
        Resolved::NotLoaded => {
            f.streaming
                .stored_component(id, "edge")
                .and_then(|v| match v.field("sharp") {
                    Some(mudwright_core::serial::Value::I32(n)) => Some(*n),
                    _ => None,
                })
        }
        _ => None,
    }
}

// req: ENG-ENT-036
#[test]
fn a_changed_definition_reaches_live_carried_and_stored_entities_and_rows() {
    let text = content(KIT);
    let mut f = Fixture::new_with(&text, register);
    f.update(0.0);
    f.settle();
    let p = f
        .streaming
        .spawn_player(&mut f.world, 1, Transform::IDENTITY);
    f.world.insert(p, Carrier {});
    f.streaming.set_counter(1000);
    let mut next = 100;
    let mut ids = || {
        next += 1;
        next
    };
    let carried = f
        .streaming
        .give(&mut f.world, &mut ids, 1, "sword", 1)
        .unwrap()[0];
    // A sword already looted from the guard, with a changed edge.
    let looted_old = derived_id("yard#g/sword");
    f.world.get_mut::<Edge>(live(&f, looted_old)).unwrap().sharp = 2;
    let looted = f
        .streaming
        .transfer(&mut f.world, &mut ids, looted_old, Dest::Carrier(1), 1)
        .unwrap()
        .unwrap();
    let blade = placed_id("yard", "blade");
    // The chest's area loads; its sword gets state of its own; the area unloads.
    f.update(600.0);
    f.settle();
    let stored = derived_id("far#chest/sword");
    f.world.get_mut::<Heft>(live(&f, stored)).unwrap().kg = 9;
    f.update(0.0);
    f.settle();
    assert_eq!(f.streaming.resolve(stored), Resolved::NotLoaded);
    // The sword's edge changes; the guard gains bread and its gold count changes.
    let edited = content(
        &KIT.replace("edge = { sharp = 5 }", "edge = { sharp = 7 }")
            .replace(
                "items = [{ item = \"gold\", count = 12 }, { item = \"sword\" }]",
                "items = [{ item = \"gold\", count = 20 }, { item = \"sword\" }, { item = \"bread\" }]",
            ),
    );
    let warnings = f.streaming.reload_definitions(&mut f.world, defs(&edited));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(sharp(&f, blade), Some(7), "live");
    assert_eq!(sharp(&f, carried), Some(7), "carried");
    assert_eq!(sharp(&f, stored), Some(7), "stored");
    let heft = f
        .streaming
        .stored_component(stored, "heft")
        .and_then(|v| v.field("kg").cloned());
    assert_eq!(
        heft,
        Some(mudwright_core::serial::Value::I32(9)),
        "its own state stays"
    );
    assert_eq!(sharp(&f, looted), Some(2), "the looted one is unchanged");
    let guard = placed_id("yard", "g");
    let bread = derived_id("yard#g/bread");
    assert_eq!(f.world.parent(live(&f, bread)), Some(live(&f, guard)));
    let gold = derived_id("yard#g/gold");
    assert_eq!(f.world.get::<Stack>(live(&f, gold)).unwrap().count, 20);
    // Removing the row removes the pristine bread.
    let fewer = content(&KIT.replace("edge = { sharp = 5 }", "edge = { sharp = 7 }"));
    f.streaming.reload_definitions(&mut f.world, defs(&fewer));
    assert!(!matches!(f.streaming.resolve(bread), Resolved::Live(_)));
    assert!(!f.streaming.carried_items(guard).contains(&bread));
}

// req: ENG-ENT-057
#[test]
fn a_reload_that_takes_a_slot_away_unequips_with_a_warning_and_no_event() {
    let text = content(KIT);
    let mut f = Fixture::new_with(&text, register);
    f.update(0.0);
    f.settle();
    let p = f
        .streaming
        .spawn_player(&mut f.world, 1, Transform::IDENTITY);
    f.world.insert(p, Carrier {});
    f.streaming.set_counter(1000);
    let mut next = 100;
    let sword = f
        .streaming
        .give(
            &mut f.world,
            &mut || {
                next += 1;
                next
            },
            1,
            "sword",
            1,
        )
        .unwrap()[0];
    f.streaming.equip(&mut f.world, sword, "hand").unwrap();
    let events = f.world.queued_events::<crate::equipment::EquipChanged>();
    let edited = content(&KIT.replace("slots = [\"hand\"]\n", ""));
    let warnings = f.streaming.reload_definitions(&mut f.world, defs(&edited));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("`sword`") && warnings[0].contains("`hand`"));
    assert_eq!(f.streaming.equipped_slot(&f.world, sword), None);
    assert_eq!(f.streaming.carrier_of(sword), Some(1), "still carried");
    assert_eq!(
        f.world.queued_events::<crate::equipment::EquipChanged>(),
        events
    );
}

// req: ENG-WORLD-043
#[test]
fn a_stored_entity_moved_into_an_area_has_its_assets_in_that_areas_load_group() {
    let text = format!(
        "[[character]]\nid = \"wolf\"\nname = \"Wolf\"\nbody = \"tex/shared\"\n\n{}{}",
        place(
            "den",
            0.0,
            "load_distance = 50\n",
            "{ id = \"rock\", position = [0, 0, 0] }",
            "tex/other"
        ),
        place(
            "hut",
            300.0,
            "load_distance = 50\n",
            "{ id = \"post\", position = [300, 0, 0] }",
            "tex/other"
        ),
    );
    let mut f = Fixture::new_with(&text, register);
    f.update(300.0);
    f.settle();
    // A wolf follows into the hut's area and is stored there when it unloads.
    let wolf = f
        .streaming
        .spawn_defined(
            &mut f.world,
            &mut || 50,
            &mudwright_core::serial::EntryRef {
                kind: "character".to_owned(),
                id: "wolf".to_owned(),
            },
            Transform::from_translation(mudwright_core::math::Vec3::new(300.0, 0.0, 0.0)),
        )
        .unwrap()
        .0;
    f.streaming.check_holders(&mut f.world);
    f.update(1000.0);
    f.settle();
    assert!(matches!(
        f.streaming.state_of(wolf),
        Some(crate::stream::EntityState::Stored { holder, .. }) if holder == "hut"
    ));
    let body = mudwright_assets::AssetId::of("tex/shared");
    assert!(!f.assets.is_loaded(body), "no one needed it yet");
    // The area loads again: the wolf's body is loaded before the area counts as loaded.
    f.update(300.0);
    for _ in 0..10_000 {
        mudwright_assets::step2(&mut f.pool, &mut f.assets);
        f.streaming.step(
            &mut f.world,
            &f.assets,
            crate::stream::Slice::Budget(std::time::Duration::from_micros(200)),
        );
        if f.stage("hut") == Some(crate::stream::AreaStage::Loaded) {
            break;
        }
        if f.pool.pending() > 0 {
            f.pool.wait_for_results(1);
        }
    }
    assert_eq!(f.stage("hut"), Some(crate::stream::AreaStage::Loaded));
    assert!(f.assets.is_loaded(body));
    assert!(matches!(f.streaming.resolve(wolf), Resolved::Live(_)));
}
