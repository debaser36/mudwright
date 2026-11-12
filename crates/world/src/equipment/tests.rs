use mudwright_core::math::Vec3;
use mudwright_core::serial_struct;
use mudwright_ecs::{Transform, World};

use super::*;
use crate::ids::{derived_id, placed_id};
use crate::inventory::Dest;
use crate::items::Carrier;
use crate::state::capture;
use crate::testkit::*;

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Edge { pub sharp: i32 }
}

fn register(w: &mut World) {
    w.register_serial::<Edge>("edge");
}

const KIT: &str = r#"[[slot]]
id = "torso"
name = "Torso"

[[slot]]
id = "hand"
name = "Hand"

[[item]]
id = "sword"
name = "Sword"
mesh = "items/sword"
slots = ["hand"]
components = { edge = { sharp = 5 } }

[[item]]
id = "armor"
name = "Armor"
mesh = "items/armor"
slots = ["torso"]

[[item]]
id = "dart"
name = "Dart"
mesh = "items/dart"
stack_limit = 20
slots = ["hand"]
tags = ["small"]

[[item]]
id = "pouch"
name = "Pouch"
mesh = "items/pouch"
accepts = ["small"]

[[character]]
id = "guard"
name = "Guard"
body = "bodies/guard"
components = { carrier = {} }
items = [{ item = "armor", equipped = "torso" }]

"#;

fn content() -> String {
    format!(
        "{KIT}{}",
        place(
            "yard",
            0.0,
            "load_distance = 50\n",
            "{ id = \"g\", position = [4, 0, 0], defines = \"guard\" }, { id = \"chest\", position = [6, 0, 0], components = { carrier = {} } }",
            "tex/other",
        )
    )
}

struct W {
    f: Fixture,
    next: u64,
}

impl W {
    fn new() -> Self {
        let mut f = Fixture::new_with(&content(), register);
        f.update(0.0);
        f.settle();
        let p = f.streaming.spawn_player(
            &mut f.world,
            1,
            Transform::from_translation(Vec3::new(1.0, 0.0, 0.0)),
        );
        f.world.insert(p, Carrier {});
        f.streaming.set_counter(1_000_000);
        Self { f, next: 100 }
    }

    fn give(&mut self, carrier: u64, item: &str, count: i64) -> Vec<u64> {
        let next = &mut self.next;
        let mut ids = || {
            *next += 1;
            *next
        };
        self.f
            .streaming
            .give(&mut self.f.world, &mut ids, carrier, item, count)
            .unwrap()
    }

    fn transfer(&mut self, stack: u64, dest: Dest, count: u32) -> Option<u64> {
        let next = &mut self.next;
        let mut ids = || {
            *next += 1;
            *next
        };
        self.f
            .streaming
            .transfer(&mut self.f.world, &mut ids, stack, dest, count)
            .unwrap()
    }

    fn equip(&mut self, item: u64, slot: &str) -> Result<(), String> {
        self.f.streaming.equip(&mut self.f.world, item, slot)
    }

    fn slot(&self, id: u64) -> Option<String> {
        self.f.streaming.equipped_slot(&self.f.world, id)
    }

    fn events(&self) -> usize {
        self.f.world.queued_events::<EquipChanged>()
    }

    fn state(&self) -> crate::state::WorldState {
        capture(&self.f.world, &self.f.streaming, "vale", 0)
    }
}

