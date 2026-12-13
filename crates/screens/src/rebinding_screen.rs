//! The engine's rebinding screen (ENG-UI, Default screens, Rebinding): the actions of each
//! rebindable set with a primary and a secondary binding per device type, listening for the
//! next pressed input, the conflict screen that swaps or cancels, and resetting. Text is
//! shown by its text key in the current language (ENG-LOC-001), and a binding by its
//! input's name until input prompts show glyphs.

use mudwright_content::{Arg, Number};
use mudwright_platform::{
    ActionId, ActionSetId, AxisRange, Binding, DeviceType, Input, KeyMatch, Scancode, Slot, Source,
    ValueType, scancode_name,
};
use mudwright_ui::{Decl, Key, Length, Screen, WidgetId};

use crate::rebinding::{BindingRequest, Pressed, Rebinding};
use crate::stack::{ScreenCode, ScreenCx, ScreenDecl, Screens};
use crate::texts::ShownTexts;

/// The rebinding screen's name.
pub const REBINDING_SCREEN: &str = "rebinding";

/// The name of the screen that reports a conflict and offers to swap or cancel.
pub const CONFLICT_SCREEN: &str = "rebinding_conflict";

const TITLE: &str = "text.bindings_title";
const BACK_TEXT: &str = "text.bindings_back";
const RESET_TEXT: &str = "text.bindings_reset";
const RESET_ALL_TEXT: &str = "text.bindings_reset_all";
const UNBOUND: &str = "text.bindings_unbound";
const LISTENING: &str = "text.bindings_listening";
const CONFLICT_TITLE: &str = "text.bindings_conflict";
const SWAP_TEXT: &str = "text.bindings_swap";
const CANCEL_TEXT: &str = "text.bindings_cancel";

const BODY: Key = Key::Name("body");
const RESET: Key = Key::Name("reset");
const FOOTER: Key = Key::Name("footer");
const RESET_ALL: Key = Key::Name("reset_all");
const BACK: Key = Key::Name("back");
const BUTTONS: Key = Key::Name("buttons");
const SWAP: Key = Key::Name("swap");
const CANCEL: Key = Key::Name("cancel");

const SLOTS: [Slot; 2] = [Slot::Primary, Slot::Secondary];

/// Registers the rebinding screen and its conflict screen: modal screens that enable `sets`
/// while open.
pub fn register_rebinding_screens(screens: &mut Screens, sets: &[ActionSetId]) {
    let decl = ScreenDecl::modal().sets(sets.to_vec());
    screens.register(REBINDING_SCREEN, decl.clone(), RebindingScreen::default());
    screens.register(CONFLICT_SCREEN, decl, ConflictScreen);
}

/// The text key of an action set's heading: `text.bindings_` and the set's name.
pub fn set_key(set: &str) -> String {
    format!("text.bindings_{set}")
}

/// The text key of an action: its set's key, a dot, and the action's name.
pub fn action_key(set: &str, action: &str) -> String {
    format!("{}.{action}", set_key(set))
}

/// The ID of the button that shows one binding slot of an action.
pub fn binding_slot(set: &str, action: &str, device: DeviceType, slot: Slot) -> WidgetId {
    let row = WidgetId::root(REBINDING_SCREEN)
        .child(BODY)
        .child(Key::text(set))
        .child(Key::text(action));
    row.child(slot_key(device, slot))
}

fn slot_key(device: DeviceType, slot: Slot) -> Key {
    Key::Name(match (device, slot) {
        (DeviceType::KeyboardMouse, Slot::Primary) => "keyboard_mouse_primary",
        (DeviceType::KeyboardMouse, Slot::Secondary) => "keyboard_mouse_secondary",
        (DeviceType::Gamepad, Slot::Primary) => "gamepad_primary",
        (DeviceType::Gamepad, Slot::Secondary) => "gamepad_secondary",
        (DeviceType::Joystick, Slot::Primary) => "joystick_primary",
        (DeviceType::Joystick, Slot::Secondary) => "joystick_secondary",
    })
}

