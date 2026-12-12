//! The player's binding overrides as the settings file stores them (ENG-UI, Storage): the
//! bindings table holds an `override` array, one table per overridden slot in the order they
//! apply, and a `tuning` array. A binding is written with the fields of the `bindings` content
//! kind (ENG-DATA, Default bindings), so both read the same.

use mudwright_platform::{
    Binding, Curve, DeviceType, Direction, GamepadAxis, Input, KeyMatch, MouseButton, Override,
    OverrideValue, Overrides, Slot, Source, Stick, Tuning, TuningOverride, keycode_name,
    scancode_name,
};
use toml::{Table, Value};

use crate::bindings::{DEVICES, GAMEPAD_BUTTONS, binding};
use crate::value::{Value as Field, ValueKind};

/// The array of binding overrides in the bindings table.
const OVERRIDE: &str = "override";
/// The array of tuning overrides in the bindings table.
const TUNING: &str = "tuning";

/// The bindings table of `overrides`, for the settings file.
pub fn overrides_to_toml(overrides: &Overrides) -> Table {
    let mut out = Table::new();
    let list: Vec<Value> = overrides
        .bindings
        .iter()
        .filter_map(|o| {
            let mut t = Table::new();
            t.insert("set".into(), o.set.clone().into());
            t.insert("action".into(), o.action.clone().into());
            t.insert("device".into(), device_name(o.device).into());
            let slot = match o.slot {
                Slot::Primary => "primary",
                Slot::Secondary => "secondary",
            };
            t.insert("slot".into(), slot.into());
            match o.value {
                OverrideValue::Bound(b) => {
                    t.insert("binding".into(), Value::Table(binding_table(&b)?));
                }
                OverrideValue::Unbound => {
                    t.insert("unbound".into(), true.into());
                }
            }
            Some(Value::Table(t))
        })
        .collect();
    if !list.is_empty() {
        out.insert(OVERRIDE.into(), Value::Array(list));
    }
    let tuning: Vec<Value> = overrides
        .tuning
        .iter()
        .map(|o| {
            let mut t = Table::new();
            t.insert("set".into(), o.set.clone().into());
            t.insert("action".into(), o.action.clone().into());
            t.insert("sensitivity".into(), f64::from(o.tuning.sensitivity).into());
            t.insert("invert_x".into(), o.tuning.invert_x.into());
            t.insert("invert_y".into(), o.tuning.invert_y.into());
            Value::Table(t)
        })
        .collect();
    if !tuning.is_empty() {
        out.insert(TUNING.into(), Value::Array(tuning));
    }
    out
}

/// The overrides a settings file's bindings table holds. An override that can't be read is
/// dropped with a warning; the others load (ENG-UI, Storage).
pub fn overrides_from_toml(table: &Table) -> (Overrides, Vec<String>) {
    let mut out = Overrides::new();
    let mut warnings = Vec::new();
    for key in table.keys() {
        if key != OVERRIDE && key != TUNING {
            warnings.push(format!("unknown binding overrides field `{key}` dropped"));
        }
    }
    for (i, v) in array(table, OVERRIDE).iter().enumerate() {
        match read_override(v) {
            Ok(o) => out.bindings.push(o),
            Err(e) => warnings.push(format!("binding override {} dropped: {e}", i + 1)),
        }
    }
    for (i, v) in array(table, TUNING).iter().enumerate() {
        match read_tuning(v) {
            Ok(o) => out.tuning.push(o),
            Err(e) => warnings.push(format!("tuning override {} dropped: {e}", i + 1)),
        }
    }
    (out, warnings)
}

fn array<'a>(table: &'a Table, key: &str) -> &'a [Value] {
    table
        .get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn text<'a>(t: &'a Table, key: &str) -> Result<&'a str, String> {
    t.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("`{key}` isn't set"))
}

