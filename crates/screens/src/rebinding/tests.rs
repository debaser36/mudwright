//! Rebinding on a test registry: an on-foot set and the menu set, both rebindable.

use mudwright_core::math::Vec2;
use mudwright_platform::{AxisRange, DeviceId, MouseButton};

use super::*;
use crate::menu::MenuActions;

const KM: DeviceType = DeviceType::KeyboardMouse;
const PAD: DeviceType = DeviceType::Gamepad;

struct Game {
    rebinding: Rebinding,
    menu: MenuActions,
    jump: ActionId,
    crouch: ActionId,
    walk: ActionId,
}

fn key(scancode: Scancode) -> Binding {
    Binding::key(scancode)
}

fn pad(button: GamepadButton) -> Binding {
    Binding::input(Input::GamepadButton(button))
}

fn game() -> Game {
    let mut registry = ActionRegistry::new();
    let menu = MenuActions::register(&mut registry);
    let on_foot = registry.add_set("on_foot");
    let jump = registry.add_action(on_foot, "jump", ValueType::Button, false);
    let crouch = registry.add_action(on_foot, "crouch", ValueType::Button, false);
    let walk = registry.add_action(on_foot, "move", ValueType::Axis2, false);
    let mut d = Bindings::new(&registry);
    d.set(menu.back, Slot::Primary, Some(key(Scancode::ESCAPE)));
    d.set(menu.back, Slot::Primary, Some(pad(GamepadButton::Start)));
    d.set(menu.back, Slot::Secondary, Some(pad(GamepadButton::East)));
    d.set(menu.confirm, Slot::Primary, Some(key(Scancode::RETURN)));
    d.set(menu.confirm, Slot::Primary, Some(pad(GamepadButton::South)));
    d.set(jump, Slot::Primary, Some(key(Scancode::SPACE)));
    d.set(jump, Slot::Primary, Some(pad(GamepadButton::South)));
    d.set(crouch, Slot::Primary, Some(key(Scancode::C)));
    d.set(crouch, Slot::Primary, Some(pad(GamepadButton::RightStick)));
    let wasd = Source::KeyVector {
        up: KeyMatch::Position(Scancode::W),
        down: KeyMatch::Position(Scancode::S),
        left: KeyMatch::Position(Scancode::A),
        right: KeyMatch::Position(Scancode::D),
    };
    d.set(walk, Slot::Primary, Some(Binding::new(wasd)));
    d.check(&registry).unwrap();
    Game {
        rebinding: Rebinding::new(registry, d, vec![on_foot, menu.set]),
        menu,
        jump,
        crouch,
        walk,
    }
}

impl Game {
    fn bind(&mut self, action: ActionId, device: DeviceType, slot: Slot, b: Binding) -> bool {
        self.rebinding.request(BindingRequest::Bind {
            action,
            device,
            slot,
            binding: b,
        })
    }

    fn held(&self, action: ActionId, device: DeviceType, slot: Slot) -> Option<Source> {
        let b = self.rebinding.bindings().of(action).get(device, slot);
        b.map(|b| b.source)
    }
}

#[test]
fn a_binding_without_conflict_applies_and_leaves_the_defaults_unchanged() {
    let mut g = game();
    let defaults = g.rebinding.defaults().clone();
    assert!(g.bind(g.jump, KM, Slot::Primary, key(Scancode::J)));
    assert_eq!(
        g.held(g.jump, KM, Slot::Primary),
        Some(key(Scancode::J).source)
    );
    assert_eq!(g.rebinding.defaults(), &defaults);
    assert_eq!(g.rebinding.overrides().bindings.len(), 1);
    assert!(g.rebinding.conflict().is_none());
    assert!(g.rebinding.bindings().check(g.rebinding.registry()).is_ok());
}

