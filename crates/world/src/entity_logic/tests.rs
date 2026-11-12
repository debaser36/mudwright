use std::rc::Rc;

use mudwright_content::{
    LogicRegistry, Names, RunValue, Scope, compile_condition, compile_effect, eval,
    parse_condition, parse_effect,
};
use mudwright_core::math::Vec3;
use mudwright_ecs::{Transform, World};

use super::*;
use crate::access::lend;
use crate::effects::{EffectQueue, WorldEnv, apply_ui, content_effects};
use crate::ids::{derived_id, placed_id};
use crate::items::Carrier;
use crate::state::capture;
use crate::testkit::*;

fn register(w: &mut World) {
    w.insert_resource(EffectQueue::default());
}

fn logic() -> (LogicRegistry, LogicFns) {
    let mut logic = LogicRegistry::new();
    let mut fns = LogicFns::default();
    register_entity_logic(
        &mut logic,
        &mut fns,
        &["character".to_owned(), "item".to_owned()],
    );
    (logic, fns)
}

const KIT: &str = r#"[[slot]]
id = "hand"
name = "Hand"

[[item]]
id = "sword"
name = "Sword"
mesh = "items/sword"
slots = ["hand"]

[[item]]
id = "pebble"
name = "Pebble"
mesh = "items/pebble"

[[item]]
id = "key"
name = "Key"
mesh = "items/key"
tags = ["key"]
slots = ["hand"]

[[item]]
id = "keyring"
name = "Keyring"
mesh = "items/keyring"
accepts = ["key"]

[[character]]
id = "hermit"
name = "Hermit"
body = "bodies/hermit"
unique = true
components = { carrier = {} }
items = [{ item = "pebble" }]

[[condition]]
id = "hut_open"
when = "exists(hut#box)"

[[condition]]
id = "hermit_home"
when = "exists(hermit)"

[[condition]]
id = "urn_here"
when = "exists(grotto#urn)"

[[place]]
id = "grotto"
region = "cave"
entities = [{ id = "urn", position = [0, 0, 0], components = { carrier = {} } }]

"#;

fn content() -> String {
    format!(
        "{KIT}{}{}",
        place(
            "yard",
            0.0,
            "load_distance = 50\n",
            "{ id = \"chest\", position = [6, 0, 0], components = { carrier = {} } }, { id = \"stone\", position = [7, 0, 0] }",
            "tex/other",
        ),
        place(
            "hut",
            600.0,
            "load_distance = 50\nvars = { open = false }\nwhen = \"open\"\n",
            "{ id = \"box\", position = [600, 0, 0], components = { carrier = {} }, items = [{ item = \"key\" }] }, { id = \"h\", position = [601, 0, 0], defines = \"hermit\" }",
            "tex/other",
        )
    )
}

struct W {
    f: Fixture,
    logic: LogicRegistry,
    fns: Rc<LogicFns>,
    names: Names,
}

impl W {
    fn new() -> Self {
        let (logic, fns) = logic();
        let mut f = Fixture::new_full(&content(), register, &logic);
        f.update(0.0);
        f.settle();
        let p = f.streaming.spawn_player(
            &mut f.world,
            1,
            Transform::from_translation(Vec3::new(1.0, 0.0, 0.0)),
        );
        f.world.insert(p, Carrier {});
        f.streaming.set_counter(1000);
        let mut names = Names::default();
        for c in f.all.values() {
            let e = &c.entry;
            names
                .entries
                .entry(e.kind.clone())
                .or_default()
                .push(e.id.clone());
            for sub in &e.sub_entries {
                names
                    .sub_entries
                    .entry((e.kind.clone(), e.id.clone()))
                    .or_default()
                    .push(sub.id.clone());
            }
            if e.fields
                .get("unique")
                .and_then(mudwright_content::Value::as_bool)
                == Some(true)
            {
                names.unique.insert(e.id.clone(), e.kind.clone());
            }
        }
        Self {
            f,
            logic,
            fns: Rc::new(fns),
            names,
        }
    }

    fn query(&mut self, text: &str) -> RunValue {
        let node = parse_condition(text).unwrap();
        let c = compile_condition(&node, &self.logic, &self.names, &Scope::default())
            .unwrap_or_else(|e| panic!("{text}: {}", e.message));
        let fns = self.fns.clone();
        lend(&mut self.f.world, &mut self.f.streaming, |world| {
            eval(&c.tree, &WorldEnv::new(world, &fns))
        })
    }

