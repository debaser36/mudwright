use mudwright_core::math::Vec3;
use mudwright_core::serial::Serial;
use mudwright_core::serial_struct;
use mudwright_ecs::{Transform, World};

use super::*;
use crate::ids::{derived_id, placed_id};
use crate::items::Carrier;
use crate::state::{capture, decode_body, encode_body, install, schema_of};
use crate::stream::Resolved;
use crate::testkit::*;

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Edge { pub sharp: i32 }
}

fn register(w: &mut World) {
    w.register_serial::<Edge>("edge");
}

const KIT: &str = r#"[[item]]
id = "sword"
name = "Sword"
mesh = "items/sword"
components = { edge = { sharp = 5 } }

[[item]]
id = "arrow"
name = "Arrow"
mesh = "items/arrow"
stack_limit = 50

[[item]]
id = "bolt"
name = "Bolt"
mesh = "items/bolt"
stack_limit = 20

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

[[character]]
id = "guard"
name = "Guard"
body = "bodies/guard"
components = { carrier = {} }
items = [{ item = "sword" }]

"#;

fn content(guard_items: &str) -> String {
    format!(
        "{}{}{}",
        KIT.replace("items = [{ item = \"sword\" }]", guard_items),
        place(
            "yard",
            0.0,
            "load_distance = 50\n",
            "{ id = \"blade\", position = [2, 0, 0], defines = \"sword\" }, { id = \"quiver\", position = [3, 0, 0], defines = \"arrow\" }, { id = \"g\", position = [4, 0, 0], defines = \"guard\" }, { id = \"chest\", position = [6, 0, 0], components = { carrier = {} } }",
            "tex/other",
        ),
        place(
            "far",
            600.0,
            "load_distance = 50\n",
            "{ id = \"post\", position = [600, 0, 0] }",
            "tex/other"
        )
    )
}

struct World2 {
    f: Fixture,
    next: u64,
}

impl World2 {
    fn new() -> Self {
        Self::with(&content("items = [{ item = \"sword\" }]"))
    }

