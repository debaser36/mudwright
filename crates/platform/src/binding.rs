//! Binding types and their validation (ENG-PLAT, Default bindings and overrides). The
//! content crate parses default bindings into these types; validation errors name sets and
//! actions, and the content crate adds the file and line.

use std::fmt;

use crate::action::{ActionId, ActionRegistry, ActionSetId, AxisRange, ValueType};
use crate::device::{
    DeviceType, Direction, GamepadAxis, GamepadButton, JoystickGuid, Keycode, MouseButton,
    Scancode, Stick,
};

/// How a keyboard binding matches its key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyMatch {
    /// By the physical key position.
    Position(Scancode),
    /// By the label the layout gives the key, falling back to `fallback` when the layout has
    /// no key with that label.
    Label {
        keycode: Keycode,
        fallback: Scancode,
    },
}

/// A single device input a binding can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Input {
    /// A key.
    Key(KeyMatch),
    /// A mouse button.
    MouseButton(MouseButton),
    /// One whole wheel step up, as a press and a release.
    WheelUp,
    /// One whole wheel step down, as a press and a release.
    WheelDown,
    /// Mouse motion during capture, as a 2D delta.
    MouseMotion,
    /// Wheel motion in steps, as a 2D delta.
    Wheel,
    /// A gamepad button, on any gamepad.
    GamepadButton(GamepadButton),
    /// One gamepad axis, on any gamepad.
    GamepadAxis(GamepadAxis),
    /// A gamepad stick as a 2D axis, on any gamepad.
    GamepadStick(Stick),
    /// One direction of a gamepad stick, bound to a button action.
    GamepadStickDirection(Stick, Direction),
    /// A gamepad's d-pad as a 2D axis, on any gamepad: its four buttons form a vector, as
    /// four keys do.
    GamepadDpad,
    /// A button of every connected joystick with the GUID.
    JoystickButton { guid: JoystickGuid, index: u8 },
    /// An axis of every connected joystick with the GUID.
    JoystickAxis { guid: JoystickGuid, index: u8 },
    /// One direction of a hat of every connected joystick with the GUID.
    JoystickHat {
        guid: JoystickGuid,
        index: u8,
        direction: Direction,
    },
}

impl Input {
    /// The device type whose binding slots hold this input.
    pub fn device_type(self) -> DeviceType {
        match self {
            Self::Key(_)
            | Self::MouseButton(_)
            | Self::WheelUp
            | Self::WheelDown
            | Self::MouseMotion
            | Self::Wheel => DeviceType::KeyboardMouse,
            Self::GamepadButton(_)
            | Self::GamepadAxis(_)
            | Self::GamepadStick(_)
            | Self::GamepadStickDirection(..)
            | Self::GamepadDpad => DeviceType::Gamepad,
            Self::JoystickButton { .. } | Self::JoystickAxis { .. } | Self::JoystickHat { .. } => {
                DeviceType::Joystick
            }
        }
    }

    /// Whether the input is analog: a stick, an axis, or a trigger.
    pub fn is_analog(self) -> bool {
        matches!(
            self,
            Self::GamepadAxis(_)
                | Self::GamepadStick(_)
                | Self::GamepadStickDirection(..)
                | Self::JoystickAxis { .. }
        )
    }
}

/// The d-pad's buttons, in the order up, down, left, right.
pub const DPAD: [GamepadButton; 4] = [
    GamepadButton::DpadUp,
    GamepadButton::DpadDown,
    GamepadButton::DpadLeft,
    GamepadButton::DpadRight,
];

/// What one binding drives its action from: a single input, or a key group for an axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    /// A single input.
    Input(Input),
    /// One or two keys driving a 1D axis: `negative` is absent for a 0-to-1 action.
    KeyAxis {
        negative: Option<KeyMatch>,
        positive: KeyMatch,
    },
    /// Four keys driving a 2D axis.
    KeyVector {
        up: KeyMatch,
        down: KeyMatch,
        left: KeyMatch,
        right: KeyMatch,
    },
}

impl Source {
    /// The device type whose slots hold this source.
    pub fn device_type(self) -> DeviceType {
        match self {
            Self::Input(input) => input.device_type(),
            Self::KeyAxis { .. } | Self::KeyVector { .. } => DeviceType::KeyboardMouse,
        }
    }

