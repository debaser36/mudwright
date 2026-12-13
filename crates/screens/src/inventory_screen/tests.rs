//! The inventory screen over a world holding the player's stacks, with the streaming state
//! lent, its UI commands applied at the end of each frame as in a state that runs no ticks.

use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

use mudwright_content::{
    KindRegistry, LogicRegistry, Names, Scope, compile_effect, parse_effect, validate,
};
use mudwright_core::serial_struct;
use mudwright_ecs::{Transform, World};
use mudwright_ui::{Ui, Viewport};
use mudwright_world::access::read_as;
use mudwright_world::effects::SharedLogic;
use mudwright_world::entity_logic::with_streaming;
use mudwright_world::state::{WorldState, capture};
use mudwright_world::{
    AreaTable, Carrier, ComponentTypes, EffectQueue, EntityKinds, EquipCheck, ITEM_KIND, LogicFns,
    NoBounds, TransferCheck, apply_ui, apply_ui_commands, content_effects, queue_ui_commands,
    register_components, register_entity_logic, register_world_kinds,
};

use super::*;
use crate::settings::Settings;
use crate::stack::{StateClass, Views};
use crate::texts::tests::{TestTexts, en, unprefixed};

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Weight { pub kg: i32 }
}

const PLAYER: u64 = 1;
const WEAPONS: &str = "text.inventory_weapons";

const CONTENT: &str = r#"
[[region]]
id = "vale"

[[character]]
id = "guard"
name = "Guard"
body = "bodies/guard"

[[slot]]
id = "hand"
name = "Hand"

[[item]]
id = "sword"
name = "Sword"
description = "A plain sword."
mesh = "items/sword"
tags = ["weapon"]
slots = ["hand"]
components = { weight = { kg = 3 } }

[[item]]
id = "axe"
name = "Axe"
mesh = "items/axe"
tags = ["weapon"]
slots = ["hand"]
components = { weight = { kg = 4 } }

[[item]]
id = "bow"
name = "Bow"
mesh = "items/bow"
tags = ["weapon", "ranged"]
slots = ["hand"]
components = { weight = { kg = 2 } }

[[item]]
id = "arrow"
name = "Arrow"
mesh = "items/arrow"
stack_limit = 50
tags = ["ammo"]

[[item]]
id = "bread"
name = "Bread"
mesh = "items/bread"
stack_limit = 10
tags = ["food"]

[[item]]
id = "pebble"
name = "Pebble"
mesh = "items/pebble"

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
id = "tonic"
name = "Tonic"
mesh = "items/tonic"
use = { effects = ['give_item(pebble)'], consume = 1 }

[[item]]
id = "charm"
name = "Charm"
mesh = "items/charm"
use = { when = "false", effects = ['give_item(pebble)'] }
"#;

struct Harness {
    screens: Screens,
    ui: Ui,
    settings: Settings<()>,
    world: World,
    logic: LogicRegistry,
    fns: Rc<LogicFns>,
    texts: TestTexts,
}

impl Harness {
    /// The inventory screen with `setup`, over a world whose player carries nothing yet.
    fn new(setup: InventorySetup) -> Self {
        let mut world = World::new();
        register_components(&mut world);
        world.register_serial::<Weight>("weight");
        world.end_startup();
        let mut kinds = KindRegistry::with_engine_kinds();
        register_world_kinds(&mut kinds, Arc::new(NoBounds));
        let entity_kinds = EntityKinds::new(ComponentTypes::of(&world));
        entity_kinds.register(&mut kinds);
        let mut logic = LogicRegistry::new();
        let mut fns = LogicFns::default();
        register_entity_logic(&mut logic, &mut fns, &[]);
        let files = [("items.toml".to_owned(), CONTENT.to_owned())];
        let v = validate(&files, &kinds, &logic);
        assert!(v.errors.is_empty(), "{:?}", v.errors);
        let mut s = Streaming::new(AreaTable::default(), BTreeSet::new());
        s.set_definitions(Arc::new(entity_kinds.definitions(v.entries.values())));
        s.set_counter(100);
        let p = s.spawn_player(&mut world, PLAYER, Transform::default());
        world.insert(p, Carrier {});
        world.insert_resource(s);
        world.insert_resource(EffectQueue::default());
        let fns = Rc::new(fns);
        world.insert_resource(SharedLogic(fns.clone()));
        let mut screens = Screens::new();
        register_inventory_screen(&mut screens, ScreenDecl::modal().pausing(), setup);
        Self {
            texts: TestTexts::new(),
            screens,
            ui: Ui::new(),
            settings: Settings::new(),
            world,
            logic,
            fns,
        }
    }

