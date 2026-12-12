//! The `bindings` content kind: a game's default bindings, one entry per action set
//! (ENG-DATA, Default bindings). The platform crate defines the binding types; this module
//! parses entries into them and checks them against the registered actions.

use std::sync::Arc;

use mudwright_platform::{
    ActionId, ActionRegistry, Binding, BindingError, Bindings, Curve, DeviceType, Direction,
    GamepadAxis, GamepadButton, Input, JoystickGuid, KeyMatch, MouseButton, Slot, Source, Stick,
    keycode_from_name, scancode_from_name,
};

use crate::parse::Entry;
use crate::schema::{ContentKind, Field, FieldType, Schema};
use crate::value::{Value, ValueKind};

/// The kind's name.
pub const BINDINGS_KIND: &str = "bindings";

fn tuning() -> Vec<Field> {
    vec![
        Field::optional("dead_zone", FieldType::Float),
        Field::optional("curve", FieldType::Text),
        Field::optional("press", FieldType::Float),
        Field::optional("release", FieldType::Float),
    ]
}

fn schema() -> Schema {
    let text = |n: &str| Field::optional(n, FieldType::Text);
    let mut km = vec![
        text("key"),
        text("match"),
        text("position"),
        Field::optional(
            "keys",
            FieldType::Table(Schema::new(
                ["up", "down", "left", "right", "negative", "positive"]
                    .iter()
                    .map(|n| text(n))
                    .collect(),
            )),
        ),
        text("mouse_button"),
        text("wheel"),
        Field::optional("mouse_motion", FieldType::Bool),
    ];
    km.extend(tuning());
    let mut pad = vec![
        text("button"),
        text("trigger"),
        text("stick"),
        Field::optional("dpad", FieldType::Bool),
        text("axis"),
        text("direction"),
    ];
    pad.extend(tuning());
    let int = |n: &str| Field::optional(n, FieldType::Int);
    let mut joy = vec![
        text("guid"),
        int("axis"),
        int("button"),
        int("hat"),
        text("direction"),
    ];
    joy.extend(tuning());
    let list =
        |fields: Vec<Field>| FieldType::List(Box::new(FieldType::Table(Schema::new(fields))));
    Schema::new(vec![Field::required(
        "actions",
        FieldType::Map(Box::new(FieldType::Table(Schema::new(vec![
            Field::optional("keyboard_mouse", list(km)),
            Field::optional("gamepad", list(pad)),
            Field::optional("joystick", list(joy)),
        ])))),
    )])
}

/// The `bindings` kind, checked against the game's registered actions.
pub fn bindings_kind(registry: Arc<ActionRegistry>) -> ContentKind {
    ContentKind {
        name: BINDINGS_KIND.to_owned(),
        schema: schema(),
        cook_version: 1,
        check: Some(Arc::new(move |entry| check(entry, &registry))),
    }
}

/// Gamepad buttons by SDL's standard layout names.
pub(crate) const GAMEPAD_BUTTONS: [(&str, GamepadButton); 20] = [
    ("south", GamepadButton::South),
    ("east", GamepadButton::East),
    ("west", GamepadButton::West),
    ("north", GamepadButton::North),
    ("back", GamepadButton::Back),
    ("guide", GamepadButton::Guide),
    ("start", GamepadButton::Start),
    ("left_stick", GamepadButton::LeftStick),
    ("right_stick", GamepadButton::RightStick),
    ("left_shoulder", GamepadButton::LeftShoulder),
    ("right_shoulder", GamepadButton::RightShoulder),
    ("dpad_up", GamepadButton::DpadUp),
    ("dpad_down", GamepadButton::DpadDown),
    ("dpad_left", GamepadButton::DpadLeft),
    ("dpad_right", GamepadButton::DpadRight),
    ("misc1", GamepadButton::Misc1),
    ("right_paddle1", GamepadButton::RightPaddle1),
    ("left_paddle1", GamepadButton::LeftPaddle1),
    ("right_paddle2", GamepadButton::RightPaddle2),
    ("left_paddle2", GamepadButton::LeftPaddle2),
];

