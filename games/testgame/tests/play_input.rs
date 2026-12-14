//! Input during a play test: the test game's on-foot keys move its character while the game
//! holds input, and type into a focused panel field while the panels hold it, never both.
//! The frames run as the main loop runs them, with the platform's text stream following the
//! runner's text input.
#![cfg(feature = "editor")]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use mudwright::{FrameSteps, InputHolder, Request, Runner, StateId, TickCx};
use mudwright_content::{
    KindRegistry, Layer, LogicRegistry, bindings_kind, collect_bindings, read_root, validate_stack,
};
use mudwright_core::math::Vec3;
use mudwright_ecs::{Entity, Phase, Schedule, ScheduleBuilder, Transform, World};
use mudwright_physics::{
    BodyDesc, BodyKind, Layer as BodyLayer, Layers, Owner, PhysicsWorld, Pose, Shape,
};
use mudwright_platform::{
    ActionRegistry, Bindings, DeviceEvent, InputMapper, Keycode, PlatformEvent, Scancode,
};
use mudwright_screens::{ScreenInput, Views};
use mudwright_ui::Viewport;
use mudwright_world::{
    NoBounds, Persistent, Player, TickInput, register_components, register_physics,
    register_player_movement, register_world_kinds,
};

const FRAME: Duration = Duration::from_micros(16_667);
const TICK: f32 = 1.0 / 60.0;

/// The bindings the test game's data content sets, with the engine's play-test keys.
fn bindings(registry: &ActionRegistry, game: &mudwright::Game) -> Bindings {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(bindings_kind(Arc::new(registry.clone())));
    register_world_kinds(&mut kinds, Arc::new(NoBounds));
    let layer = Layer {
        mod_id: None,
        files: read_root(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/content"))).unwrap(),
    };
    let report = validate_stack(&[layer], &kinds, &LogicRegistry::new());
    assert!(report.content.errors.is_empty());
    let mut b = collect_bindings(report.content.entries.values().map(|c| &c.entry), registry);
    game.play_test_actions.bind_defaults(&mut b);
    b
}

/// The test game's character on a floor whose top is at height 0.
fn character(registry: &ActionRegistry) -> (World, Schedule, Entity) {
    let mut physics = PhysicsWorld::new(Layers::new(), TICK);
    physics
        .add_body(BodyDesc::new(
            BodyKind::Static,
            Pose::at(Vec3::new(0.0, -0.1, 0.0)),
            Shape::Box {
                half_extents: Vec3::new(50.0, 0.1, 50.0),
            },
            BodyLayer::WORLD,
            Owner::Terrain,
        ))
        .unwrap();
    let mut world = World::new();
    let mut b = ScheduleBuilder::new();
    register_components(&mut world);
    register_player_movement(&mut b, testgame::player_actions(registry).unwrap());
    register_physics(&mut world, &mut b, physics);
    world.end_startup();
    let schedule = b.build(&mut world);
    let player = world.spawn();
    world.insert(player, Persistent(1));
    world.insert(
        player,
        Transform::from_translation(Vec3::new(0.0, 0.01, 0.0)),
    );
    world.insert(player, Player);
    (world, schedule, player)
}

/// A panel with a focused text field, which records every event it receives.
#[derive(Default)]
struct Panel {
    field: String,
    events: usize,
}

struct Steps<'a> {
    events: &'a [PlatformEvent],
    world: &'a mut World,
    schedule: &'a mut Schedule,
    panel: &'a mut Panel,
    screen_events: &'a mut usize,
}

impl FrameSteps for Steps<'_> {
    fn input(&mut self, mapper: &mut InputMapper) {
        for e in self.events {
            if let PlatformEvent::Device(d) = e {
                mapper.handle(d);
            }
        }
    }

    fn screens(&mut self, _: &mut InputMapper, input: &mut ScreenInput<'_>) {
        for e in self.events {
            if let PlatformEvent::Device(d) = e {
                input.device(d);
            }
            *self.screen_events += 1;
        }
    }

    fn panels(&mut self, _: &mut InputMapper) {
        for e in self.events {
            self.panel.events += 1;
            if let PlatformEvent::Text(t) = e {
                self.panel.field.push_str(t);
            }
        }
    }

    fn tick(&mut self, cx: &mut TickCx<'_>) {
        self.world.insert_resource(TickInput(cx.input.clone()));
        for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
            self.schedule.run_phase(self.world, phase);
        }
    }
}

/// The test game in a play test, frame by frame.
struct Test {
    runner: Runner,
    world: World,
    schedule: Schedule,
    player: Entity,
    panel: Panel,
    screen_events: usize,
    settings: mudwright_screens::Settings<mudwright::SettingTargets>,
}

impl Test {
    fn new() -> Self {
        let mut game = testgame::game();
        let registry = game.registry.clone();
        let mut runner = Runner::new(
            std::mem::take(&mut game.states),
            registry.clone(),
            game.tick,
        );
        runner
            .mapper
            .set_bindings(bindings(&registry, &game))
            .unwrap();
        runner.set_screens(std::mem::take(&mut game.screens));
        runner.set_play_test_actions(game.play_test_actions);
        let (world, schedule, player) = character(&registry);
        let settings = std::mem::take(&mut game.settings);
        let mut t = Self {
            runner,
            world,
            schedule,
            player,
            panel: Panel::default(),
            screen_events: 0,
            settings,
        };
        t.runner.request(Request::to(StateId::EDIT, "test").0);
        t.frame(&[]);
        t.runner.request(Request::to(StateId::PLAY, "editor").0);
        t.frame(&[]);
        t.frame(&[]);
        assert!(t.runner.states.play_test());
        assert_eq!(t.runner.states.current(), StateId::PLAY);
        t
    }

