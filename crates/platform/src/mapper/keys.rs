//! Keyboard specifics of the mapper: key repeat, text input, and the last-used device type.

use mudwright_core::math::Vec2;

use super::{InputMapper, Owned};
use crate::action::{ActionId, ValueType};
use crate::binding::{Binding, Input, Source};
use crate::device::{DeviceEvent, DeviceType, GamepadAxis, Scancode, Stick};

/// Keys that still reach actions while text input is on (ENG-PLAT, Text input).
fn reaches_actions_during_text_input(key: Scancode) -> bool {
    matches!(
        key,
        Scancode::ESCAPE
            | Scancode::RETURN
            | Scancode::KP_ENTER
            | Scancode::TAB
            | Scancode::PAGE_UP
            | Scancode::PAGE_DOWN
            | Scancode::INSERT
            | Scancode::PRINT_SCREEN
            | Scancode::PAUSE
    ) || (Scancode::F1.0..=Scancode::F12.0).contains(&key.0)
        || is_modifier(key)
}

fn is_modifier(key: Scancode) -> bool {
    (Scancode::LEFT_CTRL.0..=Scancode::RIGHT_GUI.0).contains(&key.0)
}

impl InputMapper {
    pub(super) fn key(&mut self, scancode: Scancode, down: bool, repeat: bool) {
        if repeat {
            self.repeat(scancode);
            return;
        }
        if down {
            if self.text_input && self.field_takes(scancode) {
                self.field_keys.insert(scancode);
                return;
            }
            self.keys.insert(scancode);
            self.armed.remove(&scancode);
            if !self.replaying
                && let Some(&action) = self.owners.get(&Owned::Key(scancode))
            {
                let set = self.registry.set_of(action);
                if self.by_screen[set.index()] {
                    self.armed.insert(scancode, set);
                    if self.is_axis(action) {
                        self.frame[action.index()].steps += 1;
                    }
                }
            }
        } else {
            self.armed.remove(&scancode);
            if self.field_keys.remove(&scancode) {
                return;
            }
            self.keys.remove(&scancode);
        }
        let silent = self.replaying;
        self.update_buttons(silent);
    }

    /// Whether a key pressed now goes only to the focused text field.
    fn field_takes(&self, key: Scancode) -> bool {
        if is_modifier(key) {
            return false;
        }
        let ctrl_or_alt = [
            Scancode::LEFT_CTRL,
            Scancode::RIGHT_CTRL,
            Scancode::LEFT_ALT,
            Scancode::RIGHT_ALT,
        ]
        .iter()
        .any(|k| self.keys.contains(k));
        ctrl_or_alt || !reaches_actions_during_text_input(key)
    }

    /// An OS key repeat: a press for a repeating button, a step for a repeating axis, on
    /// screen reads only, and only if the key's press was seen while its set was enabled.
    fn repeat(&mut self, scancode: Scancode) {
        if self.field_keys.contains(&scancode) {
            return;
        }
        let Some(&set) = self.armed.get(&scancode) else {
            return;
        };
        let Some(&action) = self.owners.get(&Owned::Key(scancode)) else {
            return;
        };
        if self.registry.set_of(action) != set
            || !self.by_screen[set.index()]
            || !self.registry.repeats(action)
        {
            return;
        }
        if self.is_axis(action) {
            self.frame[action.index()].steps += 1;
        } else if self.registry.value_type(action) == ValueType::Button {
            self.frame[action.index()].repeats += 1;
        }
    }

    fn is_axis(&self, action: ActionId) -> bool {
        matches!(
            self.registry.value_type(action),
            ValueType::Axis1(_) | ValueType::Axis2
        )
    }

    /// Updates the last-used device type for an event, before the event is applied.
    pub(super) fn note_use(&mut self, event: &DeviceEvent) {
        let used = match *event {
            DeviceEvent::Key {
                down: true,
                repeat: false,
                ..
            }
            | DeviceEvent::MouseButton { down: true, .. }
            | DeviceEvent::MouseMotion { .. }
            | DeviceEvent::Wheel { .. } => Some(DeviceType::KeyboardMouse),
            DeviceEvent::GamepadButton { down: true, .. } => Some(DeviceType::Gamepad),
            DeviceEvent::GamepadAxis { pad, axis, value } => {
                let magnitude = match stick_of(axis) {
                    Some(stick) => {
                        let (x, y) = stick.axes();
                        let read = |a: GamepadAxis| {
                            if a == axis {
                                value
                            } else {
                                self.pads
                                    .iter()
                                    .find(|p| p.id == pad)
                                    .map_or(0.0, |p| p.axes[a.index()])
                            }
                        };
                        Vec2::new(read(x), read(y)).length()
                    }
                    None => value.abs(),
                };
                (magnitude > self.pad_dead_zone(axis)).then_some(DeviceType::Gamepad)
            }
            DeviceEvent::JoystickButton { down: true, .. } => Some(DeviceType::Joystick),
            DeviceEvent::JoystickHat { ref directions, .. } if !directions.is_empty() => {
                Some(DeviceType::Joystick)
            }
            DeviceEvent::JoystickAxis {
                joystick,
                index,
                value,
            } => {
                let guid = self
                    .joysticks
                    .iter()
                    .find(|j| j.id == joystick)
                    .map(|j| j.guid);
                let dead_zone = self.dead_zone_where(|input| {
                    matches!(input, Input::JoystickAxis { guid: g, index: i } if Some(g) == guid && i == index)
                });
                (value.abs() > dead_zone).then_some(DeviceType::Joystick)
            }
            _ => None,
        };
        if let Some(used) = used
            && used != self.last_used
        {
            self.last_used = used;
            self.last_used_changed = true;
        }
    }

    fn pad_dead_zone(&self, axis: GamepadAxis) -> f32 {
        let stick = stick_of(axis);
        self.dead_zone_where(|input| match input {
            Input::GamepadAxis(a) => a == axis,
            Input::GamepadStick(s) | Input::GamepadStickDirection(s, _) => Some(s) == stick,
            _ => false,
        })
    }

    /// The dead zone of the first binding whose input matches, or the default for an axis
    /// no binding tunes.
    fn dead_zone_where(&self, matches: impl Fn(Input) -> bool) -> f32 {
        self.bindings
            .actions
            .iter()
            .flat_map(|a| a.iter())
            .find_map(|(_, b)| match b.source {
                Source::Input(input) if matches(input) => Some(b.dead_zone),
                _ => None,
            })
            .unwrap_or(Binding::DEFAULT_DEAD_ZONE)
    }
}

fn stick_of(axis: GamepadAxis) -> Option<Stick> {
    match axis {
        GamepadAxis::LeftX | GamepadAxis::LeftY => Some(Stick::Left),
        GamepadAxis::RightX | GamepadAxis::RightY => Some(Stick::Right),
        GamepadAxis::LeftTrigger | GamepadAxis::RightTrigger => None,
    }
}