    /// Calls a query function by name with arguments, as an expression would.
    fn call(&mut self, name: &str, args: Vec<RunValue>) -> RunValue {
        let index = (0..)
            .find(|i| self.logic.query_sig(*i).is_none_or(|q| q.name == name))
            .unwrap();
        assert!(self.logic.query_sig(index).is_some(), "no query `{name}`");
        let fns = self.fns.clone();
        lend(&mut self.f.world, &mut self.f.streaming, |world| {
            (fns.queries[index])(world, &args)
        })
    }

    fn run(&mut self, text: &str) {
        let effect = parse_effect(text).unwrap();
        let c = compile_effect(&effect, &self.logic, &self.names, &Scope::default())
            .unwrap_or_else(|e| panic!("{text}: {}", e.message));
        let effects = content_effects("test", &[c], &self.fns);
        lend(&mut self.f.world, &mut self.f.streaming, |world| {
            for e in effects {
                apply_ui(world, e);
            }
        });
    }

    fn state(&self) -> crate::state::WorldState {
        capture(&self.f.world, &self.f.streaming, "vale", 0)
    }

    fn mine(&self, item: &str) -> Vec<u64> {
        self.f
            .streaming
            .carried_deep(1)
            .into_iter()
            .filter(|id| self.f.streaming.item_entry(*id).as_deref() == Some(item))
            .collect()
    }
}

// req: ENG-ENT-018
#[test]
fn inventory_queries_count_what_container_items_hold() {
    let mut w = W::new();
    w.run("give_item(keyring)");
    let ring = w.f.streaming.carried_items(1)[0];
    w.run("give_items(player, key, 1)");
    let key = w.mine("key")[0];
    let next = w.f.streaming.counter();
    lend(&mut w.f.world, &mut w.f.streaming, |world| {
        with_streaming(world, |world, s| {
            let mut n = next;
            let mut ids = || {
                n += 1;
                n
            };
            s.transfer(
                world,
                &mut ids,
                key,
                crate::inventory::Dest::Carrier(ring),
                1,
            )
            .unwrap();
            s.set_counter(n + 1);
        });
    });
    assert_eq!(w.query("has_item(key)"), RunValue::Bool(true));
    assert_eq!(w.query("item_count(key) == 1"), RunValue::Bool(true));
    let key_entry = RunValue::Entry("item".to_owned(), "key".to_owned());
    assert_eq!(
        w.call("item_count", vec![key_entry.clone()]),
        RunValue::Int(1)
    );
    assert_eq!(
        w.call("carried_items", vec![RunValue::Entity(1)]),
        RunValue::Collection(vec![RunValue::Entity(ring)])
    );
    assert_eq!(w.query("carries(player, key)"), RunValue::Bool(true));
    assert_eq!(
        w.call("carried_count", vec![RunValue::Entity(1), key_entry]),
        RunValue::Int(1)
    );
}

// req: ENG-ENT-053
#[test]
fn a_count_below_one_does_nothing_and_one_effect_makes_at_most_1024_stacks() {
    let mut w = W::new();
    let before = w.state();
    for text in [
        "give_items(player, sword, 0)",
        "give_items(player, sword, -1)",
    ] {
        logs::start();
        w.run(text);
        assert_eq!(w.state(), before, "{text}");
        assert_eq!(logs::at(log::Level::Warn).len(), 1, "{text}");
    }
    logs::start();
    w.run("give_items(player, sword, 1000000)");
    assert_eq!(w.mine("sword").len(), 1024);
    assert_eq!(logs::at(log::Level::Warn).len(), 1);
}

// req: ENG-ENT-054
#[test]
fn take_items_follows_one_fixed_order() {
    let mut w = W::new();
    w.run("give_items(player, keyring, 1)");
    w.run("give_items(player, key, 3)");
    let ring = w.mine("keyring")[0];
    let keys = w.mine("key");
    let (inside, equipped, top) = (keys[0], keys[1], keys[2]);
    let next = w.f.streaming.counter();
    lend(&mut w.f.world, &mut w.f.streaming, |world| {
        with_streaming(world, |world, s| {
            let mut n = next;
            let mut ids = || {
                n += 1;
                n
            };
            s.transfer(
                world,
                &mut ids,
                inside,
                crate::inventory::Dest::Carrier(ring),
                1,
            )
            .unwrap();
            s.equip(world, equipped, "hand").unwrap();
            s.set_counter(n + 1);
        });
    });
    assert_eq!(
        w.f.streaming.stacks_in_order(&w.f.world, 1, "key"),
        [top, equipped, inside]
    );
    for gone in [top, equipped, inside] {
        w.run("take_items(player, key, 1)");
        assert!(!w.mine("key").contains(&gone), "{gone:#x} is taken next");
    }
}

