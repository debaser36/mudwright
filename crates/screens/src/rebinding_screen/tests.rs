//! The rebinding screens on a test registry, driven as the facade drives them: device events
//! reach the mapper and the screens in step 1, the menu actions go to the screen holding input
//! focus, and the binding requests are carried out at the end of step 4.

use mudwright_platform::{
    ActionRegistry, Bindings, DeviceEvent, DeviceId, Direction, EnabledSets, GamepadButton,
    InputMapper, JoystickGuid, Keycode, Scancode, ValueType,
};
use mudwright_ui::{Ui, Viewport};

use super::*;
use crate::menu::{MenuActions, NavRepeat};
use crate::settings::Settings;
use crate::settings::{SettingDef, SettingRequest, SettingValue};
use crate::settings_screen::CONFIRM_SCREEN;
use crate::settings_screen::{SETTINGS_SCREEN, bindings_tab, register_settings_screens};
use crate::stack::{StateClass, Views};
use crate::subtitle_screen::register_subtitle_settings;
use crate::texts::tests::{TestTexts, in_english, unprefixed};
use std::time::Duration;

const KM: DeviceType = DeviceType::KeyboardMouse;
const PAD: DeviceType = DeviceType::Gamepad;
const PAD1: DeviceId = DeviceId(1);

struct Harness {
    screens: Screens,
    ui: Ui,
    settings: Settings<()>,
    rebinding: Rebinding,
    mapper: InputMapper,
    menu: MenuActions,
    /// The messages shown; without them, the keys.
    texts: Option<TestTexts>,
}

fn key(scancode: Scancode) -> Binding {
    Binding::key(scancode)
}

fn pad(button: GamepadButton) -> Binding {
    Binding::input(Input::GamepadButton(button))
}

fn tap(scancode: Scancode) -> [DeviceEvent; 2] {
    [true, false].map(|down| DeviceEvent::Key {
        scancode,
        keycode: Keycode(0),
        down,
        repeat: false,
    })
}

fn press(button: GamepadButton) -> [DeviceEvent; 2] {
    [true, false].map(|down| DeviceEvent::GamepadButton {
        pad: PAD1,
        button,
        down,
    })
}

impl Harness {
    /// The menu set and an on-foot set with `actions`, buttons except `move`, a 2D axis:
    /// Escape and Start bound to back, Return and south to confirm, and `defaults` for the
    /// on-foot actions.
    fn new(actions: &[&str], defaults: &[(&str, Binding)]) -> Self {
        let mut registry = ActionRegistry::new();
        let menu = MenuActions::register(&mut registry);
        let on_foot = registry.add_set("on_foot");
        for &a in actions {
            let ty = if a == "move" {
                ValueType::Axis2
            } else {
                ValueType::Button
            };
            registry.add_action(on_foot, a, ty, false);
        }
        let mut d = Bindings::new(&registry);
        d.set(menu.back, Slot::Primary, Some(key(Scancode::ESCAPE)));
        d.set(menu.back, Slot::Primary, Some(pad(GamepadButton::Start)));
        d.set(menu.confirm, Slot::Primary, Some(key(Scancode::RETURN)));
        d.set(menu.confirm, Slot::Primary, Some(pad(GamepadButton::South)));
        for &(name, b) in defaults {
            let action = registry.action(on_foot, name).unwrap();
            d.set(action, Slot::Primary, Some(b));
        }
        let mut mapper = InputMapper::new(registry.clone());
        mapper.set_bindings(d.clone()).unwrap();
        mapper.handle(&DeviceEvent::GamepadConnected { pad: PAD1 });
        let mut screens = Screens::new();
        register_settings_screens(&mut screens, &[menu.set]);
        register_rebinding_screens(&mut screens, &[menu.set]);
        Self {
            screens,
            ui: Ui::new(),
            settings: Settings::new(),
            rebinding: Rebinding::new(registry, d, vec![on_foot, menu.set]),
            mapper,
            menu,
            texts: None,
        }
    }

    /// One frame in Paused: step 1's events, then step 4 with the binding requests carried
    /// out and the open screens' sets enabled for the next frame.
    fn frame(&mut self, events: &[DeviceEvent]) {
        for e in events {
            self.mapper.handle(e);
        }
        let mut input = self.screens.input(&mut self.ui);
        for e in events {
            input.device(e);
        }
        self.menu.route(
            &mut NavRepeat::default(),
            Duration::ZERO,
            &mut self.mapper,
            &mut input,
        );
        self.mapper.route();
        self.ui.begin_frame(Viewport::new(1920, 1080));
        let mut views = Views::new(&self.settings).with_rebinding(&self.rebinding);
        if let Some(texts) = &self.texts {
            views = views.with_texts(texts);
        }
        self.screens.declare(&mut self.ui, views);
        self.ui.end_frame();
        self.screens.end_update(StateClass::Paused, false);
        let mut changed = false;
        for request in self.screens.take_binding_requests() {
            changed |= self.rebinding.request(request);
        }
        if changed {
            self.mapper
                .set_bindings(self.rebinding.bindings().clone())
                .unwrap();
        }
        let sets = self.screens.sets();
        self.mapper.enable(&EnabledSets {
            screens: sets.screens,
            state: Vec::new(),
        });
    }