// req: ENG-ENT-028, ENG-ENT-051
#[test]
fn a_slot_holds_one_item_and_each_mark_change_sends_one_event() {
    let mut w = W::new();
    let a = w.give(1, "sword", 1)[0];
    let b = w.give(1, "sword", 1)[0];
    w.equip(a, "hand").unwrap();
    assert_eq!(w.events(), 1);
    w.equip(b, "hand").unwrap();
    assert_eq!(w.events(), 3, "into a filled slot: two");
    assert_eq!(w.slot(a), None);
    assert_eq!(w.slot(b).as_deref(), Some("hand"));
    // Moving and destroying an equipped item send one each.
    let chest = placed_id("yard", "chest");
    w.transfer(b, Dest::Carrier(chest), 1);
    assert_eq!(w.events(), 4);
    w.equip(a, "hand").unwrap();
    assert_eq!(w.events(), 5);
    w.f.streaming.destroy(&mut w.f.world, a);
    assert_eq!(w.events(), 6);
    // Unloading, reloading, saving, and loading send none.
    let c = w.give(1, "sword", 1)[0];
    w.equip(c, "hand").unwrap();
    let before = w.events();
    w.f.update(1000.0);
    w.f.settle();
    w.f.update(0.0);
    w.f.settle();
    assert_eq!(w.events(), before);
    assert_eq!(w.slot(derived_id("yard#g/armor")).as_deref(), Some("torso"));
    // Saving and loading send none either.
    let schema = crate::state::schema_of(&w.f.world);
    let state = w.state();
    let decoded = crate::state::decode_body(
        &crate::state::encode_body(&state, &schema).unwrap(),
        &schema,
    )
    .unwrap();
    let mut g = Fixture::new_with(&content(), register);
    let table = g.tables["vale"].clone();
    assert!(crate::state::install(&decoded, &mut g.world, &mut g.streaming, &table).is_empty());
    g.update(0.0);
    g.settle();
    assert_eq!(g.world.queued_events::<EquipChanged>(), 0);
    assert_eq!(
        g.streaming.equipped_slot(&g.world, c).as_deref(),
        Some("hand")
    );
}

// req: ENG-ENT-029
#[test]
fn an_item_equips_only_in_a_slot_it_lists_and_only_if_held_directly() {
    let mut w = W::new();
    let sword = w.give(1, "sword", 1)[0];
    let before = w.state();
    assert!(w.equip(sword, "torso").is_err());
    let pouch = w.give(1, "pouch", 1)[0];
    let dart = w.give(pouch, "dart", 1)[0];
    let with_pouch = w.state();
    assert_ne!(before, with_pouch);
    let e = w.equip(dart, "hand").unwrap_err();
    assert!(e.contains("directly"), "{e}");
    assert_eq!(w.state(), with_pouch);
    assert_eq!(w.events(), 0);
}

// req: ENG-ENT-030
#[test]
fn equipping_changes_only_equipped_marks() {
    let mut w = W::new();
    let a = w.give(1, "sword", 1)[0];
    let b = w.give(1, "sword", 1)[0];
    // Into an empty slot: that item's mark alone.
    let empty = w.state();
    w.equip(a, "hand").unwrap();
    let before = w.state();
    let changed: Vec<u64> = before
        .entities()
        .filter(|r| empty.entities().find(|o| o.id == r.id) != Some(*r))
        .map(|r| r.id)
        .collect();
    assert_eq!(changed, [a]);
    w.equip(b, "hand").unwrap();
    let after = w.state();
    let changed: Vec<u64> = after
        .entities()
        .filter(|r| before.entities().find(|o| o.id == r.id) != Some(*r))
        .map(|r| r.id)
        .collect();
    assert_eq!(changed.len(), 2, "{changed:?}");
    assert!(changed.contains(&a) && changed.contains(&b));
    for id in [a, b] {
        let old = before.entities().find(|r| r.id == id).unwrap();
        let new = after.entities().find(|r| r.id == id).unwrap();
        let differ: Vec<&str> = new
            .components
            .iter()
            .filter(|c| !old.components.contains(c))
            .map(|(n, _)| n.as_str())
            .chain(
                old.components
                    .iter()
                    .filter(|c| !new.components.contains(c))
                    .map(|(n, _)| n.as_str()),
            )
            .collect();
        assert_eq!(differ, ["equipped"], "{id:#x}");
    }
}