pub(crate) const DEVICES: [(&str, DeviceType); 3] = [
    ("keyboard_mouse", DeviceType::KeyboardMouse),
    ("gamepad", DeviceType::Gamepad),
    ("joystick", DeviceType::Joystick),
];

fn str_of<'a>(t: &'a Value, key: &str) -> Option<&'a str> {
    t.get(key).and_then(Value::as_str)
}

fn direction(name: &str) -> Result<Direction, String> {
    match name {
        "up" => Ok(Direction::Up),
        "down" => Ok(Direction::Down),
        "left" => Ok(Direction::Left),
        "right" => Ok(Direction::Right),
        _ => Err(format!("unknown direction `{name}`")),
    }
}

fn key_match(name: &str, by: Option<&str>, position: Option<&str>) -> Result<KeyMatch, String> {
    let scancode =
        |n: &str| scancode_from_name(n).ok_or_else(|| format!("unknown key position `{n}`"));
    match by.unwrap_or("position") {
        "position" => Ok(KeyMatch::Position(scancode(name)?)),
        "label" => Ok(KeyMatch::Label {
            keycode: keycode_from_name(name)
                .ok_or_else(|| format!("unknown key label `{name}`"))?,
            fallback: scancode(position.ok_or("a label binding needs a fallback `position`")?)?,
        }),
        other => Err(format!("`match` is `position` or `label`, not `{other}`")),
    }
}