/// The text a binding shows: SDL's names of its keys, which aren't messages (ENG-LOC-001),
/// and the messages that name other inputs and join several keys.
pub fn binding_text(t: ShownTexts<'_>, binding: &Binding) -> String {
    let key = |m: KeyMatch| {
        let code = |s: Scancode| Arg::Number(Number::Int(s.0.into()));
        match m {
            KeyMatch::Position(s) => scancode_name(s)
                .unwrap_or_else(|| t.engine_with("text.input_key", &[("code", code(s))])),
            KeyMatch::Label { keycode, fallback } => char::from_u32(keycode.0)
                .filter(|c| !c.is_control())
                .map(|c| c.to_uppercase().to_string())
                .or_else(|| scancode_name(fallback))
                .unwrap_or_else(|| t.engine_with("text.input_key", &[("code", code(fallback))])),
        }
    };
    match binding.source {
        Source::Input(Input::Key(m)) => key(m),
        Source::Input(input) => input_text(t, input),
        Source::KeyAxis {
            negative: Some(negative),
            positive,
        } => {
            let (n, p) = (key(negative), key(positive));
            let passed = [("negative", Arg::Text(&n)), ("positive", Arg::Text(&p))];
            t.engine_with("text.input_key_pair", &passed)
        }
        Source::KeyAxis {
            negative: None,
            positive,
        } => key(positive),
        Source::KeyVector {
            up,
            down,
            left,
            right,
        } => {
            let [u, l, d, r] = [up, left, down, right].map(key);
            let passed = [
                ("up", Arg::Text(&u)),
                ("left", Arg::Text(&l)),
                ("down", Arg::Text(&d)),
                ("right", Arg::Text(&r)),
            ];
            t.engine_with("text.input_keys", &passed)
        }
    }
}

/// The lowercase name of a variant, as the input names' text keys end in it.
fn variant(value: impl std::fmt::Debug) -> String {
    format!("{value:?}").to_lowercase()
}

fn input_text(t: ShownTexts<'_>, input: Input) -> String {
    let index = |i: u8| Arg::Number(Number::Int(i.into()));
    let direction = |d| t.engine(&format!("text.input_direction_{}", variant(d)));
    match input {
        Input::Key(_) => String::new(),
        Input::MouseButton(b) => t.engine(&format!("text.input_mouse_{}", variant(b))),
        Input::WheelUp => t.engine("text.input_wheel_up"),
        Input::WheelDown => t.engine("text.input_wheel_down"),
        Input::MouseMotion => t.engine("text.input_mouse_motion"),
        Input::Wheel => t.engine("text.input_wheel"),
        Input::GamepadButton(b) => t.engine(&format!("text.input_button_{}", variant(b))),
        Input::GamepadAxis(a) => t.engine(&format!("text.input_axis_{}", variant(a))),
        Input::GamepadStick(s) => t.engine(&format!("text.input_stick_{}", variant(s))),
        Input::GamepadStickDirection(s, d) => {
            let stick = t.engine(&format!("text.input_stick_{}", variant(s)));
            let d = direction(d);
            let passed = [("stick", Arg::Text(&stick)), ("direction", Arg::Text(&d))];
            t.engine_with("text.input_stick_direction", &passed)
        }
        Input::GamepadDpad => t.engine("text.input_dpad"),
        Input::JoystickButton { index: i, .. } => {
            t.engine_with("text.input_joystick_button", &[("index", index(i))])
        }
        Input::JoystickAxis { index: i, .. } => {
            t.engine_with("text.input_joystick_axis", &[("index", index(i))])
        }
        Input::JoystickHat {
            index: i,
            direction: d,
            ..
        } => {
            let d = direction(d);
            let passed = [("index", index(i)), ("direction", Arg::Text(&d))];
            t.engine_with("text.input_joystick_hat", &passed)
        }
    }
}

/// A slot of an action.
type Target = (ActionId, DeviceType, Slot);

/// The slot the player chose, while the screen listens for its new input, and the keys of a
/// key group pressed so far.
#[derive(Debug)]
struct Listening {
    target: Target,
    keys: Vec<KeyMatch>,
}

#[derive(Debug, Default)]
struct RebindingScreen {
    listening: Option<Listening>,
}