// req: ENG-ENT-032, ENG-ENT-033
#[test]
fn a_starting_row_equips_at_spawn_and_a_transfer_takes_the_mark_off() {
    let mut w = W::new();
    let armor = derived_id("yard#g/armor");
    let guard = placed_id("yard", "g");
    assert_eq!(w.slot(armor).as_deref(), Some("torso"));
    assert_eq!(
        w.f.streaming.in_slot(&w.f.world, guard, "torso"),
        Some(armor)
    );
    // Nothing changed: the mark adds nothing to a save.
    assert_eq!(w.state().entities().filter(|r| r.id != 1).count(), 0);
    let taken = w.transfer(armor, Dest::Carrier(1), 1).unwrap();
    assert_eq!(w.slot(taken), None);
    assert_eq!(w.f.streaming.in_slot(&w.f.world, guard, "torso"), None);
    w.equip(taken, "torso").unwrap();
    assert_eq!(w.f.streaming.in_slot(&w.f.world, 1, "torso"), Some(taken));
    // A move to the chest empties the slot.
    let chest = placed_id("yard", "chest");
    w.transfer(taken, Dest::Carrier(chest), 1);
    assert_eq!(w.slot(taken), None);
    assert_eq!(w.f.streaming.in_slot(&w.f.world, 1, "torso"), None);
}

// req: ENG-ENT-015
#[test]
fn a_split_leaves_the_mark_on_the_rest_and_an_equipped_stack_doesnt_merge() {
    let mut w = W::new();
    let darts = w.give(1, "dart", 20)[0];
    w.equip(darts, "hand").unwrap();
    let e = match w.f.streaming.resolve(darts) {
        crate::stream::Resolved::Live(e) => e,
        other => panic!("{other:?}"),
    };
    w.f.world.insert(e, Edge { sharp: 3 });
    let chest = placed_id("yard", "chest");
    let moved = w.transfer(darts, Dest::Carrier(chest), 5).unwrap();
    assert_ne!(moved, darts);
    assert_eq!(w.f.streaming.count_of(&w.f.world, darts), 15);
    assert_eq!(w.f.streaming.count_of(&w.f.world, moved), 5);
    assert_eq!(w.slot(darts).as_deref(), Some("hand"));
    assert_eq!(w.slot(moved), None);
    let m = match w.f.streaming.resolve(moved) {
        crate::stream::Resolved::Live(e) => e,
        other => panic!("{other:?}"),
    };
    assert_eq!(w.f.world.get::<Edge>(m).unwrap().sharp, 3);
    // Unchanged darts moved back don't merge into the equipped stack.
    let fresh = w.give(chest, "dart", 4)[0];
    w.transfer(fresh, Dest::Carrier(1), 4);
    let mine: Vec<u64> =
        w.f.streaming
            .carried_items(1)
            .into_iter()
            .filter(|id| w.f.streaming.item_entry(*id).as_deref() == Some("dart"))
            .collect();
    assert_eq!(mine.len(), 2, "two stacks remain");
}

// req: ENG-ENT-044
#[test]
fn equipped_rows_are_checked_at_cook_time() {
    use mudwright_content::{KindRegistry, LogicRegistry, validate};
    let mut world = World::new();
    crate::stream::register_components(&mut world);
    register(&mut world);
    world.end_startup();
    let mut kinds = KindRegistry::with_engine_kinds();
    crate::place::register_world_kinds(&mut kinds, std::sync::Arc::new(crate::place::NoBounds));
    crate::define::EntityKinds::new(crate::define::ComponentTypes::of(&world)).register(&mut kinds);
    for (rows, why) in [
        ("{ item = \"armor\", equipped = \"hand\" }", "doesn't list"),
        (
            "{ item = \"dart\", count = 30, equipped = \"hand\" }",
            "more than one stack",
        ),
        (
            "{ item = \"sword\", equipped = \"hand\" }, { item = \"dart\", equipped = \"hand\" }",
            "both start equipped",
        ),
    ] {
        let text = KIT.replace(
            "items = [{ item = \"armor\", equipped = \"torso\" }]",
            &format!("items = [{rows}]"),
        );
        let files = vec![
            (
                "r.toml".to_owned(),
                "[[region]]\nid = \"vale\"\n".to_owned(),
            ),
            ("c.toml".to_owned(), text),
        ];
        let v = validate(&files, &kinds, &LogicRegistry::new());
        let e: Vec<String> = v.errors.iter().map(|e| e.to_string()).collect();
        assert_eq!(e.len(), 1, "{rows}: {e:?}");
        assert!(e[0].contains(why) && e[0].contains("line"), "{e:?}");
    }
}