    /// The identities of the inputs the source uses, for conflict checks: a key by its
    /// position or its label, and a stick as its two axes.
    pub(crate) fn identities(self) -> Vec<InputIdentity> {
        let key = |m: KeyMatch| match m {
            KeyMatch::Position(s) => InputIdentity::Position(s),
            KeyMatch::Label { keycode, .. } => InputIdentity::Label(keycode),
        };
        match self {
            Self::Input(Input::Key(m)) => vec![key(m)],
            Self::Input(Input::GamepadStick(stick)) => {
                let (x, y) = stick.axes();
                vec![
                    InputIdentity::Other(Input::GamepadAxis(x)),
                    InputIdentity::Other(Input::GamepadAxis(y)),
                ]
            }
            Self::Input(Input::GamepadDpad) => DPAD
                .into_iter()
                .map(|b| InputIdentity::Other(Input::GamepadButton(b)))
                .collect(),
            Self::Input(input) => vec![InputIdentity::Other(input)],
            Self::KeyAxis { negative, positive } => {
                negative.into_iter().chain([positive]).map(key).collect()
            }
            Self::KeyVector {
                up,
                down,
                left,
                right,
            } => [up, down, left, right].into_iter().map(key).collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum InputIdentity {
    Position(Scancode),
    Label(Keycode),
    Other(Input),
}

/// The response curve applied to an analog magnitude after the dead zone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Curve {
    /// Unchanged.
    Linear,
    /// Squared, for finer aim near the center.
    Squared,
}

impl Curve {
    pub(crate) fn apply(self, magnitude: f32) -> f32 {
        match self {
            Self::Linear => magnitude,
            Self::Squared => magnitude * magnitude,
        }
    }
}

/// One binding: a source plus its tuning from the default bindings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Binding {
    /// What drives the action.
    pub source: Source,
    /// The dead zone, 0 to 1: radial for sticks, on the magnitude otherwise.
    pub dead_zone: f32,
    /// The response curve.
    pub curve: Curve,
    /// For an analog input bound to a button: the value at which it goes down.
    pub press: f32,
    /// For an analog input bound to a button: the value below which it goes up.
    pub release: f32,
    /// For a stick or joystick axis bound to a 0-to-1 axis: map −1..1 onto 0..1.
    pub full_range: bool,
}

impl Binding {
    /// The default dead zone of an analog binding.
    pub const DEFAULT_DEAD_ZONE: f32 = 0.15;
    /// The default press threshold.
    pub const DEFAULT_PRESS: f32 = 0.5;
    /// The default release threshold.
    pub const DEFAULT_RELEASE: f32 = 0.4;

    /// A binding with ENG-PLAT's default tuning.
    pub fn new(source: Source) -> Self {
        Self {
            source,
            dead_zone: Self::DEFAULT_DEAD_ZONE,
            curve: Curve::Linear,
            press: Self::DEFAULT_PRESS,
            release: Self::DEFAULT_RELEASE,
            full_range: false,
        }
    }

    /// A binding of a single input with the default tuning.
    pub fn input(input: Input) -> Self {
        Self::new(Source::Input(input))
    }

    /// A binding of a key matched by position.
    pub fn key(scancode: Scancode) -> Self {
        Self::input(Input::Key(KeyMatch::Position(scancode)))
    }

    /// The same binding with another dead zone.
    pub fn with_dead_zone(mut self, dead_zone: f32) -> Self {
        self.dead_zone = dead_zone;
        self
    }

    /// The same binding with another curve.
    pub fn with_curve(mut self, curve: Curve) -> Self {
        self.curve = curve;
        self
    }

    /// Whether the binding fits a slot of `device` on an action of `value_type`: the check
    /// of [`Bindings::check`] for one binding, so a key combination never fits a button.
    pub fn fits(&self, device: DeviceType, value_type: ValueType) -> bool {
        check_one(self, device, value_type, "").is_none()
    }

    /// Whether the two bindings use a common input, which within one set is a conflict.
    pub fn shares_input(&self, other: &Binding) -> bool {
        let ids = self.source.identities();
        other.source.identities().iter().any(|i| ids.contains(i))
    }
}

/// Which of an action's two bindings per device type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Slot {
    Primary,
    Secondary,
}