/// One binding of a device type's list.
pub(crate) fn binding(device: DeviceType, t: &Value) -> Result<Binding, String> {
    let sources: &[&str] = match device {
        DeviceType::KeyboardMouse => &["key", "keys", "mouse_button", "wheel", "mouse_motion"],
        DeviceType::Gamepad => &["button", "trigger", "stick", "dpad", "axis"],
        DeviceType::Joystick => &["axis", "button", "hat"],
    };
    let named: Vec<&str> = sources
        .iter()
        .copied()
        .filter(|k| t.get(k).is_some())
        .collect();
    if named.len() > 1 {
        return Err(format!(
            "a binding names {}: key combinations aren't supported, so a binding is one source",
            named.join(" and ")
        ));
    }
    let Some(source) = named.first().copied() else {
        return Err("a binding names no source".to_owned());
    };
    let by = str_of(t, "match");
    let source = match (device, source) {
        (DeviceType::KeyboardMouse, "key") => Source::Input(Input::Key(key_match(
            str_of(t, "key").unwrap_or(""),
            by,
            str_of(t, "position"),
        )?)),
        (DeviceType::KeyboardMouse, "keys") => {
            let keys = t.get("keys").ok_or("no keys")?;
            let k = |n: &str| -> Result<Option<KeyMatch>, String> {
                str_of(keys, n)
                    .map(|name| key_match(name, by, Some(name)))
                    .transpose()
            };
            match (k("up")?, k("down")?, k("left")?, k("right")?, k("negative")?, k("positive")?) {
                (Some(up), Some(down), Some(left), Some(right), None, None) => Source::KeyVector { up, down, left, right },
                (None, None, None, None, negative, Some(positive)) => Source::KeyAxis { negative, positive },
                _ => return Err("`keys` holds `up`, `down`, `left`, and `right`, or `positive` and an optional `negative`".to_owned()),
            }
        }
        (DeviceType::KeyboardMouse, "mouse_button") => {
            Source::Input(Input::MouseButton(match str_of(t, "mouse_button") {
                Some("left") => MouseButton::Left,
                Some("right") => MouseButton::Right,
                Some("middle") => MouseButton::Middle,
                Some("x1") => MouseButton::X1,
                Some("x2") => MouseButton::X2,
                other => return Err(format!("unknown mouse button `{}`", other.unwrap_or(""))),
            }))
        }
        (DeviceType::KeyboardMouse, "wheel") => Source::Input(match str_of(t, "wheel") {
            Some("up") => Input::WheelUp,
            Some("down") => Input::WheelDown,
            Some("x" | "y") => Input::Wheel,
            other => return Err(format!("unknown wheel input `{}`", other.unwrap_or(""))),
        }),
        (DeviceType::KeyboardMouse, _) => Source::Input(Input::MouseMotion),
        (DeviceType::Gamepad, "button") => {
            let name = str_of(t, "button").unwrap_or("");
            let b = GAMEPAD_BUTTONS
                .iter()
                .find(|(n, _)| *n == name)
                .map(|&(_, b)| b)
                .ok_or_else(|| format!("unknown gamepad button `{name}`"))?;
            Source::Input(Input::GamepadButton(b))
        }
        (DeviceType::Gamepad, "trigger") => {
            Source::Input(Input::GamepadAxis(match str_of(t, "trigger") {
                Some("left") => GamepadAxis::LeftTrigger,
                Some("right") => GamepadAxis::RightTrigger,
                other => return Err(format!("unknown trigger `{}`", other.unwrap_or(""))),
            }))
        }
        (DeviceType::Gamepad, "stick") => {
            let stick = match str_of(t, "stick") {
                Some("left") => Stick::Left,
                Some("right") => Stick::Right,
                other => return Err(format!("unknown stick `{}`", other.unwrap_or(""))),
            };
            match str_of(t, "direction") {
                Some(d) => Source::Input(Input::GamepadStickDirection(stick, direction(d)?)),
                None => Source::Input(Input::GamepadStick(stick)),
            }
        }
        (DeviceType::Gamepad, "dpad") => match t.get("dpad").map(|v| &v.kind) {
            Some(ValueKind::Bool(true)) => Source::Input(Input::GamepadDpad),
            _ => {
                return Err(
                    "`dpad` is `true`: the d-pad's four directions drive a 2D axis".to_owned(),
                );
            }
        },
        (DeviceType::Gamepad, _) => Source::Input(Input::GamepadAxis(match str_of(t, "axis") {
            Some("left_x") => GamepadAxis::LeftX,
            Some("left_y") => GamepadAxis::LeftY,
            Some("right_x") => GamepadAxis::RightX,
            Some("right_y") => GamepadAxis::RightY,
            other => return Err(format!("unknown axis `{}`", other.unwrap_or(""))),
        })),
        (DeviceType::Joystick, src) => {
            let guid_text = str_of(t, "guid").ok_or("a joystick binding needs a `guid`")?;
            let mut guid = [0u8; 16];
            if guid_text.len() != 32 {
                return Err(format!("the GUID `{guid_text}` isn't 32 hex digits"));
            }
            for (i, byte) in guid.iter_mut().enumerate() {
                *byte = guid_text
                    .get(2 * i..2 * i + 2)
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
                    .ok_or_else(|| format!("the GUID `{guid_text}` isn't 32 hex digits"))?;
            }
            let guid = JoystickGuid(guid);
            let index = match t.get(src).map(|v| &v.kind) {
                Some(ValueKind::Int(i)) if (0..=255).contains(i) => *i as u8,
                _ => return Err(format!("`{src}` is an index from 0 to 255")),
            };
            Source::Input(match src {
                "axis" => Input::JoystickAxis { guid, index },
                "button" => Input::JoystickButton { guid, index },
                _ => Input::JoystickHat {
                    guid,
                    index,
                    direction: direction(
                        str_of(t, "direction").ok_or("a hat binding needs a `direction`")?,
                    )?,
                },
            })
        }
    };
    let mut b = Binding::new(source);
    let float = |key: &str, default: f32| -> Result<f32, String> {
        match t.get(key).map(|v| &v.kind) {
            None => Ok(default),
            Some(ValueKind::Float(f)) if (0.0..=1.0).contains(f) => Ok(*f as f32),
            Some(ValueKind::Int(i)) if (0..=1).contains(i) => Ok(*i as f32),
            Some(_) => Err(format!("`{key}` is a number from 0 to 1")),
        }
    };
    b.dead_zone = float("dead_zone", Binding::DEFAULT_DEAD_ZONE)?;
    b.press = float("press", Binding::DEFAULT_PRESS)?;
    b.release = float("release", Binding::DEFAULT_RELEASE)?;
    b.curve = match str_of(t, "curve") {
        None | Some("linear") => Curve::Linear,
        Some("squared") => Curve::Squared,
        Some(other) => return Err(format!("`curve` is `linear` or `squared`, not `{other}`")),
    };
    Ok(b)
}

