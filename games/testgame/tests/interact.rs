//! The test game's interact key: E interacts on foot and picks the first reply in the
//! dialogue set, F attacks before the tool set's lantern sees it, and a held E crosses the
//! dialogue screen's closing without an edge. The frames run as the main loop runs them, with
//! a world holding a conversation as a world session would.

use std::collections::BTreeSet;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use mudwright::{Runner, StateId, TickCx};
use mudwright_content::{
    KindRegistry, Layer, LogicRegistry, bindings_kind, collect_bindings, read_root, validate,
    validate_stack,
};
use mudwright_core::math::Vec3;
use mudwright_core::serial::EntryRef;
use mudwright_ecs::{ScheduleBuilder, Transform, World};
use mudwright_platform::{
    ActionId, ActionRegistry, Bindings, ButtonState, DeviceEvent, DeviceType, InputMapper, Keycode,
    Scancode, Slot,
};
use mudwright_screens::{
    DIALOGUE_SCREEN, DialogueActions, DialogueWidget, MenuActions, NavRepeat, REBINDING_SCREEN,
    Rebinding, ScreenCx, ScreenDecl, ScreenInput, Views, dialogue_option, follow_conversation,
};
use mudwright_ui::Viewport;
use mudwright_world::dialogue::{
    DialogueTable, register_conversations, register_dialogue_logic, set_dialogues,
    start_conversation, step_conversation_ui,
};
use mudwright_world::effects::SharedLogic;
use mudwright_world::{
    AreaTable, ComponentTypes, EffectQueue, EntityKinds, LogicFns, NoBounds, Streaming,
    apply_ui_commands, queue_ui_commands, register_components, register_entity_logic,
    register_world_kinds,
};

const FRAME: Duration = Duration::from_micros(16_667);
const PLAYER: u64 = 1;

const PEOPLE: &str = r#"
[[region]]
id = "camp"

[[character]]
id = "keeper"
name = "Keeper"
body = "bodies/keeper"
"#;

/// An opening topic with a line and two replies; once it is done, only leave is offered.
const TALK: &str = r#"dialogue camp
topic greet for keeper
  opening
  menu "Greet"
  speaker: Welcome.
  choice "Thanks"
    speaker: Anytime.
  choice "Who are you?"
    speaker: The keeper.
"#;

/// The bindings the test game's data content sets.
fn content_bindings(registry: &ActionRegistry) -> Bindings {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(bindings_kind(Arc::new(registry.clone())));
    register_world_kinds(&mut kinds, Arc::new(NoBounds));
    let layer = Layer {
        mod_id: None,
        files: read_root(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/content"))).unwrap(),
    };
    let report = validate_stack(&[layer], &kinds, &LogicRegistry::new());
    assert!(
        report.content.errors.is_empty(),
        "{:?}",
        report.content.errors
    );
    collect_bindings(report.content.entries.values().map(|c| &c.entry), registry)
}

/// A world with the player and the keeper 1 m from them, who owns [`TALK`]; the keeper's ID.
fn world() -> (World, u64) {
    let mut world = World::new();
    register_components(&mut world);
    let mut schedule = ScheduleBuilder::new();
    register_conversations(&mut world, &mut schedule, testgame::game().dialogue);
    world.end_startup();
    let mut kinds = KindRegistry::with_engine_kinds();
    register_world_kinds(&mut kinds, Arc::new(NoBounds));
    let entity_kinds = EntityKinds::new(ComponentTypes::of(&world));
    entity_kinds.register(&mut kinds);
    let mut logic = LogicRegistry::new();
    let mut fns = LogicFns::default();
    register_dialogue_logic(&mut logic, &mut fns);
    register_entity_logic(&mut logic, &mut fns, &["character".to_owned()]);
    let files = [
        ("people.toml".to_owned(), PEOPLE.to_owned()),
        ("talk.dlg".to_owned(), TALK.to_owned()),
    ];
    let v = validate(&files, &kinds, &logic);
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    let mut s = Streaming::new(AreaTable::default(), BTreeSet::new());
    s.set_definitions(Arc::new(entity_kinds.definitions(v.entries.values())));
    s.spawn_player(&mut world, PLAYER, Transform::default());
    let mut next = 100;
    let mut ids = || {
        next += 1;
        next - 1
    };
    let entry = EntryRef {
        kind: "character".to_owned(),
        id: "keeper".to_owned(),
    };
    let at = Transform::from_translation(Vec3::new(1.0, 0.0, 0.0));
    let (keeper, _) = s.spawn_defined(&mut world, &mut ids, &entry, at).unwrap();
    world.insert_resource(s);
    world.insert_resource(EffectQueue::default());
    world.insert_resource(SharedLogic(Rc::new(fns)));
    set_dialogues(&world, Arc::new(DialogueTable::of(v.entries.values())));
    (world, keeper)
}

const JUMP_SCREEN: &str = "testgame.jump_screen";

/// The test game in Play over a world with the keeper, run frame by frame as the main loop
/// runs it.
struct Game {
    runner: Runner,
    settings: mudwright_screens::Settings<mudwright::SettingTargets>,
    world: World,
    keeper: u64,
    menu: MenuActions,
    dialogue: DialogueActions,
    rebinding: Rebinding,
    registry: ActionRegistry,
    /// The button states every tick saw, by action.
    ticks: Vec<Vec<(ActionId, ButtonState)>>,
    /// Whether the jump screen consumes jump in step 1.
    consume_jump: bool,
    /// The UI commands issued, by frame.
    issued: Vec<Vec<String>>,
}

/// Step 1 and the ticks: the frame's device events, the menu and dialogue actions routed to
/// the screens, and the test game's interaction, which starts a conversation with the keeper
/// on an interact press.
struct Steps<'a> {
    events: &'a [DeviceEvent],
    menu: MenuActions,
    dialogue: DialogueActions,
    world: &'a mut World,
    keeper: u64,
    watched: &'a [ActionId],
    ticks: &'a mut Vec<Vec<(ActionId, ButtonState)>>,
    interact: ActionId,
    jump: Option<ActionId>,
    confirm: bool,
}