    /// Opens a screen: declared in the next frame, taking input from the one after.
    fn open(&mut self, name: &str) {
        self.screens.open(name);
        self.frame(&[]);
        self.frame(&[]);
    }

    fn shown(&self, screen: &str, id: WidgetId) -> bool {
        self.ui.rect(screen, id).is_some()
    }

    /// Focuses a widget of the screen holding input focus, then confirms with Return.
    fn choose(&mut self, id: WidgetId) {
        let holder = self.screens.focus_holder().unwrap().to_owned();
        assert!(self.ui.set_focus(&holder, id), "{id:?} isn't shown");
        self.frame(&tap(Scancode::RETURN));
    }

    fn held(&self, action: &str, device: DeviceType) -> Option<Source> {
        let registry = self.rebinding.registry();
        let on_foot = registry.set("on_foot").unwrap();
        let action = registry.action(on_foot, action).unwrap();
        let b = self
            .rebinding
            .bindings()
            .of(action)
            .get(device, Slot::Primary);
        b.map(|b| b.source)
    }

    fn conflict_names(&self, action: &str) -> bool {
        let label = Key::text(&action_key("on_foot", action));
        self.shown(
            CONFLICT_SCREEN,
            WidgetId::root(CONFLICT_SCREEN).child(BODY).child(label),
        )
    }
}

fn slot(action: &str) -> WidgetId {
    binding_slot("on_foot", action, KM, Slot::Primary)
}

// req: ENG-UI-032
#[test]
fn binding_jump_to_crouchs_key_shows_a_conflict_naming_crouch_until_cancel_or_swap() {
    let mut h = Harness::new(
        &["jump", "crouch"],
        &[("jump", key(Scancode::SPACE)), ("crouch", key(Scancode::C))],
    );
    h.open(REBINDING_SCREEN);
    h.choose(slot("jump"));
    h.frame(&tap(Scancode::C));
    h.frame(&[]);
    assert_eq!(h.screens.focus_holder(), Some(CONFLICT_SCREEN));
    assert!(h.conflict_names("crouch") && h.conflict_names("jump"));
    let buttons = WidgetId::root(CONFLICT_SCREEN).child(BODY).child(BUTTONS);
    assert!(h.shown(CONFLICT_SCREEN, buttons.child(SWAP)));
    assert_eq!(h.held("jump", KM), Some(key(Scancode::SPACE).source));

    // Cancel, the default focus, leaves both bindings unchanged.
    h.frame(&tap(Scancode::RETURN));
    h.frame(&[]);
    assert!(!h.screens.is_open(CONFLICT_SCREEN));
    assert_eq!(h.held("jump", KM), Some(key(Scancode::SPACE).source));
    assert_eq!(h.held("crouch", KM), Some(key(Scancode::C).source));

    // Swapping exchanges them.
    h.choose(slot("jump"));
    h.frame(&tap(Scancode::C));
    h.frame(&[]);
    h.choose(buttons.child(SWAP));
    h.frame(&[]);
    assert!(!h.screens.is_open(CONFLICT_SCREEN));
    assert_eq!(h.screens.focus_holder(), Some(REBINDING_SCREEN));
    assert_eq!(h.held("jump", KM), Some(key(Scancode::C).source));
    assert_eq!(h.held("crouch", KM), Some(key(Scancode::SPACE).source));
    assert_eq!(h.mapper.bindings(), h.rebinding.bindings());
}

// req: ENG-PLAT-021
#[test]
fn rebinding_attack_to_interacts_key_names_both_actions() {
    let mut h = Harness::new(
        &["attack", "interact"],
        &[("attack", key(Scancode::F)), ("interact", key(Scancode::E))],
    );
    h.open(REBINDING_SCREEN);
    h.choose(slot("attack"));
    h.frame(&tap(Scancode::E));
    h.frame(&[]);
    assert!(h.conflict_names("attack") && h.conflict_names("interact"));
    // Back cancels the conflict.
    h.frame(&tap(Scancode::ESCAPE));
    h.frame(&[]);
    assert!(!h.screens.is_open(CONFLICT_SCREEN));
    assert!(h.rebinding.conflict().is_none());
    assert_eq!(h.held("attack", KM), Some(key(Scancode::F).source));
}