fn read_override(v: &Value) -> Result<Override, String> {
    let t = v.as_table().ok_or("it isn't a table")?;
    let (set, action) = (text(t, "set")?, text(t, "action")?);
    let device_text = text(t, "device")?;
    let device = DEVICES
        .iter()
        .find(|(n, _)| *n == device_text)
        .map(|&(_, d)| d)
        .ok_or_else(|| format!("unknown device type `{device_text}`"))?;
    let slot = match text(t, "slot")? {
        "primary" => Slot::Primary,
        "secondary" => Slot::Secondary,
        other => return Err(format!("unknown slot `{other}`")),
    };
    let value = match (t.get("binding"), t.get("unbound").and_then(Value::as_bool)) {
        (Some(b), None | Some(false)) => {
            let b = binding(device, &field(b))?;
            if b.source.device_type() != device {
                return Err(format!("the binding isn't one of `{device_text}`"));
            }
            OverrideValue::Bound(b)
        }
        (None, Some(true)) => OverrideValue::Unbound,
        _ => return Err("it needs either `binding` or `unbound = true`".to_owned()),
    };
    Ok(Override {
        set: set.to_owned(),
        action: action.to_owned(),
        device,
        slot,
        value,
    })
}

fn read_tuning(v: &Value) -> Result<TuningOverride, String> {
    let t = v.as_table().ok_or("it isn't a table")?;
    let sensitivity = match t.get("sensitivity") {
        None => 1.0,
        Some(Value::Float(f)) => *f,
        Some(Value::Integer(i)) => *i as f64,
        Some(_) => return Err("`sensitivity` isn't a number".to_owned()),
    } as f32;
    if !(Tuning::MIN_SENSITIVITY..=Tuning::MAX_SENSITIVITY).contains(&sensitivity) {
        return Err(format!(
            "the sensitivity {sensitivity} isn't from 0.1 to 10"
        ));
    }
    let flag = |k: &str| t.get(k).and_then(Value::as_bool).unwrap_or(false);
    Ok(TuningOverride {
        set: text(t, "set")?.to_owned(),
        action: text(t, "action")?.to_owned(),
        tuning: Tuning {
            sensitivity,
            invert_x: flag("invert_x"),
            invert_y: flag("invert_y"),
        },
    })
}

/// A TOML value as the content parser's field tree, without spans.
fn field(v: &Value) -> Field {
    let kind = match v {
        Value::String(s) => ValueKind::String(s.clone()),
        Value::Integer(i) => ValueKind::Int(*i),
        Value::Float(f) => ValueKind::Float(*f),
        Value::Boolean(b) => ValueKind::Bool(*b),
        Value::Datetime(d) => ValueKind::Datetime(d.to_string()),
        Value::Array(a) => ValueKind::Array(a.iter().map(field).collect()),
        Value::Table(t) => {
            ValueKind::Table(t.iter().map(|(k, v)| (k.clone(), 0..0, field(v))).collect())
        }
    };
    Field { kind, span: 0..0 }
}

fn device_name(device: DeviceType) -> &'static str {
    DEVICES
        .iter()
        .find(|&&(_, d)| d == device)
        .map_or("keyboard_mouse", |&(n, _)| n)
}

fn direction_name(d: Direction) -> &'static str {
    match d {
        Direction::Up => "up",
        Direction::Down => "down",
        Direction::Left => "left",
        Direction::Right => "right",
    }
}

fn stick_name(s: Stick) -> &'static str {
    match s {
        Stick::Left => "left",
        Stick::Right => "right",
    }
}

/// A key's name and its `match` fields; `None` for a key SDL has no name for.
fn key_fields(k: KeyMatch) -> Option<(String, &'static str, Option<String>)> {
    match k {
        KeyMatch::Position(s) => Some((scancode_name(s)?, "position", None)),
        KeyMatch::Label { keycode, fallback } => Some((
            keycode_name(keycode)?,
            "label",
            Some(scancode_name(fallback)?),
        )),
    }
}

