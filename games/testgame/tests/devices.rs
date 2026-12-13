//! The test game and the player's devices: losing focus in Play releases held input without
//! edges, frees the cursor, and opens the pause menu; gamepads connected in Play walk the
//! character, and each disconnect shows a message; the HUD's prompt follows the device type
//! the player last used. The frames run as the main loop runs them, with the platform events
//! of step 1 as the platform crate reports them, and a world for messages as a world session
//! would hold.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use mudwright::{EventCx, EventHandler, FrameSteps, Runner, SettingTargets, StateId, TickCx};
use mudwright_content::{
    KindRegistry, Layer, LogicRegistry, bindings_kind, collect_bindings, read_root, validate_stack,
};
use mudwright_core::math::Vec2;
use mudwright_ecs::{ScheduleBuilder, World};
use mudwright_platform::{
    ActionId, ActionRegistry, Bindings, ButtonState, DeviceEvent, DeviceId, DeviceType, FaceLabel,
    GamepadAxis, GamepadButton, GamepadInfo, GamepadType, InputMapper, Keycode, MouseButton,
    PlatformEvent, Scancode, Slot,
};
use mudwright_screens::{
    MenuActions, NOTIFICATION_SCREEN, NavRepeat, PAUSE_MENU_SCREEN, Rebinding, ScreenInput,
    Settings, Views, notification_widget,
};
use mudwright_ui::{MemoryClipboard, Viewport};
use mudwright_world::dialogue::register_conversations;
use mudwright_world::{NoBounds, install_notifications, register_components, register_world_kinds};
use testgame::{HUD_SCREEN, PAD_DISCONNECTED, interact_prompt};

const FRAME: Duration = Duration::from_micros(16_667);
/// One second of frames.
const SECOND: usize = 60;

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
    assert!(report.content.errors.is_empty());
    collect_bindings(report.content.entries.values().map(|c| &c.entry), registry)
}

/// The on-foot actions watched.
#[derive(Debug, Clone, Copy)]
struct Actions {
    movement: ActionId,
    aim: ActionId,
    attack: ActionId,
}

/// What one tick saw of them.
#[derive(Debug, Clone, Copy)]
struct Seen {
    movement: Vec2,
    aim: ButtonState,
    attack: ButtonState,
}

struct Steps<'a> {
    events: &'a [PlatformEvent],
    /// The device state read fresh when focus returns.
    held: &'a [DeviceEvent],
    menu: MenuActions,
    actions: Actions,
    ticks: &'a mut Vec<Seen>,
}

impl FrameSteps for Steps<'_> {
    /// Step 1 as the platform crate runs it: device events reach the mapper, focus loss
    /// clears held state and focus gain reads it fresh, and gamepads connect and disconnect.
    fn input(&mut self, mapper: &mut InputMapper) {
        for e in self.events {
            match e {
                PlatformEvent::Device(d) => mapper.handle(d),
                PlatformEvent::FocusLost => mapper.focus_lost(),
                PlatformEvent::FocusGained => mapper.focus_gained(self.held),
                PlatformEvent::GamepadConnected(info) => {
                    mapper.handle(&DeviceEvent::GamepadConnected { pad: info.pad });
                }
                &PlatformEvent::GamepadDisconnected(pad) => {
                    mapper.handle(&DeviceEvent::GamepadDisconnected { pad });
                }
                _ => {}
            }
        }
    }

    fn screens(&mut self, mapper: &mut InputMapper, input: &mut ScreenInput<'_>) {
        for e in self.events {
            if let PlatformEvent::Device(d) = e {
                input.device(d);
            }
            input.field(e, &mut MemoryClipboard::default());
        }
        self.menu
            .route(&mut NavRepeat::default(), FRAME, mapper, input);
    }

    fn tick(&mut self, cx: &mut TickCx<'_>) {
        self.ticks.push(Seen {
            movement: cx.input.axis2(self.actions.movement),
            aim: cx.input.button(self.actions.aim),
            attack: cx.input.button(self.actions.attack),
        });
    }
}

/// The test game in Play, frame by frame.
struct Game {
    runner: Runner,
    settings: Settings<SettingTargets>,
    rebinding: Rebinding,
    world: World,
    on_event: EventHandler,
    menu: MenuActions,
    actions: Actions,
    held: Vec<DeviceEvent>,
    ticks: Vec<Seen>,
}