/// The bindings of one action: up to two per device type.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ActionBindings {
    slots: [[Option<Binding>; 2]; 3],
}

impl ActionBindings {
    /// The binding in one slot.
    pub fn get(&self, device: DeviceType, slot: Slot) -> Option<&Binding> {
        self.slots[device.index()][slot as usize].as_ref()
    }

    /// Sets or clears one slot.
    pub fn set(&mut self, device: DeviceType, slot: Slot, binding: Option<Binding>) {
        self.slots[device.index()][slot as usize] = binding;
    }

    /// The bindings in tie-breaking order: primary before secondary, then by device type.
    pub fn iter(&self) -> impl Iterator<Item = (Slot, &Binding)> {
        [Slot::Primary, Slot::Secondary]
            .into_iter()
            .flat_map(move |slot| {
                DeviceType::ALL
                    .into_iter()
                    .filter_map(move |d| self.get(d, slot).map(|b| (slot, b)))
            })
    }
}

/// A validation error of a set of bindings.
#[derive(Debug, Clone, PartialEq)]
pub enum BindingError {
    /// An action has more than two bindings for one device type.
    TooMany { action: String, device: DeviceType },
    /// A source is placed in another device type's slots.
    WrongDevice { action: String },
    /// A source doesn't fit the action's value type.
    WrongType { action: String },
    /// A source of several inputs on a button or delta action: a key combination.
    Combination { action: String },
    /// Two keys bound to a 0-to-1 axis.
    TwoKeysOnPositiveAxis { action: String },
    /// One input bound twice within a set, or in both slots of one action.
    Conflict {
        set: String,
        first: String,
        second: String,
    },
}

impl fmt::Display for BindingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooMany { action, device } => {
                write!(f, "action `{action}` has more than two {device:?} bindings")
            }
            Self::WrongDevice { action } => {
                write!(
                    f,
                    "a binding of `{action}` is in another device type's slots"
                )
            }
            Self::WrongType { action } => {
                write!(f, "a binding of `{action}` doesn't fit its value type")
            }
            Self::Combination { action } => {
                write!(f, "a binding of `{action}` is a key combination")
            }
            Self::TwoKeysOnPositiveAxis { action } => {
                write!(
                    f,
                    "`{action}` is a 0-to-1 axis and can't be bound to two keys"
                )
            }
            Self::Conflict { set, first, second } if first == second => write!(
                f,
                "in set `{set}`, one input is bound in both slots of `{first}`"
            ),
            Self::Conflict { set, first, second } => write!(
                f,
                "in set `{set}`, one input is bound to both `{first}` and `{second}`"
            ),
        }
    }
}

/// The bindings of every registered action.
#[derive(Debug, Clone, PartialEq)]
pub struct Bindings {
    pub(crate) actions: Vec<ActionBindings>,
}

impl Bindings {
    /// No bindings for any action of the registry.
    pub fn new(registry: &ActionRegistry) -> Self {
        Self {
            actions: vec![ActionBindings::default(); registry.action_count()],
        }
    }

    /// Adds the actions registered since these bindings were made, unbound.
    pub fn cover(&mut self, registry: &ActionRegistry) {
        let count = registry.action_count().max(self.actions.len());
        self.actions.resize(count, ActionBindings::default());
    }

    /// An action's bindings.
    pub fn of(&self, action: ActionId) -> &ActionBindings {
        &self.actions[action.index()]
    }

    /// Sets or clears one slot of an action.
    pub fn set(&mut self, action: ActionId, slot: Slot, binding: Option<Binding>) {
        let device = binding.map_or(DeviceType::KeyboardMouse, |b| b.source.device_type());
        self.actions[action.index()].set(device, slot, binding);
    }

    /// Sets one slot of a device type, which may differ from the source's device type; the
    /// check reports that.
    pub fn set_in(
        &mut self,
        action: ActionId,
        device: DeviceType,
        slot: Slot,
        binding: Option<Binding>,
    ) {
        self.actions[action.index()].set(device, slot, binding);
    }