// req: ENG-UI-033
#[test]
fn escape_and_start_can_be_neither_rebound_nor_bound_and_still_close_the_top_modal_screen() {
    let mut h = Harness::new(&["jump"], &[("jump", key(Scancode::SPACE))]);
    h.open(SETTINGS_SCREEN);
    assert!(h.shown(SETTINGS_SCREEN, bindings_tab()));
    h.choose(bindings_tab());
    h.frame(&[]);
    assert_eq!(h.screens.focus_holder(), Some(REBINDING_SCREEN));

    // Back's Escape and Start slots can be focused but not chosen: J binds nothing.
    for device in [KM, PAD] {
        h.choose(binding_slot("menu", "back", device, Slot::Primary));
        h.frame(&tap(Scancode::J));
        h.frame(&press(GamepadButton::North));
    }
    assert_eq!(h.rebinding.bindings(), h.rebinding.defaults());

    // Escape or Start while listening cancels, and binds nothing.
    h.choose(slot("jump"));
    h.frame(&tap(Scancode::ESCAPE));
    h.choose(binding_slot("on_foot", "jump", PAD, Slot::Primary));
    h.frame(&press(GamepadButton::Start));
    h.frame(&[]);
    assert_eq!(h.rebinding.bindings(), h.rebinding.defaults());
    assert!(
        h.screens.is_open(REBINDING_SCREEN),
        "cancelling closes nothing"
    );

    // After rebinding and resetting, both still close the topmost modal screen.
    h.choose(slot("jump"));
    h.frame(&tap(Scancode::J));
    assert_eq!(h.held("jump", KM), Some(key(Scancode::J).source));
    let reset_all = WidgetId::root(REBINDING_SCREEN)
        .child(BODY)
        .child(FOOTER)
        .child(RESET_ALL);
    h.choose(reset_all);
    h.frame(&[]);
    assert_eq!(h.rebinding.bindings(), h.rebinding.defaults());
    h.frame(&tap(Scancode::ESCAPE));
    assert!(!h.screens.is_open(REBINDING_SCREEN));
    assert_eq!(h.screens.focus_holder(), Some(SETTINGS_SCREEN));
    h.frame(&[]);
    h.frame(&press(GamepadButton::Start));
    assert!(!h.screens.is_open(SETTINGS_SCREEN));
}

// req: ENG-PLAT-039
#[test]
fn listening_binds_the_first_input_pressed_never_a_combination() {
    let mut h = Harness::new(&["save"], &[("save", key(Scancode::F))]);
    h.open(REBINDING_SCREEN);
    h.choose(slot("save"));
    // Holding Left Ctrl and pressing S binds Left Ctrl alone.
    let ctrl_s = [
        DeviceEvent::Key {
            scancode: Scancode::LEFT_CTRL,
            keycode: Keycode(0),
            down: true,
            repeat: false,
        },
        DeviceEvent::Key {
            scancode: Scancode::S,
            keycode: Keycode(0),
            down: true,
            repeat: false,
        },
    ];
    h.frame(&ctrl_s);
    assert_eq!(h.held("save", KM), Some(key(Scancode::LEFT_CTRL).source));
    assert!(h.rebinding.bindings().check(h.rebinding.registry()).is_ok());
}

#[test]
fn an_input_that_fits_no_slot_keeps_listening_and_a_reset_restores_the_default() {
    let mut h = Harness::new(&["jump"], &[("jump", key(Scancode::SPACE))]);
    h.open(REBINDING_SCREEN);
    h.choose(slot("jump"));
    // A gamepad button fits no keyboard slot; the key pressed after it does.
    h.frame(&press(GamepadButton::West));
    h.frame(&tap(Scancode::J));
    assert_eq!(h.held("jump", KM), Some(key(Scancode::J).source));
    // While listening, Return is the input, not confirm.
    h.choose(slot("jump"));
    h.frame(&tap(Scancode::RETURN));
    assert_eq!(h.held("jump", KM), Some(key(Scancode::RETURN).source));

    let reset = WidgetId::root(REBINDING_SCREEN)
        .child(BODY)
        .child(Key::text("on_foot"))
        .child(Key::text("jump"))
        .child(RESET);
    h.choose(reset);
    assert_eq!(h.held("jump", KM), Some(key(Scancode::SPACE).source));
}