/// A binding in the fields of the `bindings` content kind; `None` for a key SDL has no
/// name for, which no binding read from a file or a key press holds.
fn binding_table(b: &Binding) -> Option<Table> {
    let mut t = Table::new();
    let mut put = |k: &str, v: Value| {
        t.insert(k.to_owned(), v);
    };
    match b.source {
        Source::Input(Input::Key(k)) => {
            let (name, by, position) = key_fields(k)?;
            put("key", name.into());
            put("match", by.into());
            if let Some(p) = position {
                put("position", p.into());
            }
        }
        Source::KeyAxis { negative, positive } => {
            let mut keys = Table::new();
            let (name, by, _) = key_fields(positive)?;
            keys.insert("positive".into(), name.into());
            if let Some(n) = negative {
                keys.insert("negative".into(), key_fields(n)?.0.into());
            }
            put("keys", Value::Table(keys));
            put("match", by.into());
        }
        Source::KeyVector {
            up,
            down,
            left,
            right,
        } => {
            let mut keys = Table::new();
            let mut by = "position";
            for (n, k) in [("up", up), ("down", down), ("left", left), ("right", right)] {
                let (name, b, _) = key_fields(k)?;
                by = b;
                keys.insert(n.into(), name.into());
            }
            put("keys", Value::Table(keys));
            put("match", by.into());
        }
        Source::Input(Input::MouseButton(m)) => {
            let name = match m {
                MouseButton::Left => "left",
                MouseButton::Right => "right",
                MouseButton::Middle => "middle",
                MouseButton::X1 => "x1",
                MouseButton::X2 => "x2",
            };
            put("mouse_button", name.into());
        }
        Source::Input(Input::WheelUp) => put("wheel", "up".into()),
        Source::Input(Input::WheelDown) => put("wheel", "down".into()),
        Source::Input(Input::Wheel) => put("wheel", "y".into()),
        Source::Input(Input::MouseMotion) => put("mouse_motion", true.into()),
        Source::Input(Input::GamepadButton(g)) => {
            let name = GAMEPAD_BUTTONS
                .iter()
                .find(|&&(_, b)| b == g)
                .map_or("south", |&(n, _)| n);
            put("button", name.into());
        }
        Source::Input(Input::GamepadAxis(a)) => {
            let (key, name) = match a {
                GamepadAxis::LeftTrigger => ("trigger", "left"),
                GamepadAxis::RightTrigger => ("trigger", "right"),
                GamepadAxis::LeftX => ("axis", "left_x"),
                GamepadAxis::LeftY => ("axis", "left_y"),
                GamepadAxis::RightX => ("axis", "right_x"),
                GamepadAxis::RightY => ("axis", "right_y"),
            };
            put(key, name.into());
        }
        Source::Input(Input::GamepadStick(s)) => put("stick", stick_name(s).into()),
        Source::Input(Input::GamepadDpad) => put("dpad", true.into()),
        Source::Input(Input::GamepadStickDirection(s, d)) => {
            put("stick", stick_name(s).into());
            put("direction", direction_name(d).into());
        }
        Source::Input(
            Input::JoystickButton { guid, index }
            | Input::JoystickAxis { guid, index }
            | Input::JoystickHat { guid, index, .. },
        ) => {
            let hex: String = guid.0.iter().map(|b| format!("{b:02x}")).collect();
            put("guid", hex.into());
            let key = match b.source {
                Source::Input(Input::JoystickButton { .. }) => "button",
                Source::Input(Input::JoystickAxis { .. }) => "axis",
                _ => "hat",
            };
            put(key, i64::from(index).into());
            if let Source::Input(Input::JoystickHat { direction, .. }) = b.source {
                put("direction", direction_name(direction).into());
            }
        }
    }
    let float = |f: f32| Value::Float((f64::from(f) * 1e4).round() / 1e4);
    put("dead_zone", float(b.dead_zone));
    put("press", float(b.press));
    put("release", float(b.release));
    let curve = match b.curve {
        Curve::Linear => "linear",
        Curve::Squared => "squared",
    };
    put("curve", curve.into());
    Some(t)
}

#[cfg(test)]
mod tests;