    fn frame(&mut self, events: &[PlatformEvent]) {
        let mut steps = Steps {
            events,
            world: &mut self.world,
            schedule: &mut self.schedule,
            panel: &mut self.panel,
            screen_events: &mut self.screen_events,
        };
        self.runner.frame(FRAME, &mut steps);
        self.runner
            .ui_update(Viewport::new(1920, 1080), Views::new(&self.settings));
    }

    /// A key press or release as the platform reports it: with its composed text while text
    /// input is on.
    fn key(&mut self, scancode: Scancode, c: char, down: bool) {
        let mut events = vec![PlatformEvent::Device(DeviceEvent::Key {
            scancode,
            keycode: Keycode::from_char(c),
            down,
            repeat: false,
        })];
        if down && self.runner.mapper.text_input() && c.is_alphanumeric() {
            events.push(PlatformEvent::Text(c.to_string()));
        }
        self.frame(&events);
    }

    /// Presses and releases a function key.
    fn tap(&mut self, scancode: Scancode) {
        for down in [true, false] {
            let event = PlatformEvent::Device(DeviceEvent::Key {
                scancode,
                keycode: Keycode(0x4000_0000 | u32::from(scancode.0)),
                down,
                repeat: false,
            });
            self.frame(std::slice::from_ref(&event));
        }
    }

    fn position(&self) -> Vec3 {
        self.world
            .get::<Transform>(self.player)
            .unwrap()
            .translation
    }

    /// How far holding W for half a second, then releasing it, moves the character.
    fn hold_w(&mut self) -> Vec3 {
        let start = self.position();
        self.key(Scancode::W, 'w', true);
        for _ in 0..30 {
            self.frame(&[]);
        }
        self.key(Scancode::W, 'w', false);
        self.position() - start
    }
}

// req: ENG-EDIT-017
#[test]
fn a_movement_key_types_into_the_panels_field_or_moves_the_player_never_both() {
    let mut t = Test::new();
    assert_eq!(t.runner.input_holder(), InputHolder::Game);
    // The panels take input, and their field has focus.
    t.tap(Scancode::F1);
    assert_eq!(t.runner.input_holder(), InputHolder::Panels);
    t.runner.set_panel_field_focused(true);
    t.frame(&[]);
    assert!(t.runner.mapper.text_input());
    let (screens_before, panel_before) = (t.screen_events, t.panel.events);
    let moved = t.hold_w();
    assert!(moved.length() < 1.0e-3, "W moved the character by {moved}");
    assert_eq!(t.panel.field, "w");
    assert!(t.panel.events > panel_before);
    assert_eq!(
        t.screen_events, screens_before,
        "the game's screens got input"
    );

    // After the toggle, the same key moves the player, and the panels receive nothing.
    t.tap(Scancode::F1);
    assert_eq!(t.runner.input_holder(), InputHolder::Game);
    assert!(!t.runner.mapper.text_input());
    let panel_before = t.panel.events;
    let moved = t.hold_w();
    // Forward is −z, the way the default camera looks.
    assert!(moved.z < -0.5, "W moved the character by {moved}");
    assert_eq!(t.panel.events, panel_before);
    assert_eq!(t.panel.field, "w");
}

// req: ENG-EDIT-017
#[test]
fn the_panels_release_the_mouse_and_hiding_them_gives_the_game_input() {
    let mut t = Test::new();
    t.runner.mapper.set_captured(true);
    t.tap(Scancode::F1);
    assert!(!t.runner.mapper.captured());
    assert_eq!(t.runner.take_capture_change(), Some(false));
    // Hiding the panels hands mouse and keyboard back to the game, with its capture.
    t.tap(Scancode::F11);
    assert!(t.runner.panels_hidden());
    assert_eq!(t.runner.input_holder(), InputHolder::Game);
    assert!(t.runner.mapper.captured());
    // Toggling to the panels shows them again.
    t.tap(Scancode::F1);
    assert!(!t.runner.panels_hidden());
    assert_eq!(t.runner.input_holder(), InputHolder::Panels);
}

// req: ENG-EDIT-016
#[test]
fn the_stop_key_ends_the_play_test_from_the_panels_and_the_next_one_starts_with_the_game() {
    let mut t = Test::new();
    t.tap(Scancode::F1);
    t.tap(Scancode::F12);
    t.frame(&[]);
    assert_eq!(t.runner.states.current(), StateId::EDIT);
    assert!(!t.runner.states.play_test());
    assert_eq!(t.runner.input_holder(), InputHolder::Game);
    // Outside a play test, the keys do nothing.
    t.tap(Scancode::F1);
    assert_eq!(t.runner.input_holder(), InputHolder::Game);
    t.runner.request(Request::to(StateId::PLAY, "editor").0);
    t.frame(&[]);
    assert!(t.runner.states.play_test());
    assert_eq!(t.runner.input_holder(), InputHolder::Game);
}