    /// Gives `count` of `item` to `carrier`, as the give operation does.
    fn give(&mut self, carrier: u64, item: &str, count: i64) -> u64 {
        let given = with_streaming(&mut self.world, |world, s| {
            let mut next = s.counter();
            let mut ids = || {
                next += 1;
                next - 1
            };
            let given = s.give(world, &mut ids, carrier, item, count);
            s.set_counter(next);
            given
        });
        given.unwrap().unwrap()[0]
    }

    /// Applies an effect as content's would.
    fn effect(&mut self, text: &str) {
        let mut names = Names::default();
        let items = [
            "sword", "axe", "bow", "arrow", "bread", "pebble", "key", "keyring",
        ];
        names.entries.insert(
            ITEM_KIND.to_owned(),
            items.iter().map(|&i| i.to_owned()).collect(),
        );
        let effect = parse_effect(text).unwrap();
        let c = compile_effect(&effect, &self.logic, &names, &Scope::default()).unwrap();
        for e in content_effects("test", &[c], &self.fns) {
            apply_ui(&mut self.world, e);
        }
    }

    /// Step 4 of a frame in Paused, then the UI commands applied, as in a state that runs no
    /// ticks (ENG-LOOP, Pre-tick queue).
    fn frame(&mut self) {
        self.ui.begin_frame(Viewport::new(1920, 1080));
        let views = Views::new(&self.settings)
            .with_texts(&self.texts)
            .with_world(&self.world);
        self.screens.declare(&mut self.ui, views);
        self.ui.end_frame();
        follow_transfer(&mut self.screens, Some(&self.world));
        self.screens.end_update(StateClass::Paused, false);
        let commands = self.screens.take_commands();
        queue_ui_commands(&mut self.world, commands);
        apply_ui_commands(&mut self.world);
    }

    /// Opens the screen: declared in the second frame, taking input from the third.
    fn open(&mut self) {
        self.screens.open(INVENTORY_SCREEN);
        self.frame();
        self.frame();
    }

    fn shown(&self, id: WidgetId) -> bool {
        self.ui.rect(INVENTORY_SCREEN, id).is_some()
    }

    fn text(&self, id: WidgetId) -> Option<&str> {
        self.ui.text(INVENTORY_SCREEN, id)
    }

    /// The stacks among `stacks` that the list shows, from the top down.
    fn listed(&self, stacks: &[u64]) -> Vec<u64> {
        let mut shown: Vec<(f32, u64)> = stacks
            .iter()
            .filter_map(|&id| {
                let rect = self.ui.rect(INVENTORY_SCREEN, inventory_row(id))?;
                Some((rect.min.y, id))
            })
            .collect();
        shown.sort_by(|a, b| a.0.total_cmp(&b.0));
        shown.into_iter().map(|(_, id)| id).collect()
    }

    fn focus(&mut self, id: WidgetId) {
        assert!(
            self.ui.set_focus(INVENTORY_SCREEN, id),
            "{id:?} isn't shown"
        );
    }

    /// Focuses a widget and confirms it, in step 1, then runs a frame.
    fn press(&mut self, id: WidgetId) {
        self.focus(id);
        self.screens.input(&mut self.ui).confirm();
        self.frame();
    }

    fn carried(&self) -> Vec<u64> {
        self.world.resource::<Streaming>().carried_items(PLAYER)
    }

    /// The serialized world state.
    fn state(&mut self) -> WorldState {
        let s = self.world.remove_resource::<Streaming>().unwrap();
        let state = capture(&self.world, &s, "vale", s.counter());
        self.world.insert_resource(s);
        state
    }
}

/// The given stacks, by item: sword, axe, and bow first.
fn stocked(h: &mut Harness) -> Vec<u64> {
    let mut stacks: Vec<u64> = ["sword", "axe", "bow"]
        .into_iter()
        .map(|item| h.give(PLAYER, item, 1))
        .collect();
    stacks.push(h.give(PLAYER, "arrow", 20));
    stacks.push(h.give(PLAYER, "bread", 3));
    stacks.push(h.give(PLAYER, "pebble", 1));
    stacks.push(h.give(PLAYER, "keyring", 1));
    stacks
}