// req: ENG-ENT-052
#[test]
fn a_transfer_of_a_non_item_changes_nothing_and_warns() {
    let mut w = W::new();
    let before = w.state();
    logs::start();
    w.run("drop_item(yard#stone)");
    assert_eq!(w.state(), before);
    let warned = logs::at(log::Level::Warn);
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(warned[0].contains("only items"), "{warned:?}");
}

// req: ENG-ENT-059
#[test]
fn a_placed_entity_in_an_inactive_area_behaves_as_pristine() {
    let mut w = W::new();
    let fns = w.fns.clone();
    // The hut's condition is false, so its area isn't active.
    {
        let f = &mut w.f;
        f.streaming
            .check_conditions(&|c| crate::effects::condition_holds(&f.world, &fns, c));
    }
    assert!(!w.f.streaming.is_active("hut"));
    assert_eq!(w.query("exists(hut#box)"), RunValue::Bool(true));
    w.run("give_items(hut#box, sword, 2)");
    // The condition turns true and the refresh runs: the box loads with the swords.
    let mut vars = crate::effects::WorldVars::default();
    vars.0
        .insert("place.hut.open".to_owned(), RunValue::Bool(true));
    w.f.world.insert_resource(vars);
    w.f.update(600.0);
    {
        let f = &mut w.f;
        f.streaming.refresh(
            &|c| crate::effects::condition_holds(&f.world, &fns, c),
            &mut f.assets,
            &mut f.pool,
            &f.places,
        );
    }
    assert!(w.f.streaming.is_active("hut"));
    w.f.settle();
    let bx = placed_id("hut", "box");
    assert!(matches!(
        w.f.streaming.resolve(bx),
        crate::stream::Resolved::Live(_)
    ));
    let items: Vec<String> =
        w.f.streaming
            .carried_items(bx)
            .into_iter()
            .filter_map(|id| w.f.streaming.item_entry(id))
            .collect();
    assert_eq!(
        items,
        ["sword", "sword", "key"],
        "ascending IDs: spawned before placed"
    );
    // A placed entity in a region that isn't loaded behaves as pristine too.
    assert_eq!(w.query("exists(grotto#urn)"), RunValue::Bool(true));
    w.run("give_items(grotto#urn, pebble, 1)");
    let urn = placed_id("grotto", "urn");
    let urn_items: Vec<String> =
        w.f.streaming
            .carried_items(urn)
            .into_iter()
            .filter_map(|id| w.f.streaming.item_entry(id))
            .collect();
    assert_eq!(urn_items, ["pebble"]);
}

// req: ENG-ENT-008
#[test]
fn a_named_pristine_carrier_far_away_is_read_and_changed_without_reading_its_place() {
    let mut w = W::new();
    let read_before = w.f.bytes_read();
    // The hermit and the box are named by content, and the hut has never loaded.
    assert_eq!(w.f.stage("hut"), None);
    let hermit = placed_id("hut", "h");
    let bx = placed_id("hut", "box");
    assert_eq!(
        w.call("carried_items", vec![RunValue::Entity(hermit)]),
        RunValue::Collection(vec![RunValue::Entity(derived_id("hut#h/pebble"))])
    );
    assert_eq!(
        w.call("carried_items", vec![RunValue::Entity(bx)]),
        RunValue::Collection(vec![RunValue::Entity(derived_id("hut#box/key"))])
    );
    assert_eq!(
        w.query("any(i in carried_items(hermit): true)"),
        RunValue::Bool(true)
    );
    w.run("give_items(hermit, sword, 1)");
    assert_eq!(w.query("carries(hermit, sword)"), RunValue::Bool(true));
    assert_eq!(w.f.pool.pending(), 0, "no read job");
    assert_eq!(w.f.bytes_read(), read_before);
    assert_eq!(w.f.stage("hut"), None);
}