// req: ENG-UI-032
#[test]
fn a_conflicting_binding_waits_until_the_player_cancels_or_swaps() {
    let mut g = game();
    let before = g.rebinding.bindings().clone();
    assert!(!g.bind(g.jump, KM, Slot::Primary, key(Scancode::C)));
    let c = *g.rebinding.conflict().unwrap();
    assert_eq!(
        (c.action, c.with, c.swap),
        (g.jump, g.crouch, Some(Slot::Primary))
    );
    assert_eq!(
        g.rebinding.bindings(),
        &before,
        "nothing applies before the answer"
    );

    assert!(!g.rebinding.request(BindingRequest::Cancel));
    assert!(g.rebinding.conflict().is_none());
    assert_eq!(g.rebinding.bindings(), &before);

    assert!(!g.bind(g.jump, KM, Slot::Primary, key(Scancode::C)));
    assert!(g.rebinding.request(BindingRequest::Swap));
    assert_eq!(
        g.held(g.jump, KM, Slot::Primary),
        Some(key(Scancode::C).source)
    );
    assert_eq!(
        g.held(g.crouch, KM, Slot::Primary),
        Some(key(Scancode::SPACE).source)
    );
    assert!(g.rebinding.bindings().check(g.rebinding.registry()).is_ok());
    // The swap stored as overrides gives the same bindings on top of the defaults.
    let (again, warnings) = g
        .rebinding
        .overrides()
        .apply(g.rebinding.registry(), g.rebinding.defaults());
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(&again, g.rebinding.bindings());
}

#[test]
fn a_key_of_a_key_group_conflicts_without_a_swap_and_an_own_slot_swaps_within_the_action() {
    let mut g = game();
    assert!(!g.bind(g.jump, KM, Slot::Primary, key(Scancode::W)));
    let c = *g.rebinding.conflict().unwrap();
    assert_eq!((c.with, c.swap), (g.walk, None));
    assert!(
        !g.rebinding.request(BindingRequest::Swap),
        "no swap offered"
    );
    assert_eq!(
        g.held(g.jump, KM, Slot::Primary),
        Some(key(Scancode::SPACE).source)
    );

    // Space in jump's own secondary slot moves it there; the primary takes the empty slot.
    assert!(!g.bind(g.jump, KM, Slot::Secondary, key(Scancode::SPACE)));
    let c = *g.rebinding.conflict().unwrap();
    assert_eq!((c.with, c.swap), (g.jump, Some(Slot::Primary)));
    assert!(g.rebinding.request(BindingRequest::Swap));
    assert_eq!(
        g.held(g.jump, KM, Slot::Secondary),
        Some(key(Scancode::SPACE).source)
    );
    assert_eq!(g.held(g.jump, KM, Slot::Primary), None);
}

// req: ENG-UI-033
#[test]
fn escape_and_start_can_be_neither_unbound_nor_bound_to_another_action() {
    let mut g = game();
    let back = g.menu.back;
    let before = g.rebinding.bindings().clone();
    assert!(g.rebinding.is_reserved(back, KM, Slot::Primary));
    assert!(g.rebinding.is_reserved(back, PAD, Slot::Primary));
    assert!(!g.rebinding.is_reserved(back, PAD, Slot::Secondary));
    // Rebinding back's Escape or Start slot, or binding either to another action, is refused.
    assert!(!g.bind(back, KM, Slot::Primary, key(Scancode::BACKSPACE)));
    assert!(!g.bind(back, PAD, Slot::Primary, pad(GamepadButton::North)));
    assert!(!g.bind(g.jump, KM, Slot::Primary, key(Scancode::ESCAPE)));
    assert!(!g.bind(
        g.menu.confirm,
        PAD,
        Slot::Secondary,
        pad(GamepadButton::Start)
    ));
    let label = Binding::input(Input::Key(KeyMatch::Label {
        keycode: ESCAPE,
        fallback: Scancode::ESCAPE,
    }));
    assert!(!g.bind(g.jump, KM, Slot::Secondary, label));
    assert!(g.rebinding.conflict().is_none());
    assert_eq!(g.rebinding.bindings(), &before);
    // Resetting keeps them, after rebinding back's other gamepad slot.
    assert!(g.bind(back, PAD, Slot::Secondary, pad(GamepadButton::West)));
    assert!(g.rebinding.request(BindingRequest::Reset(back)));
    assert!(g.rebinding.request(BindingRequest::ResetAll));
    assert_eq!(
        g.held(back, KM, Slot::Primary),
        Some(key(Scancode::ESCAPE).source)
    );
    assert_eq!(
        g.held(back, PAD, Slot::Primary),
        Some(pad(GamepadButton::Start).source)
    );
}