// req: ENG-UI-037
#[test]
fn a_weapons_tab_shows_the_3_weapons_and_the_all_tab_all_7_stacks() {
    let tab = InventoryTab {
        name: WEAPONS.to_owned(),
        tags: vec!["weapon".to_owned()],
    };
    let mut h = Harness::new(InventorySetup {
        tabs: vec![tab],
        ..InventorySetup::default()
    });
    let stacks = stocked(&mut h);
    let keyring = stacks[6];
    let key = h.give(keyring, "key", 1);
    h.open();
    assert!(h.shown(inventory_tab(ALL_TAB)) && h.shown(inventory_tab(WEAPONS)));
    // The all tab shows every stack the player carries directly, sorted by name.
    let mut all = stacks.clone();
    all.push(key);
    let [sword, axe, bow, arrow, bread, pebble, keyring] = stacks[..] else {
        unreachable!()
    };
    let by_name = [arrow, axe, bow, bread, keyring, pebble, sword];
    assert_eq!(h.listed(&all), by_name);
    assert_eq!(h.text(inventory_row(sword)), Some("item.sword.name"));
    assert_eq!(h.text(inventory_count(arrow)), Some("20"));
    assert!(
        !h.shown(inventory_count(sword)),
        "a single item shows no count"
    );

    h.press(inventory_tab(WEAPONS));
    assert_eq!(h.listed(&all), [axe, bow, sword]);
    h.press(inventory_tab(ALL_TAB));
    assert_eq!(h.listed(&all).len(), 7);
}

#[test]
fn a_container_item_opens_as_a_nested_list_that_back_leaves() {
    let mut h = Harness::new(InventorySetup::default());
    let stacks = stocked(&mut h);
    let keyring = stacks[6];
    let key = h.give(keyring, "key", 1);
    h.open();
    h.press(inventory_row(keyring));
    h.frame();
    assert_eq!(h.listed(&[key, keyring]), [key]);
    assert!(h.shown(InventoryWidget::Up.id()));
    // A key in a container item can't be equipped, only dropped.
    h.focus(inventory_row(key));
    h.frame();
    assert!(!h.shown(InventoryWidget::Equip.id()));
    assert!(h.shown(InventoryWidget::Drop.id()));
    // Back leaves the container, and then closes the screen.
    h.screens.input(&mut h.ui).back();
    h.frame();
    h.frame();
    assert_eq!(h.listed(&[key, keyring]), [keyring]);
    assert!(h.screens.is_open(INVENTORY_SCREEN));
    h.screens.input(&mut h.ui).back();
    h.frame();
    assert!(!h.screens.is_open(INVENTORY_SCREEN));
}

// req: ENG-UI-038
#[test]
fn a_drop_the_transfer_check_refuses_shows_its_reason_and_changes_no_world_state() {
    let mut h = Harness::new(InventorySetup::default());
    let refuse = |_: &World, _: &_| Err("Too heavy to drop here".to_owned());
    h.world.insert_resource(TransferCheck(Box::new(refuse)));
    let sword = h.give(PLAYER, "sword", 1);
    h.open();
    let before = h.state();
    h.focus(inventory_row(sword));
    h.frame();
    assert!(!h.shown(InventoryWidget::Reason.id()));
    h.press(InventoryWidget::Drop.id());
    // The command was applied at the end of that frame; the next one shows the reason.
    h.frame();
    let reason = h.text(InventoryWidget::Reason.id());
    assert_eq!(reason, Some("Too heavy to drop here"));
    assert_eq!(h.carried(), [sword]);
    assert_eq!(h.state(), before);
    // It stays until the next action.
    h.frame();
    assert!(h.shown(InventoryWidget::Reason.id()));
}

// req: ENG-UI-038
#[test]
fn an_equip_the_equip_check_refuses_shows_its_reason_and_leaves_the_item_unequipped() {
    let mut h = Harness::new(InventorySetup::default());
    let refuse = |_: &World, _: u64, _: &str| Err("Too weak to wield it".to_owned());
    h.world.insert_resource(EquipCheck(Box::new(refuse)));
    let axe = h.give(PLAYER, "axe", 1);
    h.open();
    let before = h.state();
    h.press(InventoryWidget::Equip.id());
    h.frame();
    let reason = h.text(InventoryWidget::Reason.id());
    assert_eq!(reason, Some("Too weak to wield it"));
    assert!(!h.shown(inventory_mark(axe)));
    assert_eq!(h.state(), before);
}

