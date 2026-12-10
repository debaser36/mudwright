use std::rc::Rc;

use mudwright_content::{
    LogicRegistry, Names, RunValue, Scope, Type, compile_effect, parse_effect,
};
use mudwright_core::math::Vec3;
use mudwright_core::serial::Serial;
use mudwright_core::serial_struct;
use mudwright_ecs::{Phase, Schedule, ScheduleBuilder, Transform, World};

use super::*;
use crate::access::{id_of, lend, read_as, write};
use crate::effects::{LogicFns, apply_ui, content_effects, install_effects};
use crate::entity_logic::register_entity_logic;
use crate::ids::{derived_id, placed_id};
use crate::items::Carrier;
use crate::state::capture;
use crate::testkit::*;
use crate::ui_commands::*;

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Hp { pub v: i32 }
}

/// The test logic: the engine's, then `heal(entity)`, which adds 10 to `hp`, and
/// `touch(entity)`, which warns if the entity is absent.
fn logic() -> (LogicRegistry, LogicFns) {
    let mut logic = LogicRegistry::new();
    let mut fns = LogicFns::default();
    register_entity_logic(
        &mut logic,
        &mut fns,
        &["character".to_owned(), "item".to_owned()],
    );
    logic.effect("heal", vec![Type::Entity]);
    fns.effects.push(Rc::new(|args, cx| {
        let Some(id) = args.first().and_then(id_of) else {
            return;
        };
        let v = read_as::<Hp>(cx.world, id, "hp").map_or(0, |h| h.v);
        write(cx, id, "hp", Hp { v: v + 10 }.to_value());
    }));
    logic.effect("touch", vec![Type::Entity]);
    fns.effects.push(Rc::new(|args, cx| {
        let id = args.first().and_then(id_of);
        if !id.is_some_and(|id| crate::access::exists(cx.world, id)) {
            log::warn!("touch: the item is absent");
        }
    }));
    (logic, fns)
}

const KIT: &str = r#"[[slot]]
id = "hand"
name = "Hand"

[[item]]
id = "potion"
name = "Potion"
mesh = "items/potion"
stack_limit = 10
use = { effects = ['touch(item)', 'heal(user)'], consume = 1 }

[[item]]
id = "elixir"
name = "Elixir"
mesh = "items/elixir"
stack_limit = 5
use = { effects = ['heal(user)'], consume = 2 }

[[item]]
id = "charm"
name = "Charm"
mesh = "items/charm"
use = { when = "false", effects = ['heal(user)'] }

[[item]]
id = "pebble"
name = "Pebble"
mesh = "items/pebble"

[[item]]
id = "sword"
name = "Sword"
mesh = "items/sword"
slots = ["hand"]

[[item]]
id = "arrow"
name = "Arrow"
mesh = "items/arrow"
stack_limit = 50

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

[[item]]
id = "kit"
name = "Kit"
mesh = "items/kit"
slots = ["hand"]
use = { effects = ['equip(item, hand)', 'move_items(user, yard#chest, sword, 1)'] }

[[character]]
id = "guard"
name = "Guard"
body = "bodies/guard"
components = { carrier = {}, hp = { v = 0 } }
items = [{ item = "potion", count = 2 }, { item = "sword", equipped = "hand" }]

"#;

fn content() -> String {
    format!(
        "{KIT}{}",
        place(
            "yard",
            0.0,
            "load_distance = 50\n",
            "{ id = \"g\", position = [4, 0, 0], defines = \"guard\" }, { id = \"quiver\", position = [2, 0, 0], defines = \"arrow\" }, { id = \"chest\", position = [6, 0, 0], components = { carrier = {} } }",
            "tex/other",
        )
    )
}

struct W {
    f: Fixture,
    schedule: Schedule,
    logic: LogicRegistry,
    fns: Rc<LogicFns>,
    /// The use events a test system read.
    seen: Rc<std::cell::RefCell<Vec<ItemUsed>>>,
}

impl W {
    fn new() -> Self {
        Self::with_checks(false)
    }