    /// Binds the action's bindings for one device type from a list, as default bindings
    /// list them: the first is primary, the second secondary, and more than two is an error.
    pub fn set_list(
        &mut self,
        registry: &ActionRegistry,
        action: ActionId,
        device: DeviceType,
        list: &[Binding],
    ) -> Result<(), BindingError> {
        if list.len() > 2 {
            return Err(BindingError::TooMany {
                action: registry.action_name(action).to_owned(),
                device,
            });
        }
        let slots = [Slot::Primary, Slot::Secondary];
        for (i, slot) in slots.into_iter().enumerate() {
            self.set_in(action, device, slot, list.get(i).copied());
        }
        Ok(())
    }

    /// Checks every binding against the registry (ENG-PLAT-021, ENG-PLAT-039), returning
    /// every error found.
    pub fn check(&self, registry: &ActionRegistry) -> Result<(), Vec<BindingError>> {
        let mut errors = Vec::new();
        for set in 0..registry.set_count() {
            let set = ActionSetId(set as u32);
            let mut seen: Vec<(InputIdentity, ActionId)> = Vec::new();
            for &action in registry.actions_of(set) {
                let name = registry.action_name(action).to_owned();
                for device in DeviceType::ALL {
                    for slot in [Slot::Primary, Slot::Secondary] {
                        let Some(binding) = self.of(action).get(device, slot) else {
                            continue;
                        };
                        if let Some(e) =
                            check_one(binding, device, registry.value_type(action), &name)
                        {
                            errors.push(e);
                        }
                        for id in binding.source.identities() {
                            if let Some(&(_, other)) = seen.iter().find(|(i, _)| *i == id) {
                                errors.push(BindingError::Conflict {
                                    set: registry.set_name(set).to_owned(),
                                    first: registry.action_name(other).to_owned(),
                                    second: name.clone(),
                                });
                            } else {
                                seen.push((id, action));
                            }
                        }
                    }
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// The conflicts that binding `binding` to `action` would cause in its set, as the
    /// rebinding screen reports them: the names of the actions already using one of its
    /// inputs, `action` itself included when its other slot does.
    pub fn conflicts(
        &self,
        registry: &ActionRegistry,
        action: ActionId,
        slot: Slot,
        binding: &Binding,
    ) -> Vec<ActionId> {
        let ids = binding.source.identities();
        let device = binding.source.device_type();
        let mut out = Vec::new();
        for &other in registry.actions_of(registry.set_of(action)) {
            let uses = self.of(other).iter().any(|(s, b)| {
                let same_slot = other == action && s == slot && b.source.device_type() == device;
                !same_slot && b.source.identities().iter().any(|i| ids.contains(i))
            });
            if uses {
                out.push(other);
            }
        }
        out
    }
}

pub(crate) fn check_one(
    binding: &Binding,
    device: DeviceType,
    value_type: ValueType,
    name: &str,
) -> Option<BindingError> {
    let action = name.to_owned();
    if binding.source.device_type() != device {
        return Some(BindingError::WrongDevice { action });
    }
    let fits = match (binding.source, value_type) {
        (Source::KeyAxis { .. } | Source::KeyVector { .. }, ValueType::Button)
        | (Source::KeyAxis { .. } | Source::KeyVector { .. }, ValueType::Delta2) => {
            return Some(BindingError::Combination { action });
        }
        (Source::KeyAxis { negative, .. }, ValueType::Axis1(range)) => {
            if negative.is_some() && range == AxisRange::Positive {
                return Some(BindingError::TwoKeysOnPositiveAxis { action });
            }
            true
        }
        (Source::KeyVector { .. }, ValueType::Axis2) => true,
        (Source::KeyAxis { .. }, _) | (Source::KeyVector { .. }, _) => false,
        (Source::Input(input), ValueType::Button) => !matches!(
            input,
            Input::MouseMotion | Input::Wheel | Input::GamepadStick(_) | Input::GamepadDpad
        ),
        (Source::Input(input), ValueType::Axis1(_)) => {
            matches!(input, Input::GamepadAxis(_) | Input::JoystickAxis { .. })
        }
        (Source::Input(input), ValueType::Axis2) => {
            matches!(input, Input::GamepadStick(_) | Input::GamepadDpad)
        }
        (Source::Input(input), ValueType::Delta2) => {
            matches!(input, Input::MouseMotion | Input::Wheel)
        }
    };
    (!fits).then_some(BindingError::WrongType { action })
}