// req: ENG-UI-039
#[test]
fn a_games_weight_column_and_detail_line_show_what_their_functions_return() {
    let weight: ItemText = Box::new(|world, id, _| {
        read_as::<Weight>(world, id, "weight").map_or("-".to_owned(), |w| format!("{} kg", w.kg))
    });
    let entry: ItemText = Box::new(|world, id, _| {
        let s = world.resource::<Streaming>();
        format!("from {}", s.item_entry(id).unwrap_or_default())
    });
    let mut h = Harness::new(InventorySetup {
        columns: vec![InventoryColumn {
            heading: "text.inventory_weight".to_owned(),
            text: weight,
        }],
        details: vec![entry],
        ..InventorySetup::default()
    });
    let stacks = stocked(&mut h);
    h.open();
    let shown: Vec<Option<&str>> = stacks
        .iter()
        .map(|&id| h.text(inventory_cell(id, 0)))
        .collect();
    let expected = ["3 kg", "4 kg", "2 kg", "-", "-", "-", "-"];
    assert_eq!(shown, expected.map(Some));
    // The details panel shows the focused stack's line: the first row's at first.
    assert_eq!(h.text(inventory_line(0)), Some("from arrow"));
    h.focus(inventory_row(stacks[0]));
    h.frame();
    assert_eq!(h.text(InventoryWidget::Title.id()), Some("item.sword.name"));
    let description = h.text(InventoryWidget::Description.id());
    assert_eq!(description, Some("item.sword.description"));
    assert_eq!(h.text(inventory_line(0)), Some("from sword"));
}

// req: ENG-UI-005
#[test]
fn focus_on_the_fifth_row_stays_on_its_stack_when_an_effect_adds_one_sorted_above_it() {
    let mut h = Harness::new(InventorySetup::default());
    let mut stacks: Vec<u64> = ["arrow", "axe", "bow", "bread", "pebble", "sword"]
        .into_iter()
        .map(|item| h.give(PLAYER, item, 1))
        .collect();
    h.open();
    let pebble = stacks[4];
    assert_eq!(h.listed(&stacks)[4], pebble);
    h.focus(inventory_row(pebble));
    h.frame();
    // The keyring sorts between the bread and the pebble.
    h.effect("give_item(keyring)");
    h.frame();
    stacks.extend(h.carried());
    stacks.sort_unstable();
    stacks.dedup();
    let listed = h.listed(&stacks);
    assert_eq!(listed.len(), 7);
    assert_eq!(listed[5], pebble, "the sixth row");
    let focused = h.ui.focused(INVENTORY_SCREEN);
    assert_eq!(focused, Some(inventory_row(pebble)));
}

// req: ENG-ARCH-022
#[test]
fn equipping_one_item_in_the_paused_inventory_changes_only_that_item() {
    let mut h = Harness::new(InventorySetup::default());
    let stacks = stocked(&mut h);
    let bow = stacks[2];
    h.open();
    h.focus(inventory_row(bow));
    h.frame();
    let before = h.state();
    h.press(InventoryWidget::Equip.id());
    h.frame();
    assert!(h.shown(inventory_mark(bow)));
    assert_eq!(
        h.text(InventoryWidget::Equip.id()),
        Some(en("text.inventory_unequip"))
    );
    let after = h.state();
    let records = |s: &WorldState| -> Vec<_> { s.sections.values().flatten().cloned().collect() };
    let (old, new) = (records(&before), records(&after));
    assert_eq!(old.len(), new.len());
    let changed: Vec<u64> = new
        .iter()
        .filter(|r| !old.contains(r))
        .map(|r| r.id)
        .collect();
    assert_eq!(changed, [bow]);
    // Everything else in the state is as it was.
    let (mut before, mut after) = (before, after);
    before.sections.clear();
    after.sections.clear();
    assert_eq!(before, after);
}

#[test]
fn an_unavailable_use_is_disabled_an_available_one_runs_and_no_use_block_offers_none() {
    let mut h = Harness::new(InventorySetup::default());
    let sword = h.give(PLAYER, "sword", 1);
    let charm = h.give(PLAYER, "charm", 1);
    let tonic = h.give(PLAYER, "tonic", 1);
    h.open();
    h.focus(inventory_row(sword));
    h.frame();
    assert!(!h.shown(InventoryWidget::Use.id()));
    assert!(h.shown(InventoryWidget::Equip.id()) && h.shown(InventoryWidget::Drop.id()));
    // The charm's use is unavailable: shown, but confirming it issues no command.
    h.focus(inventory_row(charm));
    h.frame();
    h.press(InventoryWidget::Use.id());
    h.frame();
    assert_eq!(h.carried(), [sword, charm, tonic]);
    assert!(!h.shown(InventoryWidget::Reason.id()));
    let queued = |h: &Harness| h.world.resource::<EffectQueue>().deferred_len();
    assert_eq!(queued(&h), 0);
    // The tonic's is available: its effect and the removal of what it consumes wait for the
    // next tick (ENG-ENT, Item use).
    h.focus(inventory_row(tonic));
    h.frame();
    h.press(InventoryWidget::Use.id());
    assert_eq!(queued(&h), 2);
    assert!(!h.shown(InventoryWidget::Reason.id()));
}