impl mudwright::FrameSteps for Steps<'_> {
    fn input(&mut self, mapper: &mut InputMapper) {
        for e in self.events {
            mapper.handle(e);
        }
    }

    fn screens(&mut self, mapper: &mut InputMapper, input: &mut ScreenInput<'_>) {
        for e in self.events {
            input.device(e);
        }
        self.menu
            .route(&mut NavRepeat::default(), FRAME, mapper, input);
        self.dialogue.route(mapper, input);
        if self.confirm {
            input.confirm();
        }
        // The jump screen takes jump's presses and consumes them.
        if let Some(jump) = self.jump {
            mapper.consume(jump);
        }
    }

    fn tick(&mut self, cx: &mut TickCx<'_>) {
        apply_ui_commands(self.world);
        self.ticks.push(
            self.watched
                .iter()
                .map(|&a| (a, cx.input.button(a)))
                .collect(),
        );
        if cx.input.button(self.interact).presses > 0 {
            let mut changes = Vec::new();
            assert!(start_conversation(self.world, self.keeper, &mut |f| {
                changes.push(f);
            }));
            for f in changes {
                f(self.world);
            }
        }
    }
}

fn key(scancode: Scancode, c: char, down: bool) -> DeviceEvent {
    DeviceEvent::Key {
        scancode,
        keycode: Keycode::from_char(c),
        down,
        repeat: false,
    }
}

const E: Scancode = Scancode(8);
const F: Scancode = Scancode(9);
const W: Scancode = Scancode(26);

impl Game {
    fn new() -> Self {
        let mut game = testgame::game();
        let registry = game.registry.clone();
        let bindings = content_bindings(&registry);
        let rebinding = Rebinding::new(registry.clone(), bindings, game.rebindable.clone());
        let mut runner = Runner::new(
            std::mem::take(&mut game.states),
            registry.clone(),
            game.tick,
        );
        runner
            .mapper
            .set_bindings(rebinding.bindings().clone())
            .unwrap();
        let on_foot = registry.set("on_foot").unwrap();
        let mut screens = std::mem::take(&mut game.screens);
        screens.register(
            JUMP_SCREEN,
            ScreenDecl::overlay().sets(vec![on_foot]).passing_input(),
            // A non-pausing screen that declares nothing; step 1 consumes jump for it.
            |_: &mut ScreenCx<'_>, _: &mut mudwright_ui::Screen<'_>| {},
        );
        runner.set_screens(screens);
        let (world, keeper) = world();
        let mut g = Self {
            runner,
            settings: std::mem::take(&mut game.settings),
            world,
            keeper,
            menu: game.menu,
            dialogue: game.dialogue_actions,
            rebinding,
            registry,
            ticks: Vec::new(),
            consume_jump: false,
            issued: Vec::new(),
        };
        for to in [StateId::MAIN_MENU, StateId::LOADING, StateId::PLAY] {
            let (r, _) = mudwright::Request::to(to, "test");
            let r = if to == StateId::LOADING {
                r.with_payload(mudwright::LoadTarget::NewGame)
            } else {
                r
            };
            g.runner.request(r);
            g.frame(&[]);
        }
        g.frame(&[]);
        assert_eq!(g.runner.states.current(), StateId::PLAY);
        g.ticks.clear();
        g
    }

