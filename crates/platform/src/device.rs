//! Device input as the platform crate reports it below the mapping layer: keys, mouse,
//! gamepads, and generic joysticks (ENG-PLAT, Input devices). Only the readers that
//! ENG-PLAT, Bindings, lists see these types; the simulation sees action values only.

use mudwright_core::math::Vec2;

/// A physical key position, as a USB HID usage ID (the numbering SDL's scancodes use).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Scancode(pub u16);

#[allow(missing_docs)]
impl Scancode {
    pub const A: Self = Self(4);
    pub const B: Self = Self(5);
    pub const C: Self = Self(6);
    pub const D: Self = Self(7);
    pub const E: Self = Self(8);
    pub const F: Self = Self(9);
    pub const I: Self = Self(12);
    pub const J: Self = Self(13);
    pub const Q: Self = Self(20);
    pub const S: Self = Self(22);
    pub const V: Self = Self(25);
    pub const W: Self = Self(26);
    pub const X: Self = Self(27);
    pub const Z: Self = Self(29);
    pub const RETURN: Self = Self(40);
    pub const ESCAPE: Self = Self(41);
    pub const BACKSPACE: Self = Self(42);
    pub const TAB: Self = Self(43);
    pub const SPACE: Self = Self(44);
    pub const F1: Self = Self(58);
    pub const F2: Self = Self(59);
    pub const F11: Self = Self(68);
    pub const F12: Self = Self(69);
    pub const PRINT_SCREEN: Self = Self(70);
    pub const PAUSE: Self = Self(72);
    pub const INSERT: Self = Self(73);
    pub const HOME: Self = Self(74);
    pub const PAGE_UP: Self = Self(75);
    pub const DELETE: Self = Self(76);
    pub const END: Self = Self(77);
    pub const PAGE_DOWN: Self = Self(78);
    pub const RIGHT: Self = Self(79);
    pub const LEFT: Self = Self(80);
    pub const DOWN: Self = Self(81);
    pub const UP: Self = Self(82);
    pub const KP_ENTER: Self = Self(88);
    pub const LEFT_CTRL: Self = Self(224);
    pub const LEFT_SHIFT: Self = Self(225);
    pub const LEFT_ALT: Self = Self(226);
    pub const LEFT_GUI: Self = Self(227);
    pub const RIGHT_CTRL: Self = Self(228);
    pub const RIGHT_SHIFT: Self = Self(229);
    pub const RIGHT_ALT: Self = Self(230);
    pub const RIGHT_GUI: Self = Self(231);
}

/// The label the active keyboard layout gives a key: its Unicode code point for keys that
/// produce a character, as SDL's keycodes do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Keycode(pub u32);

impl Keycode {
    /// The keycode of a character key.
    pub const fn from_char(c: char) -> Self {
        Self(c as u32)
    }
}

/// A mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    X1,
    X2,
}

/// A button of SDL's standard gamepad layout; face buttons are named by position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[allow(missing_docs)]
pub enum GamepadButton {
    South,
    East,
    West,
    North,
    Back,
    Guide,
    Start,
    LeftStick,
    RightStick,
    LeftShoulder,
    RightShoulder,
    DpadUp,
    DpadDown,
    DpadLeft,
    DpadRight,
    Misc1,
    RightPaddle1,
    LeftPaddle1,
    RightPaddle2,
    LeftPaddle2,
}

/// An analog gamepad axis. Stick axes read −1 to 1 with +y up; triggers read 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[allow(missing_docs)]
pub enum GamepadAxis {
    LeftX,
    LeftY,
    RightX,
    RightY,
    LeftTrigger,
    RightTrigger,
}

impl GamepadAxis {
    pub(crate) const COUNT: usize = 6;

    pub(crate) fn index(self) -> usize {
        self as usize
    }

    /// Whether the axis is a trigger, which reads 0 to 1.
    pub fn is_trigger(self) -> bool {
        matches!(self, Self::LeftTrigger | Self::RightTrigger)
    }
}

/// One of a gamepad's two sticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[allow(missing_docs)]
pub enum Stick {
    Left,
    Right,
}

impl Stick {
    /// The stick's x and y axes.
    pub fn axes(self) -> (GamepadAxis, GamepadAxis) {
        match self {
            Self::Left => (GamepadAxis::LeftX, GamepadAxis::LeftY),
            Self::Right => (GamepadAxis::RightX, GamepadAxis::RightY),
        }
    }
}

/// A direction of a stick or a joystick hat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[allow(missing_docs)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    /// The unit vector of the direction, +y up.
    pub fn vector(self) -> Vec2 {
        match self {
            Self::Up => Vec2::Y,
            Self::Down => Vec2::NEG_Y,
            Self::Left => Vec2::NEG_X,
            Self::Right => Vec2::X,
        }
    }
}

/// The device types bindings are grouped by, in the order that breaks ties (ENG-PLAT,
/// Default bindings and overrides).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DeviceType {
    KeyboardMouse,
    Gamepad,
    Joystick,
}

impl DeviceType {
    /// Every device type, in tie-breaking order.
    pub const ALL: [Self; 3] = [Self::KeyboardMouse, Self::Gamepad, Self::Joystick];

    pub(crate) fn index(self) -> usize {
        self as usize
    }
}

/// A connected device, as SDL's instance ID: unique for the run, never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DeviceId(pub u32);

/// A generic joystick model's GUID, which bindings to it name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JoystickGuid(pub [u8; 16]);

/// One device input event, as the SDL back end or the test double delivers it.
#[derive(Debug, Clone, PartialEq)]
pub enum DeviceEvent {
    /// A key went down or up; `repeat` marks an OS key repeat of a held key.
    Key {
        scancode: Scancode,
        keycode: Keycode,
        down: bool,
        repeat: bool,
    },
    /// A mouse button went down or up.
    MouseButton { button: MouseButton, down: bool },
    /// Relative mouse motion in raw device counts.
    MouseMotion { mouse: DeviceId, delta: Vec2 },
    /// Wheel motion in steps, +y up, fractional steps kept.
    Wheel { delta: Vec2 },
    /// A gamepad was connected.
    GamepadConnected { pad: DeviceId },
    /// A gamepad was disconnected.
    GamepadDisconnected { pad: DeviceId },
    /// A gamepad button went down or up.
    GamepadButton {
        pad: DeviceId,
        button: GamepadButton,
        down: bool,
    },
    /// A gamepad axis moved.
    GamepadAxis {
        pad: DeviceId,
        axis: GamepadAxis,
        value: f32,
    },
    /// A generic joystick was connected.
    JoystickConnected {
        joystick: DeviceId,
        guid: JoystickGuid,
    },
    /// A generic joystick was disconnected.
    JoystickDisconnected { joystick: DeviceId },
    /// A joystick button went down or up.
    JoystickButton {
        joystick: DeviceId,
        index: u8,
        down: bool,
    },
    /// A joystick axis moved, −1 to 1.
    JoystickAxis {
        joystick: DeviceId,
        index: u8,
        value: f32,
    },
    /// A joystick hat changed; `directions` holds the ones now pressed.
    JoystickHat {
        joystick: DeviceId,
        index: u8,
        directions: Vec<Direction>,
    },
}