// req: ENG-UI-004
#[test]
fn an_item_added_in_a_tick_shows_in_the_list_in_the_same_frame() {
    let mut h = Harness::new(InventorySetup::default());
    // Open in Play without pausing.
    register_inventory_screen(
        &mut h.screens,
        ScreenDecl::modal(),
        InventorySetup::default(),
    );
    let sword = h.give(PLAYER, "sword", 1);
    h.screens.open(INVENTORY_SCREEN);
    let play_frame = |h: &mut Harness, tick: &dyn Fn(&mut Harness)| {
        // Step 3: the frame's tick; step 4: the screens declare over the world it left.
        tick(h);
        h.ui.begin_frame(Viewport::new(1920, 1080));
        let views = Views::new(&h.settings)
            .with_texts(&h.texts)
            .with_world(&h.world);
        h.screens.declare(&mut h.ui, views);
        h.ui.end_frame();
        let changes = h.screens.end_update(StateClass::Play, false);
        assert_eq!(changes.pause, None, "the inventory doesn't pause");
    };
    play_frame(&mut h, &|_| {});
    play_frame(&mut h, &|_| {});
    assert_eq!(h.listed(&[sword]), [sword]);
    play_frame(&mut h, &|h| h.effect("give_item(bow)"));
    let carried = h.carried();
    assert_eq!(carried.len(), 2);
    let bow = carried[1];
    assert_eq!(
        h.listed(&carried),
        [bow, sword],
        "the bow in the same frame"
    );
    assert_eq!(h.text(inventory_row(bow)), Some("item.bow.name"));
}

mod transfer;

// req: ENG-LOC-001
#[test]
fn in_a_language_that_prefixes_every_message_the_inventory_shows_only_messages() {
    let tab = InventoryTab {
        name: WEAPONS.to_owned(),
        tags: vec!["weapon".to_owned()],
    };
    let weight: ItemText = Box::new(|world, id, t| {
        let kg = read_as::<Weight>(world, id, "weight").map_or(0, |w| w.kg);
        t.content_with("text.kg", &[("kg", Arg::Number(Number::Int(kg.into())))])
    });
    let mut h = Harness::new(InventorySetup {
        tabs: vec![tab],
        columns: vec![InventoryColumn {
            heading: "text.inventory_weight".to_owned(),
            text: weight,
        }],
        ..InventorySetup::default()
    });
    let mut content = vec![
        (WEAPONS.to_owned(), "Weapons".to_owned()),
        ("text.inventory_weight".to_owned(), "Weight".to_owned()),
        ("text.kg".to_owned(), "{kg} kg".to_owned()),
        ("text.too_heavy".to_owned(), "Too heavy".to_owned()),
        (
            "item.sword.description".to_owned(),
            "A plain sword.".to_owned(),
        ),
    ];
    for item in [
        "sword", "axe", "bow", "arrow", "bread", "pebble", "key", "keyring",
    ] {
        content.push((item_name_key(item), item.to_owned()));
    }
    let content: Vec<(&str, &str)> = content.iter().map(|(k, t)| (&**k, &**t)).collect();
    h.texts = TestTexts::prefixed(&content);
    let refuse = |_: &World, _: &_| Err("text.too_heavy".to_owned());
    h.world.insert_resource(TransferCheck(Box::new(refuse)));
    let stacks = stocked(&mut h);
    h.open();
    let sword = stacks[0];
    h.focus(inventory_row(sword));
    h.frame();
    h.press(InventoryWidget::Drop.id());
    h.frame();
    assert!(h.shown(InventoryWidget::Reason.id()));
    assert!(h.shown(InventoryWidget::Description.id()));
    assert!(h.shown(inventory_count(stacks[3])), "the arrows' count");
    assert_eq!(unprefixed(&h.ui, INVENTORY_SCREEN, &[]), [""; 0]);
}