    fn action(&self, set: &str, name: &str) -> ActionId {
        let set = self.registry.set(set).unwrap();
        self.registry.action(set, name).unwrap()
    }

    fn frame(&mut self, events: &[DeviceEvent]) {
        self.frame_with(events, false);
    }

    /// One frame: steps 0 to 3, then step 4 with the conversation followed, the UI
    /// commands applied where no ticks run, and the runtime stepped at its end.
    fn frame_with(&mut self, events: &[DeviceEvent], confirm: bool) {
        let watched = [
            self.action("on_foot", "interact"),
            self.action("on_foot", "jump"),
            self.action("on_foot", "attack"),
            self.action(testgame::TOOLS, "lantern"),
        ];
        let jump = (self.consume_jump && self.runner.screens.is_open(JUMP_SCREEN))
            .then(|| self.action("on_foot", "jump"));
        let mut steps = Steps {
            events,
            menu: self.menu,
            dialogue: self.dialogue,
            world: &mut self.world,
            keeper: self.keeper,
            watched: &watched,
            ticks: &mut self.ticks,
            interact: watched[0],
            jump,
            confirm,
        };
        self.runner.frame(FRAME, &mut steps);
        follow_conversation(&mut self.runner.screens, Some(&self.world));
        let views = Views::new(&self.settings)
            .with_rebinding(&self.rebinding)
            .with_world(&self.world);
        self.runner.ui_update(Viewport::new(1920, 1080), views);
        let commands = self.runner.screens.take_commands();
        self.issued
            .push(commands.iter().map(|c| c.name().to_owned()).collect());
        queue_ui_commands(&mut self.world, commands);
        if !self.runner.states.runs_ticks() {
            apply_ui_commands(&mut self.world);
            step_conversation_ui(&mut self.world);
        }
        let mut changed = false;
        for request in self.runner.screens.take_binding_requests() {
            changed |= self.rebinding.request(request);
        }
        if changed {
            self.runner
                .mapper
                .set_bindings(self.rebinding.bindings().clone())
                .unwrap();
        }
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(&[]);
        }
    }

    fn line(&self) -> Option<&str> {
        self.runner
            .ui
            .text(DIALOGUE_SCREEN, DialogueWidget::Line.id())
    }

    fn options(&self) -> Vec<&str> {
        (0..)
            .map_while(|i| self.runner.ui.text(DIALOGUE_SCREEN, dialogue_option(i)))
            .collect()
    }

    /// The presses and releases of `action` over every tick so far.
    fn edges(&self, action: ActionId) -> (u32, u32) {
        self.ticks
            .iter()
            .flatten()
            .filter(|(a, _)| *a == action)
            .fold((0, 0), |(p, r), (_, s)| (p + s.presses, r + s.releases))
    }
}

// req: ENG-PLAT-020
#[test]
fn e_interacts_while_walking_and_picks_the_first_reply_with_the_dialogue_screen_open() {
    let mut g = Game::new();
    let interact = g.action("on_foot", "interact");
    // Walking with W held, E starts a conversation with the keeper.
    g.frame(&[key(W, 'w', true)]);
    g.frames(2);
    g.frame(&[key(E, 'e', true)]);
    g.frame(&[key(E, 'e', false)]);
    assert_eq!(g.edges(interact), (1, 0));
    g.frames(3);
    assert!(g.runner.screens.is_open(DIALOGUE_SCREEN));
    assert_eq!(g.runner.states.current(), StateId::PAUSED);
    assert_eq!(g.line(), Some("Welcome."));
    g.frame_with(&[], true);
    g.frames(2);
    assert_eq!(g.options(), ["1. Thanks", "2. Who are you?"]);

    // E picks the first reply.
    g.frame(&[key(E, 'e', true)]);
    assert_eq!(g.issued.last().unwrap(), &["pick"]);
    g.frame(&[key(E, 'e', false)]);
    g.frames(2);
    assert_eq!(g.line(), Some("Anytime."));

    // Leaving resumes Play, and no tick received an interact edge from the pick.
    g.frame_with(&[], true);
    g.frames(2);
    assert_eq!(g.options(), ["1. leave"]);
    g.frame(&[key(Scancode(30), '1', true), key(Scancode(30), '1', false)]);
    g.frames(4);
    assert!(!g.runner.screens.is_open(DIALOGUE_SCREEN));
    assert_eq!(g.runner.states.current(), StateId::PLAY);
    let before = g.ticks.len();
    g.frames(5);
    assert!(g.ticks.len() > before, "Play runs ticks again");
    assert_eq!(g.edges(interact), (1, 0));
}