    /// A world, with a transfer check and an equip check that refuse everything if
    /// `refuse`, registered before anything spawns.
    fn with_checks(refuse: bool) -> Self {
        let (logic, fns) = logic();
        let fns = Rc::new(fns);
        let mut b = ScheduleBuilder::new();
        let shared = SharedLogic(fns.clone());
        let mut f = Fixture::new_full(
            &content(),
            |w| {
                w.register_serial::<Hp>("hp");
                install_effects(w, &mut b);
                w.insert_resource(shared);
                if refuse {
                    w.insert_resource(TransferCheck(Box::new(|_, _| Err("too heavy".to_owned()))));
                    w.insert_resource(EquipCheck(Box::new(|_, _, _| Err("too weak".to_owned()))));
                }
            },
            &logic,
        );
        let seen: Rc<std::cell::RefCell<Vec<ItemUsed>>> = Rc::default();
        let into = seen.clone();
        b.add(Phase::Tick, "read_uses", move |world, cx| {
            into.borrow_mut()
                .extend(cx.read_events::<ItemUsed>(world).iter().cloned());
        });
        let schedule = b.build(&mut f.world);
        f.update(0.0);
        f.settle();
        let p = f.streaming.spawn_player(
            &mut f.world,
            1,
            Transform::from_translation(Vec3::new(1.0, 0.0, 0.0)),
        );
        f.world.insert(p, Carrier {});
        f.world.insert(p, Hp { v: 0 });
        f.streaming.set_counter(1000);
        Self {
            f,
            schedule,
            logic,
            fns,
            seen,
        }
    }

    /// Runs one tick's phases with the streaming state lent, so deferred effects apply.
    fn tick(&mut self) {
        let schedule = &mut self.schedule;
        lend(&mut self.f.world, &mut self.f.streaming, |world| {
            for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
                schedule.run_phase(world, phase);
            }
        });
    }

    fn effect(&mut self, text: &str) {
        let mut names = Names::default();
        for c in self.f.all.values() {
            names
                .entries
                .entry(c.entry.kind.clone())
                .or_default()
                .push(c.entry.id.clone());
            for sub in &c.entry.sub_entries {
                names
                    .sub_entries
                    .entry((c.entry.kind.clone(), c.entry.id.clone()))
                    .or_default()
                    .push(sub.id.clone());
            }
        }
        let c = compile_effect(
            &parse_effect(text).unwrap(),
            &self.logic,
            &names,
            &Scope::default(),
        )
        .unwrap_or_else(|e| panic!("{text}: {}", e.message));
        let effects = content_effects("test", &[c], &self.fns);
        lend(&mut self.f.world, &mut self.f.streaming, |world| {
            for e in effects {
                apply_ui(world, e);
            }
        });
    }

    /// Applies a registered effect type with arguments, as content's call would.
    fn call_effect(&mut self, name: &str, args: Vec<RunValue>) {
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

    fn ui<R>(&mut self, f: impl FnOnce(&mut World) -> R) -> R {
        lend(&mut self.f.world, &mut self.f.streaming, f)
    }

    fn mine(&self, item: &str) -> Vec<u64> {
        self.f
            .streaming
            .carried_deep(1)
            .into_iter()
            .filter(|id| self.f.streaming.item_entry(*id).as_deref() == Some(item))
            .collect()
    }

    fn hp(&mut self, id: u64) -> i32 {
        self.ui(|w| read_as::<Hp>(w, id, "hp").map_or(-1, |h| h.v))
    }

    fn state(&self) -> crate::state::WorldState {
        capture(&self.f.world, &self.f.streaming, "vale", 0)
    }
}

// req: ENG-ENT-026, ENG-ENT-050
#[test]
fn a_use_runs_its_effects_then_removes_what_it_consumes() {
    let mut w = W::new();
    w.effect("give_items(player, potion, 3)");
    let stack = w.mine("potion")[0];
    w.ui(|world| use_stack(world, stack)).unwrap();
    w.tick();
    assert_eq!(
        *w.seen.borrow(),
        [ItemUsed {
            user: 1,
            item: stack
        }],
        "one event, naming both"
    );
    assert_eq!(w.hp(1), 10);
    assert_eq!(w.f.streaming.count_of(&w.f.world, stack), 2);
    // The last one: its effect still finds `item`, then the potion is gone.
    w.effect("take_items(player, potion, 1)");
    logs::start();
    w.ui(|world| use_stack(world, stack)).unwrap();
    w.tick();
    assert!(
        logs::at(log::Level::Warn).is_empty(),
        "{:?}",
        logs::at(log::Level::Warn)
    );
    assert_eq!(w.hp(1), 20);
    assert!(w.mine("potion").is_empty());
}