#[test]
fn bindings_show_their_inputs_names() {
    in_english(|t| {
        assert_eq!(binding_text(t, &key(Scancode::LEFT_SHIFT)), "Left Shift");
        let label = Binding::input(Input::Key(KeyMatch::Label {
            keycode: Keycode::from_char('i'),
            fallback: Scancode::I,
        }));
        assert_eq!(binding_text(t, &label), "I");
        let south = pad(GamepadButton::South);
        assert_eq!(binding_text(t, &south), "South button");
        let hat = Binding::input(Input::JoystickHat {
            guid: JoystickGuid([0; 16]),
            index: 1,
            direction: Direction::Left,
        });
        assert_eq!(binding_text(t, &hat), "Joystick hat 1 left");
    });
    assert_eq!(set_key("on_foot"), "text.bindings_on_foot");
    assert_eq!(action_key("on_foot", "jump"), "text.bindings_on_foot.jump");
}

#[test]
fn a_key_group_is_listened_for_key_by_key_in_its_order() {
    let wasd = Binding::new(Source::KeyVector {
        up: KeyMatch::Position(Scancode::W),
        down: KeyMatch::Position(Scancode::S),
        left: KeyMatch::Position(Scancode::A),
        right: KeyMatch::Position(Scancode::D),
    });
    let mut h = Harness::new(
        &["move", "jump"],
        &[("move", wasd), ("jump", key(Scancode::SPACE))],
    );
    h.open(REBINDING_SCREEN);
    h.choose(slot("move"));
    // I, K, J, and L; the repeated I counts once.
    let keys = [
        Scancode::I,
        Scancode::I,
        Scancode(14),
        Scancode::J,
        Scancode(15),
    ];
    for k in keys {
        assert_eq!(
            h.held("move", KM),
            Some(wasd.source),
            "nothing binds before the last key"
        );
        h.frame(&tap(k));
    }
    let ijkl = Source::KeyVector {
        up: KeyMatch::Position(Scancode::I),
        down: KeyMatch::Position(Scancode(14)),
        left: KeyMatch::Position(Scancode::J),
        right: KeyMatch::Position(Scancode(15)),
    };
    assert_eq!(h.held("move", KM), Some(ijkl));
    // A group using jump's key conflicts with jump, and offers no swap.
    h.choose(slot("move"));
    for k in [Scancode::SPACE, Scancode::S, Scancode::A, Scancode::D] {
        h.frame(&tap(k));
    }
    h.frame(&[]);
    assert!(h.conflict_names("jump"));
    let buttons = WidgetId::root(CONFLICT_SCREEN).child(BODY).child(BUTTONS);
    assert!(!h.shown(CONFLICT_SCREEN, buttons.child(SWAP)));
}

// req: ENG-LOC-001
#[test]
fn in_a_language_that_prefixes_every_message_settings_and_rebinding_show_only_messages() {
    let mut h = Harness::new(
        &["jump", "crouch"],
        &[
            ("jump", key(Scancode::SPACE)),
            ("crouch", key(Scancode::C)),
            ("crouch", pad(GamepadButton::North)),
        ],
    );
    h.texts = Some(TestTexts::prefixed(&[
        ("text.bindings_on_foot", "On foot"),
        ("text.bindings_on_foot.jump", "Jump"),
        ("text.bindings_on_foot.crouch", "Crouch"),
        ("text.difficulty", "Difficulty"),
        ("text.difficulty.easy", "Easy"),
        ("text.difficulty.hard", "Hard"),
    ]));
    register_subtitle_settings(&mut h.settings).unwrap();
    let difficulty = SettingDef::choice("game.difficulty", &["easy", "hard"], "easy")
        .label("text.difficulty")
        .category("subtitles")
        .risky();
    h.settings.register(difficulty, |_, _| {}).unwrap();
    // The OS's key names are the exceptions on these screens (ENG-LOC-001).
    let keys = ["Return", "Escape", "Space", "C"];

    h.open(SETTINGS_SCREEN);
    assert_eq!(unprefixed(&h.ui, SETTINGS_SCREEN, &[]), [""; 0]);
    let request = SettingRequest::Set {
        name: "game.difficulty".to_owned(),
        value: SettingValue::Choice("hard".to_owned()),
    };
    h.settings.request(&mut (), request);
    h.open(CONFIRM_SCREEN);
    assert_eq!(unprefixed(&h.ui, CONFIRM_SCREEN, &[]), [""; 0]);
    h.settings.revert(&mut ());
    h.frame(&[]);

    h.choose(bindings_tab());
    h.frame(&[]);
    assert_eq!(h.screens.focus_holder(), Some(REBINDING_SCREEN));
    assert_eq!(unprefixed(&h.ui, REBINDING_SCREEN, &keys), [""; 0]);
    h.choose(slot("jump"));
    assert_eq!(unprefixed(&h.ui, REBINDING_SCREEN, &keys), [""; 0]);
    h.frame(&tap(Scancode::C));
    h.frame(&[]);
    assert_eq!(h.screens.focus_holder(), Some(CONFLICT_SCREEN));
    assert_eq!(unprefixed(&h.ui, CONFLICT_SCREEN, &keys), [""; 0]);
}