#[test]
fn resetting_an_action_restores_its_defaults_and_unbinds_what_conflicts_with_them() {
    let mut g = game();
    assert!(!g.bind(g.crouch, KM, Slot::Primary, key(Scancode::SPACE)));
    assert!(g.rebinding.request(BindingRequest::Swap));
    assert!(g.bind(g.crouch, PAD, Slot::Primary, pad(GamepadButton::West)));
    assert_eq!(
        g.held(g.jump, KM, Slot::Primary),
        Some(key(Scancode::C).source)
    );

    assert!(g.rebinding.request(BindingRequest::Reset(g.jump)));
    assert_eq!(
        g.held(g.jump, KM, Slot::Primary),
        Some(key(Scancode::SPACE).source)
    );
    assert_eq!(
        g.held(g.crouch, KM, Slot::Primary),
        None,
        "its Space is unbound"
    );
    assert_eq!(
        g.held(g.crouch, PAD, Slot::Primary),
        Some(pad(GamepadButton::West).source)
    );
    assert!(g.rebinding.bindings().check(g.rebinding.registry()).is_ok());

    assert!(g.rebinding.request(BindingRequest::ResetAll));
    assert!(g.rebinding.overrides().bindings.is_empty());
    assert_eq!(g.rebinding.bindings(), g.rebinding.defaults());
}

#[test]
fn a_set_the_game_doesnt_mark_rebindable_refuses_bindings() {
    let mut registry = ActionRegistry::new();
    let set = registry.add_set("debug");
    let action = registry.add_action(set, "fly", ValueType::Button, false);
    let defaults = Bindings::new(&registry);
    let mut r = Rebinding::new(registry, defaults.clone(), Vec::new());
    let binding = key(Scancode::F);
    let bind = BindingRequest::Bind {
        action,
        device: KM,
        slot: Slot::Primary,
        binding,
    };
    assert!(!r.request(bind));
    assert_eq!(r.bindings(), &defaults);
}

#[test]
fn a_press_is_the_first_edge_down_past_half_the_range() {
    let none = |_| None;
    let repeat = DeviceEvent::Key {
        scancode: Scancode::J,
        keycode: Keycode::from_char('j'),
        down: true,
        repeat: true,
    };
    assert_eq!(Pressed::of(&repeat, none), None);
    let up = DeviceEvent::MouseButton {
        button: MouseButton::Left,
        down: false,
    };
    assert_eq!(Pressed::of(&up, none), None);
    let axis = |axis, value| DeviceEvent::GamepadAxis {
        pad: DeviceId(1),
        axis,
        value,
    };
    assert_eq!(Pressed::of(&axis(GamepadAxis::LeftY, 0.3), none), None);
    assert_eq!(
        Pressed::of(&axis(GamepadAxis::LeftY, 0.7), none),
        Some(Pressed::Input(Input::GamepadStickDirection(
            Stick::Left,
            Direction::Up
        )))
    );
    assert_eq!(
        Pressed::of(&axis(GamepadAxis::RightTrigger, 0.9), none),
        Some(Pressed::Input(Input::GamepadAxis(
            GamepadAxis::RightTrigger
        )))
    );
    let wheel = DeviceEvent::Wheel {
        delta: Vec2::new(0.0, -1.0),
    };
    assert_eq!(
        Pressed::of(&wheel, none),
        Some(Pressed::Input(Input::WheelDown))
    );
    // A joystick is named by the GUID it connected with.
    let guid = JoystickGuid([7; 16]);
    let button = DeviceEvent::JoystickButton {
        joystick: DeviceId(4),
        index: 2,
        down: true,
    };
    assert_eq!(Pressed::of(&button, none), None);
    assert_eq!(
        Pressed::of(&button, |id| (id == DeviceId(4)).then_some(guid)),
        Some(Pressed::Input(Input::JoystickButton { guid, index: 2 }))
    );
}