// req: ENG-ENT-027
#[test]
fn a_use_block_names_its_user_and_its_item() {
    let mut w = W::new();
    let guard = placed_id("yard", "g");
    let potion = derived_id("yard#g/potion");
    w.ui(|world| {
        let effects = use_item(world, guard, potion).unwrap();
        apply_ui(
            world,
            crate::effects::Effect::new("t", "t", move |cx| {
                for e in effects {
                    cx.queue(e);
                }
            }),
        );
    });
    w.tick();
    assert_eq!(w.hp(guard), 10, "the NPC");
    assert_eq!(w.hp(1), 0, "not the player");
}

// req: ENG-ENT-049
#[test]
fn an_unavailable_use_changes_nothing() {
    let mut w = W::new();
    w.effect("give_items(player, pebble, 1)");
    w.effect("give_items(player, charm, 1)");
    w.effect("give_items(player, potion, 1)");
    w.effect("give_items(player, elixir, 1)");
    let (pebble, charm) = (w.mine("pebble")[0], w.mine("charm")[0]);
    let elixir = w.mine("elixir")[0];
    let guards_potion = derived_id("yard#g/potion");
    let before = w.state();
    assert!(
        w.ui(|world| use_stack(world, pebble)).is_err(),
        "no use block"
    );
    assert!(
        w.ui(|world| use_stack(world, charm)).is_err(),
        "`when` is false"
    );
    assert!(
        w.ui(|world| use_stack(world, guards_potion)).is_err(),
        "not carried"
    );
    assert!(
        w.ui(|world| use_stack(world, elixir)).is_err(),
        "`consume` above the stack's count"
    );
    w.tick();
    assert_eq!(w.state(), before);
    assert_eq!(w.f.world.queued_events::<ItemUsed>(), 0);
    // Two uses of the last potion queued in one tick run its effects once.
    let potion = w.mine("potion")[0];
    w.ui(|world| {
        apply_ui(
            world,
            crate::effects::Effect::new("t", "t", move |cx| {
                for _ in 0..2 {
                    if let Ok(effects) = use_item(cx.world, 1, potion) {
                        effects.into_iter().for_each(|e| cx.queue(e));
                    }
                }
            }),
        );
    });
    w.tick();
    assert_eq!(w.hp(1), 10);
    assert!(w.mine("potion").is_empty());
}

// req: ENG-ENT-058, ENG-ENT-022
#[test]
fn pickup_moves_part_of_a_stack_unless_the_transfer_check_refuses() {
    let mut w = W::new();
    let quiver = placed_id("yard", "quiver");
    let e = match w.f.streaming.resolve(quiver) {
        crate::stream::Resolved::Live(e) => e,
        other => panic!("{other:?}"),
    };
    w.f.world.insert(e, crate::items::Stack { count: 20 });
    w.ui(|world| pickup(world, quiver, 5)).unwrap();
    let mine = w.mine("arrow");
    assert_eq!(mine.len(), 1);
    assert_eq!(w.f.streaming.count_of(&w.f.world, mine[0]), 5);
    assert_eq!(w.f.streaming.count_of(&w.f.world, quiver), 15);
    assert_eq!(
        w.f.streaming.carrier_of(quiver),
        None,
        "15 still lie in the world"
    );
    // A refusing check: nothing moves, and the screen gets the reason.
    let mut w = W::with_checks(true);
    let before = w.state();
    let reason = w.ui(|world| pickup(world, quiver, 5)).unwrap_err();
    assert_eq!(reason, "too heavy");
    assert_eq!(w.state(), before);
    // Issued by a screen as a queued UI command: the screen receives the reason.
    let command = UiCommand::new("pickup", move |world| pickup(world, quiver, 5));
    w.ui(|world| {
        queue_ui_commands(world, [command.from_screen("inventory")]);
        apply_ui_commands(world);
    });
    assert_eq!(w.state(), before);
    let reason = take_refusal(&w.f.world, "inventory");
    assert_eq!(reason.as_deref(), Some("too heavy"));
}

// req: ENG-ENT-023
#[test]
fn effects_skip_the_transfer_check() {
    let mut w = W::with_checks(true);
    w.effect("give_item(sword)");
    assert_eq!(w.mine("sword").len(), 1);
}

