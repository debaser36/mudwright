use mudwright_platform::{JoystickGuid, Keycode, Scancode};

use super::*;

fn bound(set: &str, action: &str, device: DeviceType, slot: Slot, source: Source) -> Override {
    Override {
        set: set.to_owned(),
        action: action.to_owned(),
        device,
        slot,
        value: OverrideValue::Bound(Binding::new(source)),
    }
}

#[test]
fn overrides_round_trip_through_the_bindings_table() {
    let key = |s| KeyMatch::Position(s);
    let mut squared = Binding::new(Source::Input(Input::GamepadAxis(GamepadAxis::RightX)));
    squared.curve = Curve::Squared;
    squared.dead_zone = 0.2;
    let overrides = Overrides {
        bindings: vec![
            bound(
                "on_foot",
                "jump",
                DeviceType::KeyboardMouse,
                Slot::Primary,
                Source::Input(Input::Key(key(Scancode::J))),
            ),
            bound(
                "menu",
                "inventory",
                DeviceType::KeyboardMouse,
                Slot::Secondary,
                Source::Input(Input::Key(KeyMatch::Label {
                    keycode: Keycode::from_char('i'),
                    fallback: Scancode::I,
                })),
            ),
            bound(
                "on_foot",
                "move",
                DeviceType::KeyboardMouse,
                Slot::Primary,
                Source::KeyVector {
                    up: key(Scancode::W),
                    down: key(Scancode::S),
                    left: key(Scancode::A),
                    right: key(Scancode::D),
                },
            ),
            bound(
                "on_foot",
                "lean",
                DeviceType::KeyboardMouse,
                Slot::Primary,
                Source::KeyAxis {
                    negative: Some(key(Scancode::Q)),
                    positive: key(Scancode::E),
                },
            ),
            bound(
                "on_foot",
                "look",
                DeviceType::KeyboardMouse,
                Slot::Secondary,
                Source::Input(Input::MouseMotion),
            ),
            Override {
                value: OverrideValue::Bound(squared),
                ..bound(
                    "on_foot",
                    "turn",
                    DeviceType::Gamepad,
                    Slot::Primary,
                    Source::Input(Input::MouseMotion),
                )
            },
            bound(
                "on_foot",
                "jump",
                DeviceType::Gamepad,
                Slot::Secondary,
                Source::Input(Input::GamepadStickDirection(Stick::Left, Direction::Up)),
            ),
            bound(
                "flight",
                "fire",
                DeviceType::Joystick,
                Slot::Primary,
                Source::Input(Input::JoystickHat {
                    guid: JoystickGuid([0xab; 16]),
                    index: 1,
                    direction: Direction::Left,
                }),
            ),
            Override {
                set: "on_foot".to_owned(),
                action: "crouch".to_owned(),
                device: DeviceType::KeyboardMouse,
                slot: Slot::Primary,
                value: OverrideValue::Unbound,
            },
        ],
        tuning: vec![TuningOverride {
            set: "on_foot".to_owned(),
            action: "look".to_owned(),
            tuning: Tuning {
                sensitivity: 2.5,
                invert_x: false,
                invert_y: true,
            },
        }],
    };
    let table = overrides_to_toml(&overrides);
    // Written and read as the settings file's text.
    let text = table.to_string();
    let read: Table = text.parse().unwrap();
    let (back, warnings) = overrides_from_toml(&read);
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(back, overrides, "{text}");
    assert!(text.contains("key = \"J\""), "{text}");
}

#[test]
fn an_override_that_cant_be_read_is_dropped_with_a_warning_and_the_others_load() {
    let text = r#"
[[override]]
set = "on_foot"
action = "jump"
device = "keyboard_mouse"
slot = "primary"
binding = { key = "No Such Key", match = "position" }

[[override]]
set = "on_foot"
action = "jump"
device = "gamepad"
slot = "primary"
binding = { key = "J", match = "position" }

[[override]]
set = "on_foot"
action = "crouch"
device = "keyboard_mouse"
slot = "third"
unbound = true

[[override]]
set = "on_foot"
action = "run"
device = "keyboard_mouse"
slot = "primary"
binding = { key = "K", match = "position" }

[[tuning]]
set = "on_foot"
action = "look"
sensitivity = 20.0
"#;
    let (overrides, warnings) = overrides_from_toml(&text.parse().unwrap());
    assert_eq!(overrides.bindings.len(), 1);
    assert_eq!(overrides.bindings[0].action, "run");
    assert!(overrides.tuning.is_empty());
    assert_eq!(warnings.len(), 4, "{warnings:?}");
    assert!(warnings[0].contains("unknown key position `No Such Key`"));
    assert!(warnings[2].contains("unknown slot `third`"));
}
