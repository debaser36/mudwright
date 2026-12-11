//! The test game's notes screen: a text field on a screen that doesn't pause, over Play with
//! the on-foot set enabled. Typed text, editing keys, and clipboard shortcuts reach the field
//! and drive no action, OS key repeats repeat the field's edits and never reach a tick, and
//! Escape still closes the screen. The frames run as the main loop runs them.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use mudwright::{Runner, StateId, TickCx};
use mudwright_content::{
    KindRegistry, Layer, LogicRegistry, bindings_kind, collect_bindings, read_root, validate_stack,
};
use mudwright_platform::{
    ActionId, ActionRegistry, ActionValue, Bindings, ButtonState, DeviceEvent, InputMapper,
    Keycode, PlatformEvent, Scancode,
};
use mudwright_screens::{MenuActions, NavRepeat, ScreenInput, Views};
use mudwright_ui::{Clipboard, MemoryClipboard, Viewport};
use mudwright_world::{NoBounds, register_world_kinds};
use testgame::{NOTE_DEFAULT, NOTES_SCREEN, note_field};

const FRAME: Duration = Duration::from_micros(16_667);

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

/// What one tick saw of the watched on-foot actions.
#[derive(Debug, Clone, Copy)]
struct Seen {
    interact: ButtonState,
    jump: ButtonState,
    movement: ActionValue,
}

struct Steps<'a> {
    events: &'a [PlatformEvent],
    menu: MenuActions,
    clipboard: &'a mut dyn Clipboard,
    actions: [ActionId; 3],
    ticks: &'a mut Vec<Seen>,
}

impl mudwright::FrameSteps for Steps<'_> {
    fn input(&mut self, mapper: &mut InputMapper) {
        for e in self.events {
            if let PlatformEvent::Device(d) = e {
                mapper.handle(d);
            }
        }
    }

    fn screens(&mut self, mapper: &mut InputMapper, input: &mut ScreenInput<'_>) {
        for e in self.events {
            if let PlatformEvent::Device(d) = e {
                input.device(d);
            }
            input.field(e, self.clipboard);
        }
        self.menu
            .route(&mut NavRepeat::default(), FRAME, mapper, input);
    }

    fn tick(&mut self, cx: &mut TickCx<'_>) {
        let [interact, jump, movement] = self.actions;
        self.ticks.push(Seen {
            interact: cx.input.button(interact),
            jump: cx.input.button(jump),
            movement: cx.input.value(movement),
        });
    }
}

/// The test game in Play, frame by frame.
struct Game {
    runner: Runner,
    settings: mudwright_screens::Settings<mudwright::SettingTargets>,
    menu: MenuActions,
    actions: [ActionId; 3],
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
        runner
            .mapper
            .set_bindings(content_bindings(&registry))
            .unwrap();
        runner.set_screens(std::mem::take(&mut game.screens));
        let on_foot = registry.set("on_foot").unwrap();
        let action = |name| registry.action(on_foot, name).unwrap();
        let mut g = Self {
            runner,
            settings: std::mem::take(&mut game.settings),
            menu: game.menu,
            actions: [action("interact"), action("jump"), action("move")],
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
        g
    }

    fn frame(&mut self, events: &[PlatformEvent]) {
        self.frame_with(events, &mut MemoryClipboard::default());
    }

    fn frame_with(&mut self, events: &[PlatformEvent], clipboard: &mut dyn Clipboard) {
        let mut steps = Steps {
            events,
            menu: self.menu,
            clipboard,
            actions: self.actions,
            ticks: &mut self.ticks,
        };
        self.runner.frame(FRAME, &mut steps);
        self.runner
            .ui_update(Viewport::new(1920, 1080), Views::new(&self.settings));
    }

    /// Opens the notes screen, its field focused.
    fn open_notes(&mut self) {
        self.runner.screens.open(NOTES_SCREEN);
        self.frame(&[]);
        self.frame(&[]);
        assert!(self.runner.screens.is_open(NOTES_SCREEN));
        assert_eq!(self.runner.take_text_input_change(), Some(true));
        assert!(self.runner.mapper.text_input());
        assert_eq!(self.note(), NOTE_DEFAULT);
        self.ticks.clear();
    }

    fn note(&self) -> String {
        self.runner
            .ui
            .text(NOTES_SCREEN, note_field())
            .unwrap()
            .to_owned()
    }
}

fn key(scancode: Scancode, c: char, down: bool, repeat: bool) -> PlatformEvent {
    PlatformEvent::Device(DeviceEvent::Key {
        scancode,
        keycode: Keycode::from_char(c),
        down,
        repeat,
    })
}

fn text(t: &str) -> PlatformEvent {
    PlatformEvent::Text(t.to_owned())
}

fn moved(seen: &Seen) -> bool {
    !matches!(seen.movement, ActionValue::Axis2(v) if v == mudwright_core::math::Vec2::ZERO)
}