#[test]
fn a_press_makes_a_binding_only_for_a_slot_it_fits() {
    let j = Pressed::Key {
        scancode: Scancode::J,
        keycode: Keycode::from_char('j'),
    };
    let button = ValueType::Button;
    assert_eq!(
        j.binding(KM, button, None).map(|b| b.source),
        Some(key(Scancode::J).source)
    );
    assert_eq!(
        j.binding(PAD, button, None),
        None,
        "a key fits no gamepad slot"
    );
    assert_eq!(
        j.binding(KM, ValueType::Axis2, None),
        None,
        "one key isn't a 2D axis"
    );
    let label = Binding::input(Input::Key(KeyMatch::Label {
        keycode: Keycode::from_char('i'),
        fallback: Scancode::I,
    }));
    let b = j.binding(KM, button, Some(&label)).unwrap();
    assert!(matches!(
        b.source,
        Source::Input(Input::Key(KeyMatch::Label { .. }))
    ));

    let up = Pressed::Input(Input::GamepadStickDirection(Stick::Right, Direction::Up));
    let tuned = Binding::input(Input::GamepadStick(Stick::Left)).with_dead_zone(0.3);
    let stick = up.binding(PAD, ValueType::Axis2, Some(&tuned)).unwrap();
    assert_eq!(
        stick.source,
        Source::Input(Input::GamepadStick(Stick::Right))
    );
    assert!(
        (stick.dead_zone - 0.3).abs() < f32::EPSILON,
        "the tuning stays"
    );
    let axis = up.binding(PAD, ValueType::Axis1(AxisRange::Signed), None);
    assert_eq!(
        axis.map(|b| b.source),
        Some(Source::Input(Input::GamepadAxis(GamepadAxis::RightY)))
    );
    assert!(up.binding(PAD, button, None).is_some());
    // A d-pad button pressed for a 2D axis binds the whole d-pad, and for a button itself.
    let down = Pressed::Input(Input::GamepadButton(GamepadButton::DpadDown));
    assert_eq!(
        down.binding(PAD, ValueType::Axis2, None).map(|b| b.source),
        Some(Source::Input(Input::GamepadDpad))
    );
    assert_eq!(
        down.binding(PAD, button, None).map(|b| b.source),
        Some(Source::Input(Input::GamepadButton(GamepadButton::DpadDown)))
    );
    assert!(!Pressed::Input(Input::GamepadButton(GamepadButton::North)).is_reserved());
    assert!(Pressed::Input(Input::GamepadButton(GamepadButton::Start)).is_reserved());
}

// req: ENG-UI-033
#[test]
fn overrides_that_touch_escape_or_start_are_dropped_when_set() {
    let mut g = game();
    let registry = g.rebinding.registry().clone();
    let mut overrides = Overrides::new();
    let bound = OverrideValue::Bound;
    overrides.set(
        &registry,
        g.menu.back,
        KM,
        Slot::Primary,
        OverrideValue::Unbound,
    );
    overrides.set(
        &registry,
        g.menu.back,
        PAD,
        Slot::Primary,
        bound(pad(GamepadButton::North)),
    );
    overrides.set(
        &registry,
        g.jump,
        KM,
        Slot::Primary,
        bound(key(Scancode::ESCAPE)),
    );
    overrides.set(
        &registry,
        g.jump,
        PAD,
        Slot::Primary,
        bound(pad(GamepadButton::Start)),
    );
    overrides.set(
        &registry,
        g.crouch,
        KM,
        Slot::Primary,
        bound(key(Scancode::V)),
    );
    assert_eq!(g.rebinding.set_overrides(overrides), 4);
    assert_eq!(g.rebinding.overrides().bindings.len(), 1);
    assert_eq!(
        g.held(g.crouch, KM, Slot::Primary),
        Some(key(Scancode::V).source)
    );
    assert_eq!(
        g.held(g.menu.back, KM, Slot::Primary),
        Some(key(Scancode::ESCAPE).source)
    );
    assert_eq!(
        g.held(g.menu.back, PAD, Slot::Primary),
        Some(pad(GamepadButton::Start).source)
    );
    assert_eq!(
        g.held(g.jump, KM, Slot::Primary),
        Some(key(Scancode::SPACE).source)
    );
}