/// The number of keys of a key group for a keyboard slot of an action of `value_type`: four
/// for a 2D axis, two for a 1D axis, and one for a 0-to-1 axis.
fn group_size(device: DeviceType, value_type: ValueType) -> Option<usize> {
    match (device, value_type) {
        (DeviceType::KeyboardMouse, ValueType::Axis2) => Some(4),
        (DeviceType::KeyboardMouse, ValueType::Axis1(AxisRange::Signed)) => Some(2),
        (DeviceType::KeyboardMouse, ValueType::Axis1(AxisRange::Positive)) => Some(1),
        _ => None,
    }
}

/// The key group of `keys`, in the order listened for: up, down, left, and right for a 2D
/// axis, and negative before positive for a 1D axis.
fn group(keys: &[KeyMatch], value_type: ValueType) -> Option<Source> {
    Some(match (value_type, keys) {
        (ValueType::Axis2, &[up, down, left, right]) => Source::KeyVector {
            up,
            down,
            left,
            right,
        },
        (ValueType::Axis1(_), &[negative, positive]) => Source::KeyAxis {
            negative: Some(negative),
            positive,
        },
        (ValueType::Axis1(_), &[positive]) => Source::KeyAxis {
            negative: None,
            positive,
        },
        _ => return None,
    })
}

impl RebindingScreen {
    /// Handles the input pressed while listening: Escape, Start, or back cancel, an input
    /// that fits the slot, or the last key of a key group, is bound or, if another binding
    /// uses it, opens the conflict screen, and any other input is ignored.
    fn take_input(&mut self, cx: &mut ScreenCx<'_>, rebinding: &Rebinding) {
        let Some(listening) = &mut self.listening else {
            return;
        };
        let (action, device, slot) = listening.target;
        if cx.back() {
            self.listening = None;
            return;
        }
        let Some(pressed) = cx.pressed() else {
            return;
        };
        if pressed.is_reserved() {
            self.listening = None;
            return;
        }
        let value_type = rebinding.registry().value_type(action);
        let current = rebinding.bindings().of(action).get(device, slot);
        let binding = match (pressed, group_size(device, value_type)) {
            // A key group is listened for key by key; a key pressed twice counts once.
            (Pressed::Key { scancode, .. }, Some(size)) => {
                let key = KeyMatch::Position(scancode);
                if !listening.keys.contains(&key) {
                    listening.keys.push(key);
                }
                if listening.keys.len() < size {
                    return;
                }
                let Some(source) = group(&listening.keys, value_type) else {
                    return;
                };
                current.map_or(Binding::new(source), |c| Binding { source, ..*c })
            }
            _ => match pressed.binding(device, value_type, current) {
                Some(b) => b,
                None => return,
            },
        };
        self.listening = None;
        if rebinding
            .conflict_for(action, device, slot, &binding)
            .is_some()
        {
            cx.open(CONFLICT_SCREEN);
        }
        cx.change_binding(BindingRequest::Bind {
            action,
            device,
            slot,
            binding,
        });
    }
}

impl ScreenCode for RebindingScreen {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, s: &mut Screen<'_>) {
        let rebinding = cx.rebinding();
        if let Some(r) = rebinding {
            self.take_input(cx, r);
        }
        let body = Decl::new()
            .key(BODY)
            .style("box")
            .gap(12.0)
            .width(Length::Units(1600.0));
        let t = cx.texts();
        s.panel(body, |s| {
            s.label(Decl::new().style("heading"), &t.engine(TITLE));
            if let Some(r) = rebinding {
                for &set in r.rebindable() {
                    self.declare_set(cx, s, r, set);
                }
            }
            s.panel(Decl::new().key(FOOTER).row().gap(16.0), |s| {
                let reset_all =
                    s.text_button(Decl::new().key(RESET_ALL), &t.engine(RESET_ALL_TEXT));
                if reset_all.activated && rebinding.is_some() {
                    self.listening = None;
                    cx.change_binding(BindingRequest::ResetAll);
                }
                if s.text_button(Decl::new().key(BACK), &t.engine(BACK_TEXT))
                    .activated
                {
                    cx.close(REBINDING_SCREEN);
                }
            });
        });
        if self.listening.is_some() {
            cx.listen();
        }
    }
}