/// One entry's bindings, with each problem at its offset in the file.
struct Parsed {
    bindings: Bindings,
    problems: Vec<(usize, String)>,
    /// Each action the entry binds, with the offset of its key.
    places: Vec<(ActionId, usize)>,
}

fn parse_entry(entry: &Entry, registry: &ActionRegistry) -> Parsed {
    let mut out = Bindings::new(registry);
    let mut problems = Vec::new();
    let mut places = Vec::new();
    let Some(set) = registry.set(&entry.id) else {
        let at = entry
            .fields
            .get("id")
            .map_or(entry.fields.span.start, |v| v.span.start);
        problems.push((at, format!("no action set `{}` is registered", entry.id)));
        return Parsed {
            bindings: out,
            problems,
            places,
        };
    };
    let Some(Value {
        kind: ValueKind::Table(actions),
        ..
    }) = entry.fields.get("actions")
    else {
        return Parsed {
            bindings: out,
            problems,
            places,
        };
    };
    for (name, key_span, devices) in actions {
        let Some(action) = registry.action(set, name) else {
            problems.push((
                key_span.start,
                format!("the set `{}` has no action `{name}`", entry.id),
            ));
            continue;
        };
        places.push((action, key_span.start));
        for (field, device) in DEVICES {
            let Some(Value {
                kind: ValueKind::Array(list),
                span,
            }) = devices.get(field)
            else {
                continue;
            };
            if list.len() > 2 {
                problems.push((
                    span.start,
                    format!("`{name}` has more than two {field} bindings"),
                ));
                continue;
            }
            for (slot, t) in [Slot::Primary, Slot::Secondary].into_iter().zip(list) {
                match binding(device, t) {
                    Ok(b) => out.set_in(action, device, slot, Some(b)),
                    Err(e) => problems.push((t.span.start, format!("`{name}`: {e}"))),
                }
            }
        }
    }
    Parsed {
        bindings: out,
        problems,
        places,
    }
}

fn check(entry: &Entry, registry: &ActionRegistry) -> Vec<(usize, String)> {
    let Parsed {
        bindings,
        mut problems,
        places,
    } = parse_entry(entry, registry);
    if problems.is_empty()
        && let Err(errors) = bindings.check(registry)
    {
        for e in errors {
            let action = match &e {
                BindingError::TooMany { action, .. }
                | BindingError::WrongDevice { action }
                | BindingError::WrongType { action }
                | BindingError::Combination { action }
                | BindingError::TwoKeysOnPositiveAxis { action } => action.clone(),
                BindingError::Conflict { second, .. } => second.clone(),
            };
            let at = places
                .iter()
                .find(|(a, _)| registry.action_name(*a) == action)
                .map_or(entry.fields.span.start, |(_, at)| *at);
            problems.push((at, e.to_string()));
        }
    }
    problems
}

/// The default bindings of all valid `bindings` entries.
pub fn collect_bindings<'a>(
    entries: impl IntoIterator<Item = &'a Entry>,
    registry: &ActionRegistry,
) -> Bindings {
    let mut all = Bindings::new(registry);
    for entry in entries.into_iter().filter(|e| e.kind == BINDINGS_KIND) {
        let Parsed {
            bindings: b,
            places,
            ..
        } = parse_entry(entry, registry);
        for (action, _) in places {
            for device in DeviceType::ALL {
                for slot in [Slot::Primary, Slot::Secondary] {
                    all.set_in(
                        action,
                        device,
                        slot,
                        b.of(action).get(device, slot).copied(),
                    );
                }
            }
        }
    }
    all
}

#[cfg(test)]
mod tests;