    fn with(text: &str) -> Self {
        let mut f = Fixture::new_with(text, register);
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

    fn transfer(&mut self, stack: u64, dest: Dest, count: u32) -> Result<Option<u64>, String> {
        let next = &mut self.next;
        let mut ids = || {
            *next += 1;
            *next
        };
        self.f
            .streaming
            .transfer(&mut self.f.world, &mut ids, stack, dest, count)
    }

    fn give(&mut self, carrier: u64, item: &str, count: i64) -> Result<Vec<u64>, String> {
        let next = &mut self.next;
        let mut ids = || {
            *next += 1;
            *next
        };
        self.f
            .streaming
            .give(&mut self.f.world, &mut ids, carrier, item, count)
    }

    fn count(&self, id: u64) -> u32 {
        self.f.streaming.count_of(&self.f.world, id)
    }

    fn edge(&self, id: u64) -> Option<i32> {
        let v = match self.f.streaming.resolve(id) {
            Resolved::Live(e) => self
                .f
                .world
                .serialize_entity(e)
                .into_iter()
                .find(|(n, _)| *n == "edge")
                .map(|(_, v)| v),
            Resolved::NotLoaded => self.f.streaming.stored_component(id, "edge"),
            _ => None,
        };
        v.and_then(|v| Edge::from_value(&v)).map(|e| e.sharp)
    }

    fn live(&self, id: u64) -> mudwright_ecs::Entity {
        match self.f.streaming.resolve(id) {
            Resolved::Live(e) => e,
            other => panic!("{id:#x}: {other:?}"),
        }
    }

    /// Saves, and loads the save into a fresh world of the same content.
    fn round_trip(&mut self, text: &str) {
        let schema = schema_of(&self.f.world);
        let state = capture(&self.f.world, &self.f.streaming, "vale", self.next + 1);
        let decoded = decode_body(&encode_body(&state, &schema).unwrap(), &schema).unwrap();
        let mut g = Fixture::new_with(text, register);
        let table = g.tables["vale"].clone();
        let warnings = install(&decoded, &mut g.world, &mut g.streaming, &table);
        assert!(warnings.is_empty(), "{warnings:?}");
        g.streaming.set_counter(1_000_000);
        g.update(0.0);
        g.settle();
        self.f = g;
    }
}

fn horizontal(a: Vec3, b: Vec3) -> f32 {
    ((a.x - b.x).powi(2) + (a.z - b.z).powi(2)).sqrt()
}

// req: ENG-ENT-011
#[test]
fn an_item_keeps_its_id_and_state_through_pickup_transfer_save_and_drop() {
    let mut w = World2::new();
    let blade = placed_id("yard", "blade");
    let chest = placed_id("yard", "chest");
    let e = w.live(blade);
    w.f.world.get_mut::<Edge>(e).unwrap().sharp = 9;
    // Picked up.
    assert_eq!(w.transfer(blade, Dest::Carrier(1), 1), Ok(Some(blade)));
    assert_eq!(w.f.streaming.carried_items(1), [blade]);
    assert_eq!(w.edge(blade), Some(9));
    // Moved to the chest, saved, and loaded.
    assert_eq!(w.transfer(blade, Dest::Carrier(chest), 1), Ok(Some(blade)));
    w.round_trip(&content("items = [{ item = \"sword\" }]"));
    assert_eq!(w.f.streaming.carried_items(chest), [blade]);
    assert_eq!(w.edge(blade), Some(9));
    // Taken back and dropped.
    assert_eq!(w.transfer(blade, Dest::Carrier(1), 1), Ok(Some(blade)));
    assert_eq!(w.transfer(blade, Dest::Drop, 1), Ok(Some(blade)));
    assert_eq!(w.f.streaming.carrier_of(blade), None);
    assert_eq!(w.edge(blade), Some(9));
    assert!(matches!(w.f.streaming.resolve(blade), Resolved::Live(_)));
}

// req: ENG-ENT-012, ENG-ENT-013
#[test]
fn giving_fills_stacks_up_to_the_stack_limit() {
    let mut w = World2::new();
    let made = w.give(1, "arrow", 50).unwrap();
    assert_eq!(made.len(), 1);
    assert_eq!(w.count(made[0]), 50);
    let mut w = World2::new();
    let made = w.give(1, "bolt", 30).unwrap();
    let counts: Vec<u32> = made.iter().map(|id| w.count(*id)).collect();
    assert_eq!(counts, [20, 10]);
}

// req: ENG-ENT-014
#[test]
fn a_moved_stack_merges_into_the_carriers_stack_which_keeps_its_id() {
    let mut w = World2::new();
    let held = w.give(1, "arrow", 10).unwrap()[0];
    // 20 lying in the world, picked up by the chest and moved on to the player.
    let quiver = placed_id("yard", "quiver");
    w.f.world
        .insert(w.live(quiver), crate::items::Stack { count: 20 });
    let chest = placed_id("yard", "chest");
    w.transfer(quiver, Dest::Carrier(chest), 20).unwrap();
    assert_eq!(w.transfer(quiver, Dest::Carrier(1), 20), Ok(None));
    assert_eq!(w.f.streaming.carried_items(1), [held]);
    assert_eq!(w.count(held), 30);
    assert_eq!(w.f.streaming.resolve(quiver), Resolved::Gone);
}

#[test]
fn a_stack_with_a_changed_component_doesnt_merge() {
    let mut w = World2::new();
    w.give(1, "sword", 1).unwrap();
    let blade = placed_id("yard", "blade");
    w.f.world.get_mut::<Edge>(w.live(blade)).unwrap().sharp = 1;
    w.transfer(blade, Dest::Carrier(1), 1).unwrap();
    assert_eq!(w.f.streaming.carried_items(1).len(), 2);
}

// req: ENG-ENT-020
#[test]
fn a_container_item_moves_with_its_contents() {
    let mut w = World2::new();
    let ring = w.give(1, "keyring", 1).unwrap()[0];
    let keys = w.give(ring, "key", 3).unwrap();
    assert_eq!(keys.len(), 3);
    let chest = placed_id("yard", "chest");
    w.transfer(ring, Dest::Carrier(chest), 1).unwrap();
    assert_eq!(w.f.streaming.carried_items(ring), keys);
    // The chest's area unloads and loads.
    w.f.update(1000.0);
    w.f.settle();
    assert_eq!(w.f.streaming.resolve(ring), Resolved::NotLoaded);
    assert_eq!(w.f.streaming.carried_items(ring), keys);
    w.f.update(0.0);
    w.f.settle();
    let r = w.live(ring);
    for k in &keys {
        assert_eq!(w.f.world.parent(w.live(*k)), Some(r));
    }
    // Saved and loaded, then dropped.
    let text = content("items = [{ item = \"sword\" }]");
    w.round_trip(&text);
    assert_eq!(w.f.streaming.carried_items(ring), keys);
    w.transfer(ring, Dest::Drop, 1).unwrap();
    assert_eq!(w.f.streaming.carried_items(ring), keys);
    let r = w.live(ring);
    for k in &keys {
        assert_eq!(w.f.world.parent(w.live(*k)), Some(r));
    }
}

// req: ENG-ENT-025
#[test]
fn destroying_a_carrier_destroys_what_it_carries_down_the_chain() {
    let mut w = World2::new();
    let chest = placed_id("yard", "chest");
    let ring = w.give(chest, "keyring", 1).unwrap()[0];
    let key = w.give(ring, "key", 1).unwrap()[0];
    w.f.streaming.destroy(&mut w.f.world, chest);
    for id in [chest, ring, key] {
        assert_eq!(w.f.streaming.resolve(id), Resolved::Gone, "{id:#x}");
    }
}

// req: ENG-ENT-038
#[test]
fn carried_items_lists_in_ascending_order_of_persistent_id() {
    let run = || {
        let mut w = World2::new();
        w.give(1, "sword", 3).unwrap();
        w.transfer(placed_id("yard", "blade"), Dest::Carrier(1), 1)
            .unwrap();
        w.give(1, "keyring", 1).unwrap();
        let list = w.f.streaming.carried_items(1);
        let mut sorted = list.clone();
        sorted.sort_unstable();
        assert_eq!(list, sorted);
        w.round_trip(&content("items = [{ item = \"sword\" }]"));
        assert_eq!(
            w.f.streaming.carried_items(1),
            list,
            "after a save and load"
        );
        list
    };
    assert_eq!(run(), run());
}

// req: ENG-ENT-041
#[test]
fn a_looted_starting_item_takes_a_fresh_id_and_keeps_its_state() {
    let mut w = World2::new();
    let guard = placed_id("yard", "g");
    let old = derived_id("yard#g/sword");
    w.f.world.get_mut::<Edge>(w.live(old)).unwrap().sharp = 2;
    let new = w.transfer(old, Dest::Carrier(1), 1).unwrap().unwrap();
    assert_ne!(new, old);
    assert_eq!(w.f.streaming.resolve(old), Resolved::Gone);
    assert_eq!(w.edge(new), Some(2));
    // The guard's area reloads: the guard doesn't get the sword back.
    w.f.update(1000.0);
    w.f.settle();
    w.f.update(0.0);
    w.f.settle();
    assert!(w.f.streaming.carried_items(guard).is_empty());
    // With the row removed, the save loads with the sword in the player's inventory.
    w.round_trip(&content("items = []"));
    assert_eq!(w.f.streaming.carried_items(1), [new]);
    assert_eq!(w.edge(new), Some(2));
}

// req: ENG-ENT-046
#[test]
fn a_stored_carriers_inventory_is_read_through_the_carried_index() {
    let mut w = World2::new();
    let chest = placed_id("yard", "chest");
    let given = w.give(chest, "sword", 5).unwrap();
    // 10,000 other stored entities.
    for i in 0..10_000u64 {
        w.f.streaming.store(
            500_000 + i,
            "yard",
            Transform::from_translation(Vec3::new(1.0, 0.0, 0.0)),
        );
    }
    w.f.update(1000.0);
    w.f.settle();
    assert_eq!(w.f.streaming.resolve(chest), Resolved::NotLoaded);
    w.f.streaming.extras.visits.set((0, 0));
    w.f.streaming.states.visits.set((0, 0));
    let list = w.f.streaming.carried_items(chest);
    assert_eq!(list, given);
    let (gets, visits) = w.f.streaming.extras.visits.get();
    assert_eq!(visits, 0, "no visit of the whole stored table");
    assert!(gets <= 2 * 5, "{gets} lookups of stored entries");
    assert_eq!(w.f.streaming.states.visits.get().1, 0);
}

// req: ENG-ENT-047
#[test]
fn dropping_from_a_stored_chest_leaves_the_item_stored_beside_it() {
    let mut w = World2::new();
    let chest = placed_id("yard", "chest");
    let sword = w.give(chest, "sword", 1).unwrap()[0];
    w.f.update(1000.0);
    w.f.settle();
    let live_before = w.f.world.entity_count();
    w.transfer(sword, Dest::Drop, 1).unwrap();
    assert_eq!(w.f.world.entity_count(), live_before, "no entity spawns");
    assert_eq!(w.f.streaming.resolve(sword), Resolved::NotLoaded);
    w.f.update(0.0);
    w.f.settle();
    let s = w.live(sword);
    let at = w.f.world.get::<Transform>(s).unwrap().translation;
    let chest_at =
        w.f.world
            .get::<Transform>(w.live(chest))
            .unwrap()
            .translation;
    assert!(
        (at - chest_at).length() <= DROP_DISTANCE + 1e-4,
        "{at:?} {chest_at:?}"
    );
}

// req: ENG-ENT-024
#[test]
fn a_dropped_item_lands_within_a_meter_of_its_carrier() {
    let mut w = World2::new();
    let ring = w.give(1, "keyring", 1).unwrap()[0];
    let key = w.give(ring, "key", 1).unwrap()[0];
    w.transfer(key, Dest::Drop, 1).unwrap();
    let player = w.f.world.get::<Transform>(w.live(1)).unwrap().translation;
    let k = w.f.world.get::<Transform>(w.live(key)).unwrap().translation;
    assert!(horizontal(k, player) <= 1.0, "{k:?} {player:?}");
    assert!(w.f.world.parent(w.live(key)).is_none());
}

#[test]
fn only_items_move_and_a_container_takes_only_what_it_accepts() {
    let mut w = World2::new();
    let chest = placed_id("yard", "chest");
    let before = capture(&w.f.world, &w.f.streaming, "vale", 0);
    assert!(
        w.transfer(chest, Dest::Carrier(1), 1).is_err(),
        "a chest isn't an item"
    );
    let ring = w.give(1, "keyring", 1).unwrap()[0];
    let after_give = capture(&w.f.world, &w.f.streaming, "vale", 0);
    assert_ne!(before, after_give);
    let blade = placed_id("yard", "blade");
    let e = w.transfer(blade, Dest::Carrier(ring), 1).unwrap_err();
    assert!(e.contains("doesn't accept"), "{e}");
    assert_eq!(capture(&w.f.world, &w.f.streaming, "vale", 0), after_give);
    assert!(w.give(1, "arrow", 0).is_err() && w.give(1, "arrow", -1).is_err());
}