// req: ENG-PLAT-045
#[test]
fn typed_e_goes_into_the_field_and_arrows_move_its_caret_not_the_character() {
    let mut g = Game::new();
    g.open_notes();
    // E, bound to interact in the enabled on-foot set, types an E.
    g.frame(&[key(Scancode::E, 'e', true, false), text("E")]);
    g.frame(&[key(Scancode::E, 'e', false, false)]);
    assert_eq!(g.note(), "noteE");
    // W, bound to move, types a w while held; the arrow keys move the caret.
    g.frame(&[key(Scancode::W, 'w', true, false), text("w")]);
    let arrows = [
        key(Scancode::LEFT, '\0', true, false),
        key(Scancode::LEFT, '\0', true, true),
        key(Scancode::LEFT, '\0', false, false),
        text("x"),
        key(Scancode::RIGHT, '\0', true, false),
        key(Scancode::RIGHT, '\0', false, false),
        text("y"),
    ];
    g.frame(&arrows);
    g.frame(&[]);
    g.frame(&[key(Scancode::W, 'w', false, false)]);
    assert_eq!(g.note(), "notexEyw");
    assert!(g.ticks.len() >= 5, "{}", g.ticks.len());
    for seen in &g.ticks {
        assert_eq!(seen.interact.presses, 0, "{seen:?}");
        assert!(!seen.interact.down, "{seen:?}");
        assert!(!moved(seen), "{seen:?}");
    }
    // Escape still reaches the menu's back: the screen closes and text input ends.
    g.frame(&[key(Scancode::ESCAPE, '\u{1b}', true, false)]);
    g.frame(&[key(Scancode::ESCAPE, '\u{1b}', false, false)]);
    assert!(!g.runner.screens.is_open(NOTES_SCREEN));
    assert_eq!(g.runner.take_text_input_change(), Some(false));
    assert!(!g.runner.mapper.text_input());
    // E interacts again.
    g.ticks.clear();
    g.frame(&[key(Scancode::E, 'e', true, false)]);
    g.frame(&[key(Scancode::E, 'e', false, false)]);
    assert_eq!(g.ticks.iter().map(|s| s.interact.presses).sum::<u32>(), 1);
}

// req: ENG-PLAT-015
#[test]
fn a_held_press_action_fires_once_and_a_held_backspace_deletes_repeatedly() {
    let mut g = Game::new();
    // Space, bound to jump, held for 3 s with the OS repeating it every 2nd frame.
    g.frame(&[key(Scancode::SPACE, ' ', true, false)]);
    for f in 0..180 {
        let events = if f % 2 == 0 {
            vec![key(Scancode::SPACE, ' ', true, true)]
        } else {
            Vec::new()
        };
        g.frame(&events);
    }
    g.frame(&[key(Scancode::SPACE, ' ', false, false)]);
    assert!(g.ticks.len() >= 170, "{}", g.ticks.len());
    assert_eq!(g.ticks.iter().map(|s| s.jump.presses).sum::<u32>(), 1);
    // Backspace held in the field: its press and each OS repeat delete a character.
    g.open_notes();
    g.frame(&[key(Scancode::BACKSPACE, '\u{8}', true, false)]);
    assert_eq!(g.note(), "not");
    for expected in ["no", "n", ""] {
        g.frame(&[key(Scancode::BACKSPACE, '\u{8}', true, true)]);
        assert_eq!(g.note(), expected);
    }
    g.frame(&[key(Scancode::BACKSPACE, '\u{8}', false, false)]);
    assert!(g.ticks.iter().all(|s| s.jump.presses == 0 && !moved(s)));
}

/// Ctrl+V pastes `clipboard`'s text into the emptied note, and Ctrl+C copies it back out.
fn paste_and_copy(g: &mut Game, clipboard: &mut dyn Clipboard, pasted: &str) {
    g.open_notes();
    let ctrl = |down| key(Scancode::LEFT_CTRL, '\0', down, false);
    let cut = [ctrl(true), key(Scancode::X, 'x', true, false), ctrl(false)];
    g.frame_with(&cut, clipboard);
    assert_eq!(g.note(), "");
    assert!(clipboard.set(pasted));
    let paste = [ctrl(true), key(Scancode::V, 'v', true, false), ctrl(false)];
    g.frame_with(&paste, clipboard);
    assert_eq!(g.note(), pasted);
    assert!(clipboard.set("other"));
    let copy = [ctrl(true), key(Scancode::C, 'c', true, false), ctrl(false)];
    g.frame_with(&copy, clipboard);
    assert_eq!(clipboard.get().as_deref(), Some(pasted));
}

const PASTED: &str = "Привет, Γειά σου, café";

// req: ENG-PLAT-060
#[test]
fn utf8_text_pastes_into_the_note_and_copies_out_unchanged() {
    let mut g = Game::new();
    paste_and_copy(&mut g, &mut MemoryClipboard::default(), PASTED);
}

// req: ENG-PLAT-060
#[test]
#[ignore = "device: X11 display"]
fn utf8_text_pastes_into_the_note_and_copies_out_through_the_x11_clipboard() {
    let config = mudwright_platform::WindowConfig {
        title: "text field".to_owned(),
        video_driver: Some("x11".to_owned()),
        ..Default::default()
    };
    let mut platform = mudwright_platform::Platform::init(&config).unwrap();
    let mut g = Game::new();
    paste_and_copy(&mut g, &mut platform, PASTED);
}