// req: ENG-ENT-039
#[test]
fn an_effect_spawning_a_unique_entry_or_a_row_naming_one_fails_the_cook() {
    let (logic, _) = logic();
    let mut w = W::new();
    let node = parse_effect("spawn_at(hermit, yard#chest)").unwrap();
    let e = compile_effect(&node, &logic, &w.names, &Scope::default()).unwrap_err();
    assert!(e.message.contains("unique entry `hermit`"), "{}", e.message);
    assert!(e.at > 0);
    // A non-unique entry spawns where the entity stands.
    w.run("spawn_at(sword, yard#chest)");
    let spawned: Vec<u64> = (1000..1010)
        .filter(|id| w.f.streaming.item_entry(*id).as_deref() == Some("sword"))
        .collect();
    assert_eq!(spawned.len(), 1);
    // An `items` row naming a unique entry.
    let text = content().replace(
        "items = [{ item = \"pebble\" }]",
        "items = [{ item = \"pebble\" }, { item = \"crown\" }]",
    ) + "[[item]]\nid = \"crown\"\nname = \"Crown\"\nmesh = \"items/crown\"\nunique = true\n";
    let mut kinds = mudwright_content::KindRegistry::with_engine_kinds();
    crate::place::register_world_kinds(&mut kinds, std::sync::Arc::new(crate::place::NoBounds));
    crate::define::EntityKinds::new(crate::define::ComponentTypes::of(&w.f.world))
        .register(&mut kinds);
    let files = vec![
        (
            "r.toml".to_owned(),
            "[[region]]\nid = \"vale\"\n".to_owned(),
        ),
        ("c.toml".to_owned(), text),
    ];
    let v = mudwright_content::validate(&files, &kinds, &logic);
    let errors: Vec<String> = v.errors.iter().map(|e| e.to_string()).collect();
    assert!(
        errors
            .iter()
            .any(|e| e.contains("line") && e.contains("`crown` can't be a starting item")),
        "{errors:?}"
    );
}

// req: ENG-ENT-009
#[test]
fn each_query_gives_its_absent_result_on_a_destroyed_or_unknown_entity() {
    let mut w = W::new();
    let chest = placed_id("yard", "chest");
    w.run("give_items(yard#chest, sword, 1)");
    w.f.streaming.destroy(&mut w.f.world, chest);
    let item = RunValue::Entry("item".to_owned(), "sword".to_owned());
    let slot = RunValue::Entry("slot".to_owned(), "hand".to_owned());
    w.f.streaming
        .set_placed_index(w.f.tables["vale"].placed.keys().copied().collect());
    let unknown = placed_id("yard", "nobody");
    for (id, what) in [(chest, "destroyed"), (unknown, "unknown")] {
        let e = RunValue::Entity(id);
        logs::start();
        assert_eq!(
            w.call("exists", vec![e.clone()]),
            RunValue::Bool(false),
            "{what}"
        );
        assert_eq!(
            w.call("carries", vec![e.clone(), item.clone()]),
            RunValue::Bool(false)
        );
        assert_eq!(
            w.call("carried_count", vec![e.clone(), item.clone()]),
            RunValue::Int(0)
        );
        assert_eq!(
            w.call("carried_items", vec![e.clone()]),
            RunValue::Collection(Vec::new())
        );
        assert_eq!(
            w.call("slot_filled", vec![e, slot.clone()]),
            RunValue::Bool(false)
        );
        if id == unknown {
            assert!(
                logs::at(log::Level::Error)
                    .iter()
                    .any(|m| m.contains("content error") && m.contains(&format!("{unknown:#x}"))),
                "{:?}",
                logs::at(log::Level::Error)
            );
        }
    }
}

impl W {
    /// Applies a registered effect type with arguments, as content's call would.
    fn effect(&mut self, name: &str, args: Vec<RunValue>) {
        let index = (0..)
            .find(|i| self.logic.effect_sig(*i).is_none_or(|e| e.name == name))
            .unwrap();
        assert!(self.logic.effect_sig(index).is_some(), "no effect `{name}`");
        let fns = self.fns.clone();
        lend(&mut self.f.world, &mut self.f.streaming, |world| {
            apply_ui(
                world,
                crate::effects::Effect::new("t", "t", move |cx| (fns.effects[index])(&args, cx)),
            );
        });
    }
}

// req: ENG-ENT-029
#[test]
fn equipping_in_an_unlisted_slot_or_inside_a_container_warns_and_changes_nothing() {
    let mut w = W::new();
    w.run("give_item(keyring)");
    w.run("give_item(pebble)");
    w.run("give_item(key)");
    let (ring, pebble, key) = (w.mine("keyring")[0], w.mine("pebble")[0], w.mine("key")[0]);
    let mut n = w.f.streaming.counter();
    let mut ids = || {
        n += 1;
        n
    };
    w.f.streaming
        .transfer(
            &mut w.f.world,
            &mut ids,
            key,
            crate::inventory::Dest::Carrier(ring),
            1,
        )
        .unwrap();
    w.f.streaming.set_counter(n + 1);
    let hand = RunValue::Entry("slot".to_owned(), "hand".to_owned());
    for (stack, what) in [
        (pebble, "an unlisted slot"),
        (key, "inside a container item"),
    ] {
        let before = w.state();
        logs::start();
        w.effect("equip", vec![RunValue::Entity(stack), hand.clone()]);
        assert_eq!(w.state(), before, "{what}");
        assert_eq!(logs::at(log::Level::Warn).len(), 1, "{what}");
    }
}