// req: ENG-ENT-031, ENG-ENT-044
#[test]
fn the_equip_check_refuses_ui_commands_only() {
    let mut w = W::with_checks(true);
    // A valid row is equipped at spawn despite the check.
    let guard_sword = derived_id("yard#g/sword");
    assert_eq!(
        w.f.streaming
            .equipped_slot(&w.f.world, guard_sword)
            .as_deref(),
        Some("hand")
    );
    w.effect("give_item(sword)");
    let sword = w.mine("sword")[0];
    let before = w.state();
    let reason = w.ui(|world| equip_stack(world, sword, "hand")).unwrap_err();
    assert_eq!(reason, "too weak");
    assert_eq!(w.state(), before);
    // The `equip` effect equips.
    w.call_effect(
        "equip",
        vec![
            RunValue::Entity(sword),
            RunValue::Entry("slot".to_owned(), "hand".to_owned()),
        ],
    );
    assert_eq!(
        w.f.streaming.equipped_slot(&w.f.world, sword).as_deref(),
        Some("hand")
    );
    // A use block run by a UI command equips and moves despite both checks.
    w.effect("give_item(kit)");
    let kit = w.mine("kit")[0];
    w.ui(|world| use_stack(world, kit)).unwrap();
    w.tick();
    assert_eq!(
        w.f.streaming.equipped_slot(&w.f.world, kit).as_deref(),
        Some("hand")
    );
    assert!(w.mine("sword").is_empty(), "moved to the chest");
    assert_eq!(
        w.f.streaming.carried_items(placed_id("yard", "chest")),
        [sword]
    );
}

// req: ENG-ENT-019
#[test]
fn a_container_refuses_what_it_doesnt_accept_from_a_command_and_an_effect() {
    let mut w = W::new();
    w.effect("give_item(keyring)");
    w.effect("give_item(key)");
    w.effect("give_item(sword)");
    let (ring, key, sword) = (w.mine("keyring")[0], w.mine("key")[0], w.mine("sword")[0]);
    w.ui(|world| move_stack(world, key, ring, 1)).unwrap();
    assert_eq!(w.f.streaming.carried_items(ring), [key]);
    let before = w.state();
    let e = w.ui(|world| move_stack(world, sword, ring, 1)).unwrap_err();
    assert!(e.contains("doesn't accept"), "{e}");
    assert_eq!(w.state(), before);
    logs::start();
    w.call_effect(
        "move_items",
        vec![
            RunValue::Entity(1),
            RunValue::Entity(ring),
            RunValue::Entry("item".to_owned(), "sword".to_owned()),
            RunValue::Int(1),
        ],
    );
    assert_eq!(w.state(), before);
    assert_eq!(logs::at(log::Level::Warn).len(), 1);
}

/// Calls a query by name.
fn query(w: &mut W, name: &str, args: Vec<RunValue>) -> RunValue {
    let index = (0..)
        .find(|i| w.logic.query_sig(*i).is_none_or(|q| q.name == name))
        .unwrap();
    assert!(w.logic.query_sig(index).is_some(), "no query `{name}`");
    let fns = w.fns.clone();
    lend(&mut w.f.world, &mut w.f.streaming, |world| {
        (fns.queries[index])(world, &args)
    })
}