impl Game {
    fn new() -> Self {
        let mut game = testgame::game();
        let registry = game.registry.clone();
        let mut runner = Runner::new(
            std::mem::take(&mut game.states),
            registry.clone(),
            game.tick,
        );
        let bindings = content_bindings(&registry);
        runner.mapper.set_bindings(bindings.clone()).unwrap();
        runner.set_screens(std::mem::take(&mut game.screens));
        let on_foot = registry.set("on_foot").unwrap();
        let action = |name| registry.action(on_foot, name).unwrap();
        let actions = Actions {
            movement: action("move"),
            aim: action("aim"),
            attack: action("attack"),
        };
        let mut world = World::new();
        register_components(&mut world);
        let mut schedule = ScheduleBuilder::new();
        register_conversations(&mut world, &mut schedule, game.dialogue.clone());
        install_notifications(&mut world);
        world.end_startup();
        let mut g = Self {
            runner,
            settings: std::mem::take(&mut game.settings),
            rebinding: Rebinding::new(registry, bindings, game.rebindable.clone()),
            world,
            on_event: game.on_event.take().unwrap(),
            menu: game.menu,
            actions,
            held: Vec::new(),
            ticks: Vec::new(),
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

    /// One frame: steps 0 to 3, the game's event handler, and step 4.
    fn frame(&mut self, events: &[PlatformEvent]) {
        let mut steps = Steps {
            events,
            held: &self.held,
            menu: self.menu,
            actions: self.actions,
            ticks: &mut self.ticks,
        };
        self.runner.frame(FRAME, &mut steps);
        let mut cx = EventCx {
            state: self.runner.states.current(),
            screens: &mut self.runner.screens,
            world: Some(&self.world),
        };
        mudwright::pass_events(&mut self.on_event, events, &mut cx);
        let views = Views::new(&self.settings)
            .with_rebinding(&self.rebinding)
            .with_world(&self.world);
        self.runner.ui_update(Viewport::new(1920, 1080), views);
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(&[]);
        }
    }

    fn state(&self) -> StateId {
        self.runner.states.current()
    }

    /// The HUD's interact prompt as drawn in the last frame.
    fn prompt(&self) -> String {
        let text = self.runner.ui.text(HUD_SCREEN, interact_prompt());
        text.unwrap().to_owned()
    }

    /// The text of the `n`-th message the notification overlay took, as drawn in the last
    /// frame.
    fn message(&self, n: u64) -> Option<&str> {
        self.runner
            .ui
            .text(NOTIFICATION_SCREEN, notification_widget(n))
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

fn right_mouse(down: bool) -> DeviceEvent {
    DeviceEvent::MouseButton {
        button: MouseButton::Right,
        down,
    }
}

fn device(events: &[DeviceEvent]) -> Vec<PlatformEvent> {
    events.iter().cloned().map(PlatformEvent::Device).collect()
}

fn button(pad: DeviceId, button: GamepadButton, down: bool) -> PlatformEvent {
    PlatformEvent::Device(DeviceEvent::GamepadButton { pad, button, down })
}

fn axis(pad: DeviceId, axis: GamepadAxis, value: f32) -> PlatformEvent {
    PlatformEvent::Device(DeviceEvent::GamepadAxis { pad, axis, value })
}

fn connected(pad: DeviceId) -> PlatformEvent {
    PlatformEvent::GamepadConnected(GamepadInfo {
        pad,
        kind: GamepadType::Xbox,
        name: "Virtual Xbox pad".to_owned(),
        labels: [FaceLabel::A, FaceLabel::B, FaceLabel::X, FaceLabel::Y],
    })
}

const RELEASED: ButtonState = ButtonState {
    down: false,
    presses: 0,
    releases: 0,
    held: 0,
};

// req: ENG-PLAT-006
#[test]
fn losing_focus_in_play_drops_w_and_aim_without_edges_frees_the_cursor_and_pauses() {
    let mut g = Game::new();
    let pad = DeviceId(1);
    g.frame(&[connected(pad)]);
    // Mouse-look, as the game's camera takes it in Play.
    g.runner.mapper.set_captured(true);
    let held = [key(Scancode::W, 'w', true), right_mouse(true)];
    g.frame(&device(&held));
    g.frame(&[]);
    let last = *g.ticks.last().unwrap();
    assert!(last.movement.y > 0.0 && last.aim.down, "{last:?}");
    g.ticks.clear();

    // Switching to another application: the frame's own tick sees neither, with no edge.
    g.frame(&[PlatformEvent::FocusLost]);
    assert!(!g.ticks.is_empty());
    for t in &g.ticks {
        assert_eq!((t.movement, t.aim), (Vec2::ZERO, RELEASED), "{t:?}");
    }
    assert!(!g.runner.mapper.captured(), "the cursor is free");
    assert!(g.runner.screens.is_open(PAUSE_MENU_SCREEN));
    g.frame(&[]);
    assert_eq!(g.state(), StateId::PAUSED);

    // South, confirm on the pause menu's focused resume, drives nothing while unfocused.
    g.frames(3);
    g.frame(&[button(pad, GamepadButton::South, true)]);
    g.frame(&[button(pad, GamepadButton::South, false)]);
    g.frames(3);
    assert!(g.runner.screens.is_open(PAUSE_MENU_SCREEN));
    assert_eq!(g.state(), StateId::PAUSED);

    // Focus returns with W and the right button still held; once focused, south resumes.
    g.held = held.to_vec();
    g.frame(&[PlatformEvent::FocusGained]);
    g.frame(&[button(pad, GamepadButton::South, true)]);
    g.frame(&[button(pad, GamepadButton::South, false)]);
    g.frames(2);
    assert!(!g.runner.screens.is_open(PAUSE_MENU_SCREEN));
    assert_eq!(g.state(), StateId::PLAY);
    g.frames(3);
    let last = *g.ticks.last().unwrap();
    assert!(
        last.movement.y > 0.0 && last.aim.down,
        "held reads held: {last:?}"
    );
    // Releasing them reads released, and no tick had an edge of either.
    g.frame(&device(&[key(Scancode::W, 'w', false), right_mouse(false)]));
    g.frames(2);
    let last = *g.ticks.last().unwrap();
    assert_eq!((last.movement, last.aim), (Vec2::ZERO, RELEASED));
    for t in &g.ticks {
        assert_eq!((t.aim.presses, t.aim.releases), (0, 0), "{t:?}");
    }
}

// req: ENG-PLAT-009
#[test]
fn a_pad_connected_in_play_walks_within_a_second_and_its_disconnect_shows_a_message() {
    let mut g = Game::new();
    for round in 0..10u32 {
        let pad = DeviceId(100 + round);
        g.frame(&[connected(pad)]);
        g.ticks.clear();
        // Pushing its left stick forward walks the character within 1 s.
        g.frame(&[axis(pad, GamepadAxis::LeftY, -1.0)]);
        let mut frames = 1;
        while !g.ticks.iter().any(|t| t.movement != Vec2::ZERO) {
            assert!(frames < SECOND, "round {round}: no movement within 1 s");
            g.frame(&[]);
            frames += 1;
        }
        // Disconnecting it while attack is held: the next tick reads attack released and
        // the stick centered, without a release edge.
        g.frame(&[button(pad, GamepadButton::RightShoulder, true)]);
        assert!(g.ticks.last().unwrap().attack.down);
        g.ticks.clear();
        g.frame(&[PlatformEvent::GamepadDisconnected(pad)]);
        assert!(!g.ticks.is_empty());
        for t in &g.ticks {
            assert_eq!((t.movement, t.attack), (Vec2::ZERO, RELEASED), "{t:?}");
        }
        // The overlay shows the message from the same frame on.
        assert_eq!(
            g.message(u64::from(round)),
            Some(PAD_DISCONNECTED),
            "round {round}"
        );
        // It shows for 4.5 s, so the next round's message has room.
        g.frames(5 * SECOND);
    }
}

// req: ENG-PLAT-014
#[test]
fn the_hud_prompt_follows_the_device_last_used_and_a_stick_in_its_dead_zone_keeps_it() {
    let mut g = Game::new();
    assert_eq!(g.prompt(), "E");
    let pad = DeviceId(7);
    g.frame(&[connected(pad), button(pad, GamepadButton::South, true)]);
    assert_eq!(g.prompt(), "West button");
    g.frame(&[button(pad, GamepadButton::South, false)]);
    assert_eq!(g.prompt(), "West button");
    // A key pressed after the pad's button switches to key glyphs in the same frame.
    g.frame(&device(&[key(Scancode::C, 'c', true)]));
    assert_eq!(g.prompt(), "E");
    g.frame(&device(&[key(Scancode::C, 'c', false)]));

    // The pad lies on a table for 60 s, both sticks drifting at half the dead zone: the
    // left stick's binding's, and the default for the right stick, which no binding tunes.
    let on_foot = g.rebinding.registry().set("on_foot").unwrap();
    let movement = g.rebinding.registry().action(on_foot, "move").unwrap();
    let binding = g.rebinding.bindings().of(movement);
    let left = binding.get(DeviceType::Gamepad, Slot::Primary).unwrap();
    let l = 0.5 * left.dead_zone;
    let r = 0.5 * mudwright_platform::Binding::DEFAULT_DEAD_ZONE;
    for f in 0..60 * SECOND {
        let angle = f as f32 * 0.05;
        let (sin, cos) = angle.sin_cos();
        g.frame(&[
            axis(pad, GamepadAxis::LeftX, l * cos),
            axis(pad, GamepadAxis::LeftY, l * sin),
            axis(pad, GamepadAxis::RightX, r * sin),
            axis(pad, GamepadAxis::RightY, r * cos),
        ]);
        assert_eq!(g.prompt(), "E", "frame {f}");
    }
    assert_eq!(g.runner.mapper.last_used(), DeviceType::KeyboardMouse);
}