impl RebindingScreen {
    fn declare_set(
        &mut self,
        cx: &mut ScreenCx<'_>,
        s: &mut Screen<'_>,
        rebinding: &Rebinding,
        set: ActionSetId,
    ) {
        let registry = rebinding.registry();
        let set_name = registry.set_name(set);
        let t = cx.texts();
        s.panel(Decl::new().key(Key::text(set_name)).gap(8.0), |s| {
            s.label(Decl::new().style("heading"), &t.either(&set_key(set_name)));
            for &action in registry.actions_of(set) {
                let name = registry.action_name(action);
                let row = Decl::new().key(Key::text(name)).row().gap(12.0);
                s.panel(row, |s| {
                    s.label(
                        Decl::new().grow(1.0),
                        &t.either(&action_key(set_name, name)),
                    );
                    for device in DeviceType::ALL {
                        for slot in SLOTS {
                            let target = (action, device, slot);
                            let listens =
                                self.listening.as_ref().is_some_and(|l| l.target == target);
                            let text = if listens {
                                t.engine(LISTENING)
                            } else {
                                let b = rebinding.bindings().of(action).get(device, slot);
                                b.map_or_else(|| t.engine(UNBOUND), |b| binding_text(t, b))
                            };
                            // A reserved slot can be focused but never chosen (ENG-UI-033).
                            let decl = Decl::new()
                                .key(slot_key(device, slot))
                                .width(Length::Units(180.0))
                                .disabled(rebinding.is_reserved(action, device, slot));
                            if s.text_button(decl, &text).activated {
                                self.listening = Some(Listening {
                                    target,
                                    keys: Vec::new(),
                                });
                            }
                        }
                    }
                    if s.text_button(Decl::new().key(RESET), &t.engine(RESET_TEXT))
                        .activated
                    {
                        self.listening = None;
                        cx.change_binding(BindingRequest::Reset(action));
                    }
                });
            }
        });
    }
}

/// The conflict of a new binding: the action rebound, the action already using the input,
/// and swap, where possible, and cancel. Back cancels too, and the screen closes itself once
/// no conflict waits.
struct ConflictScreen;

impl ScreenCode for ConflictScreen {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, s: &mut Screen<'_>) {
        let Some(rebinding) = cx.rebinding() else {
            cx.close(CONFLICT_SCREEN);
            return;
        };
        let Some(&conflict) = rebinding.conflict() else {
            cx.close(CONFLICT_SCREEN);
            return;
        };
        cx.handle_back();
        if cx.back() {
            cx.change_binding(BindingRequest::Cancel);
            cx.close(CONFLICT_SCREEN);
            return;
        }
        let registry = rebinding.registry();
        let set = registry.set_name(registry.set_of(conflict.action));
        let rebound = action_key(set, registry.action_name(conflict.action));
        let with = action_key(set, registry.action_name(conflict.with));
        let body = Decl::new().key(BODY).style("box").gap(16.0);
        let t = cx.texts();
        s.panel(body, |s| {
            s.label(Decl::new().style("heading"), &t.engine(CONFLICT_TITLE));
            s.label(Decl::new(), &binding_text(t, &conflict.binding));
            // Each action's label is keyed by its text key, which names it.
            s.label(Decl::new().key(Key::text(&rebound)), &t.either(&rebound));
            s.label(Decl::new().key(Key::text(&with)), &t.either(&with));
            s.panel(Decl::new().key(BUTTONS).row().gap(16.0), |s| {
                if conflict.swap.is_some()
                    && s.text_button(Decl::new().key(SWAP), &t.engine(SWAP_TEXT))
                        .activated
                {
                    cx.change_binding(BindingRequest::Swap);
                    cx.close(CONFLICT_SCREEN);
                }
                // Cancel is the default, so confirming blindly changes nothing.
                let cancel = Decl::new().key(CANCEL).default_focus();
                if s.text_button(cancel, &t.engine(CANCEL_TEXT)).activated {
                    cx.change_binding(BindingRequest::Cancel);
                    cx.close(CONFLICT_SCREEN);
                }
            });
        });
    }
}

#[cfg(test)]
mod tests;