// req: ENG-ENT-037
#[test]
fn every_query_and_effect_works_on_a_live_and_a_stored_carrier() {
    let entry = |kind: &str, id: &str| RunValue::Entry(kind.to_owned(), id.to_owned());
    let sword = || entry("item", "sword");
    for stored in [false, true] {
        let mut w = W::new();
        let chest = placed_id("yard", "chest");
        let c = RunValue::Entity(chest);
        if stored {
            // The player stays; the chest's area unloads.
            w.f.update(1000.0);
            w.f.settle();
            assert_eq!(
                w.f.streaming.resolve(chest),
                crate::stream::Resolved::NotLoaded
            );
        }
        let what = if stored { "stored" } else { "live" };
        assert_eq!(
            query(&mut w, "exists", vec![c.clone()]),
            RunValue::Bool(true),
            "{what}"
        );
        w.call_effect("give_items", vec![c.clone(), sword(), RunValue::Int(3)]);
        assert_eq!(
            query(&mut w, "carried_count", vec![c.clone(), sword()]),
            RunValue::Int(3),
            "{what}"
        );
        assert_eq!(
            query(&mut w, "carries", vec![c.clone(), sword()]),
            RunValue::Bool(true)
        );
        let RunValue::Collection(items) = query(&mut w, "carried_items", vec![c.clone()]) else {
            panic!("{what}")
        };
        assert_eq!(items.len(), 3, "{what}");
        w.call_effect("take_items", vec![c.clone(), sword(), RunValue::Int(1)]);
        assert_eq!(
            query(&mut w, "carried_count", vec![c.clone(), sword()]),
            RunValue::Int(2)
        );
        w.call_effect(
            "move_items",
            vec![c.clone(), RunValue::Entity(1), sword(), RunValue::Int(1)],
        );
        assert_eq!(
            query(&mut w, "has_item", vec![sword()]),
            RunValue::Bool(true),
            "{what}"
        );
        assert_eq!(query(&mut w, "item_count", vec![sword()]), RunValue::Int(1));
        let mine = w.mine("sword")[0];
        w.call_effect("equip", vec![RunValue::Entity(mine), entry("slot", "hand")]);
        assert_eq!(
            query(
                &mut w,
                "slot_filled",
                vec![RunValue::Entity(1), entry("slot", "hand")]
            ),
            RunValue::Bool(true)
        );
        w.call_effect("unequip", vec![RunValue::Entity(mine)]);
        assert_eq!(
            query(
                &mut w,
                "slot_filled",
                vec![RunValue::Entity(1), entry("slot", "hand")]
            ),
            RunValue::Bool(false)
        );
        w.call_effect("give_item", vec![entry("item", "potion")]);
        w.call_effect("take_item", vec![entry("item", "potion")]);
        assert_eq!(
            query(&mut w, "item_count", vec![entry("item", "potion")]),
            RunValue::Int(0)
        );
        w.call_effect("give_item", vec![entry("item", "potion")]);
        let potion = w.mine("potion")[0];
        w.call_effect(
            "use_item",
            vec![RunValue::Entity(1), RunValue::Entity(potion)],
        );
        w.tick();
        assert_eq!(w.hp(1), 10, "{what}");
        // A stack of the chest's dropped beside it; something spawned at the chest.
        let left = w.f.streaming.carried_items(chest)[0];
        w.call_effect("drop_item", vec![RunValue::Entity(left)]);
        assert_eq!(w.f.streaming.carrier_of(left), None, "{what}");
        let before = w.f.streaming.counter();
        w.call_effect("spawn_at", vec![entry("item", "pebble"), c.clone()]);
        assert_eq!(
            w.f.streaming.item_entry(before).as_deref(),
            Some("pebble"),
            "{what}"
        );
    }
}

// req: ENG-ENT-049
#[test]
fn a_consume_past_the_stack_limit_or_a_stack_limit_of_zero_fails_the_cook() {
    use mudwright_content::{KindRegistry, validate};
    let (logic, _) = logic();
    let mut world = World::new();
    crate::stream::register_components(&mut world);
    world.end_startup();
    let mut kinds = KindRegistry::with_engine_kinds();
    crate::place::register_world_kinds(&mut kinds, std::sync::Arc::new(crate::place::NoBounds));
    crate::define::EntityKinds::new(crate::define::ComponentTypes::of(&world)).register(&mut kinds);
    for (extra, why) in [
        ("stack_limit = 2\nuse = { consume = 3 }", "`consume` is 3"),
        ("stack_limit = 0", "stack limit is 0"),
    ] {
        let text = format!(
            "[[item]]\nid = \"tonic\"\nname = \"Tonic\"\nmesh = \"items/tonic\"\n{extra}\n"
        );
        let files = vec![
            (
                "r.toml".to_owned(),
                "[[region]]\nid = \"vale\"\n".to_owned(),
            ),
            ("c.toml".to_owned(), text),
        ];
        let v = validate(&files, &kinds, &logic);
        let e: Vec<String> = v.errors.iter().map(|e| e.to_string()).collect();
        assert_eq!(e.len(), 1, "{extra}: {e:?}");
        assert!(e[0].contains(why) && e[0].contains("line"), "{e:?}");
    }
}