// req: ENG-PLAT-020
#[test]
fn f_attacks_because_play_lists_the_on_foot_set_before_the_tool_set() {
    let mut g = Game::new();
    let (attack, lantern) = (
        g.action("on_foot", "attack"),
        g.action(testgame::TOOLS, "lantern"),
    );
    g.frame(&[key(F, 'f', true)]);
    g.frame(&[key(F, 'f', false)]);
    g.frames(2);
    assert_eq!(g.edges(attack), (1, 1));
    assert_eq!(g.edges(lantern), (0, 0));
}

// req: ENG-PLAT-020
#[test]
fn a_jump_the_non_pausing_screen_consumes_reaches_no_tick_and_one_it_leaves_reaches_one() {
    let mut g = Game::new();
    let jump = g.action("on_foot", "jump");
    g.runner.screens.open(JUMP_SCREEN);
    g.frames(2);
    assert_eq!(g.runner.states.current(), StateId::PLAY);
    let space = |down| key(Scancode::SPACE, ' ', down);

    g.consume_jump = true;
    g.frame(&[space(true), space(false)]);
    g.frames(2);
    assert_eq!(g.edges(jump).0, 0);

    g.consume_jump = false;
    g.frame(&[space(true), space(false)]);
    g.frames(2);
    assert_eq!(g.edges(jump).0, 1);
}

// req: ENG-PLAT-037
#[test]
fn e_held_while_the_dialogue_screen_closes_gives_no_edge_to_either_set() {
    let mut g = Game::new();
    let interact = g.action("on_foot", "interact");
    let choice = g.dialogue.choices[0];
    g.frame(&[key(E, 'e', true)]);
    g.frame(&[key(E, 'e', false)]);
    g.frames(3);
    g.frame_with(&[], true);
    g.frames(2);
    g.frame(&[key(Scancode(31), '2', true), key(Scancode(31), '2', false)]);
    g.frames(2);
    assert_eq!(g.line(), Some("The keeper."));
    g.frame_with(&[], true);
    g.frames(2);
    assert_eq!(g.options(), ["1. leave"]);

    // E, held, picks leave: the screen closes and Play resumes while E stays down.
    g.frame(&[key(E, 'e', true)]);
    g.frames(4);
    assert!(!g.runner.screens.is_open(DIALOGUE_SCREEN));
    assert_eq!(g.runner.states.current(), StateId::PLAY);
    assert_eq!(g.runner.mapper.read(choice).releases, 0);
    let held = g.ticks.len();
    g.frames(3);
    assert!(g.ticks.len() > held);
    assert!(g.ticks.last().unwrap()[0].1.down, "interact reads held");
    // Releasing E gives interact no release edge.
    g.frame(&[key(E, 'e', false)]);
    g.frames(3);
    assert_eq!(
        g.edges(interact),
        (1, 0),
        "only the press that started the conversation, released in Paused"
    );
    assert_eq!(g.runner.mapper.read(choice).releases, 0);
}

// req: ENG-PLAT-021
#[test]
fn rebinding_attack_to_e_in_the_test_game_shows_a_conflict_naming_interact_and_attack() {
    let mut g = Game::new();
    let (attack, interact) = (
        g.action("on_foot", "attack"),
        g.action("on_foot", "interact"),
    );
    let held = |g: &Game, a| {
        g.rebinding
            .bindings()
            .of(a)
            .get(DeviceType::KeyboardMouse, Slot::Primary)
            .map(|b| b.source)
    };
    let e_source = held(&g, interact);
    g.runner.screens.open(REBINDING_SCREEN);
    g.frames(2);
    let slot = mudwright_screens::binding_slot(
        "on_foot",
        "attack",
        DeviceType::KeyboardMouse,
        Slot::Primary,
    );
    assert!(g.runner.ui.set_focus(REBINDING_SCREEN, slot));
    g.frame_with(&[], true);
    g.frame(&[key(E, 'e', true), key(E, 'e', false)]);
    g.frame(&[]);
    let conflict = mudwright_screens::CONFLICT_SCREEN;
    assert_eq!(g.runner.screens.focus_holder(), Some(conflict));
    for action in ["attack", "interact"] {
        let label = mudwright_ui::Key::text(&mudwright_screens::action_key("on_foot", action));
        let id = mudwright_ui::WidgetId::root(conflict)
            .child(mudwright_ui::Key::Name("body"))
            .child(label);
        assert!(g.runner.ui.rect(conflict, id).is_some(), "{action} named");
    }
    assert_ne!(
        held(&g, attack),
        e_source,
        "nothing is bound before the choice"
    );
}
