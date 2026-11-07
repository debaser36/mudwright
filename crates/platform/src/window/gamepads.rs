//! Gamepads and generic joysticks on SDL: hotplug, type and face labels, axes and buttons,
//! rumble, and the gamepad mapping files (ENG-PLAT, Input devices).

use std::ffi::CStr;
use std::path::Path;
use std::time::{Duration, Instant};

use super::{Platform, PlatformEvent, cstring, sdl, sdl_error};
use crate::device::{DeviceEvent, DeviceId, Direction, GamepadAxis, GamepadButton, JoystickGuid};
use crate::mapper::InputMapper;
use crate::rumble::RumbleCall;

/// A gamepad's family, for choosing prompt glyphs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GamepadType {
    Xbox,
    PlayStation,
    Nintendo,
    SteamDeck,
    Generic,
}

/// The label a pad prints on a face button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum FaceLabel {
    A,
    B,
    X,
    Y,
    Cross,
    Circle,
    Square,
    Triangle,
    Unknown,
}

/// What the platform crate reports about a connected gamepad.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GamepadInfo {
    /// The pad's instance ID.
    pub pad: DeviceId,
    /// Its type.
    pub kind: GamepadType,
    /// Its name, as SDL reports it.
    pub name: String,
    /// The labels of the south, east, west, and north face buttons.
    pub labels: [FaceLabel; 4],
}

impl GamepadInfo {
    /// The label of a face button; `None` for a button that isn't a face button.
    pub fn label(&self, button: GamepadButton) -> Option<FaceLabel> {
        match button {
            GamepadButton::South => Some(self.labels[0]),
            GamepadButton::East => Some(self.labels[1]),
            GamepadButton::West => Some(self.labels[2]),
            GamepadButton::North => Some(self.labels[3]),
            _ => None,
        }
    }
}

const BUTTONS: [(sdl::SDL_GamepadButton, GamepadButton); 20] = [
    (sdl::SDL_GAMEPAD_BUTTON_SOUTH, GamepadButton::South),
    (sdl::SDL_GAMEPAD_BUTTON_EAST, GamepadButton::East),
    (sdl::SDL_GAMEPAD_BUTTON_WEST, GamepadButton::West),
    (sdl::SDL_GAMEPAD_BUTTON_NORTH, GamepadButton::North),
    (sdl::SDL_GAMEPAD_BUTTON_BACK, GamepadButton::Back),
    (sdl::SDL_GAMEPAD_BUTTON_GUIDE, GamepadButton::Guide),
    (sdl::SDL_GAMEPAD_BUTTON_START, GamepadButton::Start),
    (sdl::SDL_GAMEPAD_BUTTON_LEFT_STICK, GamepadButton::LeftStick),
    (
        sdl::SDL_GAMEPAD_BUTTON_RIGHT_STICK,
        GamepadButton::RightStick,
    ),
    (
        sdl::SDL_GAMEPAD_BUTTON_LEFT_SHOULDER,
        GamepadButton::LeftShoulder,
    ),
    (
        sdl::SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER,
        GamepadButton::RightShoulder,
    ),
    (sdl::SDL_GAMEPAD_BUTTON_DPAD_UP, GamepadButton::DpadUp),
    (sdl::SDL_GAMEPAD_BUTTON_DPAD_DOWN, GamepadButton::DpadDown),
    (sdl::SDL_GAMEPAD_BUTTON_DPAD_LEFT, GamepadButton::DpadLeft),
    (sdl::SDL_GAMEPAD_BUTTON_DPAD_RIGHT, GamepadButton::DpadRight),
    (sdl::SDL_GAMEPAD_BUTTON_MISC1, GamepadButton::Misc1),
    (
        sdl::SDL_GAMEPAD_BUTTON_RIGHT_PADDLE1,
        GamepadButton::RightPaddle1,
    ),
    (
        sdl::SDL_GAMEPAD_BUTTON_LEFT_PADDLE1,
        GamepadButton::LeftPaddle1,
    ),
    (
        sdl::SDL_GAMEPAD_BUTTON_RIGHT_PADDLE2,
        GamepadButton::RightPaddle2,
    ),
    (
        sdl::SDL_GAMEPAD_BUTTON_LEFT_PADDLE2,
        GamepadButton::LeftPaddle2,
    ),
];

fn button(raw: u8) -> Option<GamepadButton> {
    BUTTONS
        .iter()
        .find(|(b, _)| b.0 == i32::from(raw))
        .map(|&(_, b)| b)
}

fn axis(raw: u8) -> Option<GamepadAxis> {
    match sdl::SDL_GamepadAxis(i32::from(raw)) {
        sdl::SDL_GAMEPAD_AXIS_LEFTX => Some(GamepadAxis::LeftX),
        sdl::SDL_GAMEPAD_AXIS_LEFTY => Some(GamepadAxis::LeftY),
        sdl::SDL_GAMEPAD_AXIS_RIGHTX => Some(GamepadAxis::RightX),
        sdl::SDL_GAMEPAD_AXIS_RIGHTY => Some(GamepadAxis::RightY),
        sdl::SDL_GAMEPAD_AXIS_LEFT_TRIGGER => Some(GamepadAxis::LeftTrigger),
        sdl::SDL_GAMEPAD_AXIS_RIGHT_TRIGGER => Some(GamepadAxis::RightTrigger),
        _ => None,
    }
}

/// SDL's axis value as the engine reads it: sticks −1 to 1 with +y up, triggers 0 to 1.
fn axis_value(axis: GamepadAxis, raw: i16) -> f32 {
    let v = (f32::from(raw) / 32767.0).clamp(-1.0, 1.0);
    match axis {
        GamepadAxis::LeftY | GamepadAxis::RightY => -v,
        GamepadAxis::LeftTrigger | GamepadAxis::RightTrigger => v.max(0.0),
        _ => v,
    }
}

fn label(raw: sdl::SDL_GamepadButtonLabel) -> FaceLabel {
    match raw {
        sdl::SDL_GAMEPAD_BUTTON_LABEL_A => FaceLabel::A,
        sdl::SDL_GAMEPAD_BUTTON_LABEL_B => FaceLabel::B,
        sdl::SDL_GAMEPAD_BUTTON_LABEL_X => FaceLabel::X,
        sdl::SDL_GAMEPAD_BUTTON_LABEL_Y => FaceLabel::Y,
        sdl::SDL_GAMEPAD_BUTTON_LABEL_CROSS => FaceLabel::Cross,
        sdl::SDL_GAMEPAD_BUTTON_LABEL_CIRCLE => FaceLabel::Circle,
        sdl::SDL_GAMEPAD_BUTTON_LABEL_SQUARE => FaceLabel::Square,
        sdl::SDL_GAMEPAD_BUTTON_LABEL_TRIANGLE => FaceLabel::Triangle,
        _ => FaceLabel::Unknown,
    }
}

/// The Steam Deck's built-in controller, which SDL reports with Valve's IDs.
const STEAM_DECK: (u16, u16) = (0x28de, 0x1205);

#[derive(Debug)]
pub(super) struct OpenPad {
    pub id: DeviceId,
    pub handle: *mut sdl::SDL_Gamepad,
    pub info: GamepadInfo,
}

#[derive(Debug)]
pub(super) struct OpenJoystick {
    pub id: DeviceId,
    pub handle: *mut sdl::SDL_Joystick,
}

/// The current SDL platform name, as gamepad mapping lines use it.
fn platform_name() -> String {
    // SAFETY: SDL_GetPlatform returns a static NUL-terminated string.
    unsafe { CStr::from_ptr(sdl::SDL_GetPlatform()) }
        .to_string_lossy()
        .into_owned()
}

/// Adds the mappings of one file, in SDL's format, logging each invalid line with the file
/// and line; an unreadable file is logged once and handled as missing (ENG-PLAT-065).
pub(super) fn add_mapping_file(path: &Path) {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => {
            log::error!(
                "can't read the gamepad mapping file {}: {e}",
                path.display()
            );
            return;
        }
    };
    let platform = platform_name();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let other_platform = line
            .split(',')
            .find_map(|field| field.strip_prefix("platform:"))
            .is_some_and(|p| p != platform);
        if other_platform {
            continue;
        }
        let mapping = cstring(line);
        // SAFETY: `mapping` is a valid NUL-terminated string; SDL copies it.
        if unsafe { sdl::SDL_AddGamepadMapping(mapping.as_ptr()) } < 0 {
            log::error!(
                "{}:{}: invalid gamepad mapping: {}",
                path.display(),
                index + 1,
                sdl_error()
            );
        }
    }
}

impl Platform {
    /// Opens a gamepad SDL reports as added.
    pub(super) fn gamepad_added(
        &mut self,
        raw: sdl::SDL_JoystickID,
        mapper: &mut InputMapper,
        out: &mut Vec<PlatformEvent>,
    ) {
        let id = DeviceId(raw.0);
        if self.pads.iter().any(|p| p.id == id) {
            return;
        }
        // A joystick that a new mapping turned into a gamepad stops being a joystick.
        self.joystick_removed(raw, mapper, out);
        // SAFETY: `raw` is an ID SDL just reported; a null result means it is gone again.
        let handle = unsafe { sdl::SDL_OpenGamepad(raw) };
        if handle.is_null() {
            log::warn!("can't open gamepad {}: {}", raw.0, sdl_error());
            return;
        }
        // SAFETY: `handle` is an open gamepad.
        let info = unsafe {
            let ty = sdl::SDL_GetGamepadType(handle);
            let ids = (
                sdl::SDL_GetGamepadVendor(handle),
                sdl::SDL_GetGamepadProduct(handle),
            );
            let kind = if ids == STEAM_DECK {
                GamepadType::SteamDeck
            } else {
                match ty {
                    sdl::SDL_GAMEPAD_TYPE_XBOX360 | sdl::SDL_GAMEPAD_TYPE_XBOXONE => {
                        GamepadType::Xbox
                    }
                    sdl::SDL_GAMEPAD_TYPE_PS3
                    | sdl::SDL_GAMEPAD_TYPE_PS4
                    | sdl::SDL_GAMEPAD_TYPE_PS5 => GamepadType::PlayStation,
                    sdl::SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_PRO
                    | sdl::SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_LEFT
                    | sdl::SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_RIGHT
                    | sdl::SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_PAIR
                    | sdl::SDL_GAMEPAD_TYPE_GAMECUBE => GamepadType::Nintendo,
                    _ => GamepadType::Generic,
                }
            };
            let name_ptr = sdl::SDL_GetGamepadName(handle);
            let name = if name_ptr.is_null() {
                String::new()
            } else {
                CStr::from_ptr(name_ptr).to_string_lossy().into_owned()
            };
            let face = |b| label(sdl::SDL_GetGamepadButtonLabel(handle, b));
            GamepadInfo {
                pad: id,
                kind,
                name,
                labels: [
                    face(sdl::SDL_GAMEPAD_BUTTON_SOUTH),
                    face(sdl::SDL_GAMEPAD_BUTTON_EAST),
                    face(sdl::SDL_GAMEPAD_BUTTON_WEST),
                    face(sdl::SDL_GAMEPAD_BUTTON_NORTH),
                ],
            }
        };
        self.pads.push(OpenPad {
            id,
            handle,
            info: info.clone(),
        });
        mapper.handle(&DeviceEvent::GamepadConnected { pad: id });
        out.push(PlatformEvent::GamepadConnected(info));
    }

    pub(super) fn gamepad_removed(
        &mut self,
        raw: sdl::SDL_JoystickID,
        mapper: &mut InputMapper,
        out: &mut Vec<PlatformEvent>,
    ) {
        let id = DeviceId(raw.0);
        let Some(index) = self.pads.iter().position(|p| p.id == id) else {
            return;
        };
        // The stop reaches SDL while the pad is still open.
        self.rumble.disconnected(id, Instant::now());
        self.apply_rumble();
        let pad = self.pads.remove(index);
        // SAFETY: the gamepad was open and is closed once.
        unsafe { sdl::SDL_CloseGamepad(pad.handle) };
        mapper.handle(&DeviceEvent::GamepadDisconnected { pad: id });
        out.push(PlatformEvent::GamepadDisconnected(id));
    }

    pub(super) fn joystick_added(
        &mut self,
        raw: sdl::SDL_JoystickID,
        mapper: &mut InputMapper,
        out: &mut Vec<PlatformEvent>,
    ) {
        let id = DeviceId(raw.0);
        // SAFETY: `raw` is an ID SDL just reported.
        if unsafe { sdl::SDL_IsGamepad(raw) } || self.joysticks.iter().any(|j| j.id == id) {
            return;
        }
        // SAFETY: as above; a null result means it is gone again.
        let handle = unsafe { sdl::SDL_OpenJoystick(raw) };
        if handle.is_null() {
            return;
        }
        // SAFETY: `handle` is an open joystick.
        let guid = JoystickGuid(unsafe { sdl::SDL_GetJoystickGUID(handle) }.data);
        self.joysticks.push(OpenJoystick { id, handle });
        let e = DeviceEvent::JoystickConnected { joystick: id, guid };
        mapper.handle(&e);
        out.push(PlatformEvent::Device(e));
    }

    pub(super) fn joystick_removed(
        &mut self,
        raw: sdl::SDL_JoystickID,
        mapper: &mut InputMapper,
        out: &mut Vec<PlatformEvent>,
    ) {
        let id = DeviceId(raw.0);
        let Some(index) = self.joysticks.iter().position(|j| j.id == id) else {
            return;
        };
        let joystick = self.joysticks.remove(index);
        // SAFETY: the joystick was open and is closed once.
        unsafe { sdl::SDL_CloseJoystick(joystick.handle) };
        let e = DeviceEvent::JoystickDisconnected { joystick: id };
        mapper.handle(&e);
        out.push(PlatformEvent::Device(e));
    }

    /// The gamepad event of an SDL axis motion, if it is one of an open pad.
    pub(super) fn gamepad_axis(
        &self,
        raw: sdl::SDL_JoystickID,
        a: u8,
        value: i16,
    ) -> Option<DeviceEvent> {
        let pad = DeviceId(raw.0);
        let axis = axis(a)?;
        self.pads
            .iter()
            .any(|p| p.id == pad)
            .then(|| DeviceEvent::GamepadAxis {
                pad,
                axis,
                value: axis_value(axis, value),
            })
    }

    /// The gamepad event of an SDL button change, if it is one of an open pad.
    pub(super) fn gamepad_button(
        &self,
        raw: sdl::SDL_JoystickID,
        b: u8,
        down: bool,
    ) -> Option<DeviceEvent> {
        let pad = DeviceId(raw.0);
        let button = button(b)?;
        self.pads
            .iter()
            .any(|p| p.id == pad)
            .then_some(DeviceEvent::GamepadButton { pad, button, down })
    }

    /// Whether an SDL joystick ID is an open generic joystick.
    pub(super) fn is_generic_joystick(&self, raw: sdl::SDL_JoystickID) -> bool {
        self.joysticks.iter().any(|j| j.id == DeviceId(raw.0))
    }

    /// The connected gamepads, in connection order.
    pub fn gamepads(&self) -> Vec<GamepadInfo> {
        self.pads.iter().map(|p| p.info.clone()).collect()
    }

    /// Requests rumble on a pad's two main motors, each 0 to 1, for a duration. A new
    /// request replaces the active one, strength 0 on both stops it, and a request while
    /// the window is unfocused or hidden is ignored.
    pub fn rumble(&mut self, pad: DeviceId, low: f32, high: f32, duration: Duration) {
        let allowed = self.focused && !self.hidden;
        self.rumble
            .request(pad, low, high, duration, allowed, Instant::now());
        self.apply_rumble();
    }

    /// Stops every pad's rumble, as entering Exit does.
    pub fn stop_rumble(&mut self) {
        self.rumble.stop_all(Instant::now());
        self.apply_rumble();
    }

    pub(super) fn apply_rumble(&mut self) {
        for call in self.rumble.take_calls() {
            if let Some(pad) = self.pads.iter().find(|p| p.id == call.pad) {
                let strength = |s: f32| (s * 65535.0).round() as u16;
                let ms = u32::try_from(call.duration.as_millis()).unwrap_or(u32::MAX);
                // SAFETY: the gamepad is open.
                unsafe {
                    sdl::SDL_RumbleGamepad(pad.handle, strength(call.low), strength(call.high), ms)
                };
                self.rumble_log.push(call);
            }
        }
    }

    /// The rumble calls that reached SDL since the previous take: the test double's
    /// record (ENG-PLAT, Testing).
    pub fn take_rumble_log(&mut self) -> Vec<RumbleCall> {
        std::mem::take(&mut self.rumble_log)
    }

    /// The held state of every open pad and joystick, as events, for reading held state
    /// fresh when focus returns.
    pub(super) fn held_devices(&self) -> Vec<DeviceEvent> {
        let mut held = Vec::new();
        for pad in &self.pads {
            for &(raw, button) in &BUTTONS {
                // SAFETY: the gamepad is open.
                if unsafe { sdl::SDL_GetGamepadButton(pad.handle, raw) } {
                    held.push(DeviceEvent::GamepadButton {
                        pad: pad.id,
                        button,
                        down: true,
                    });
                }
            }
            for raw in 0..sdl::SDL_GAMEPAD_AXIS_COUNT.0 as u8 {
                let Some(a) = axis(raw) else { continue };
                // SAFETY: the gamepad is open.
                let value = unsafe {
                    sdl::SDL_GetGamepadAxis(pad.handle, sdl::SDL_GamepadAxis(i32::from(raw)))
                };
                if value != 0 {
                    held.push(DeviceEvent::GamepadAxis {
                        pad: pad.id,
                        axis: a,
                        value: axis_value(a, value),
                    });
                }
            }
        }
        for j in &self.joysticks {
            // SAFETY: the joystick is open; the indices are below the counts SDL reports.
            unsafe {
                for index in 0..sdl::SDL_GetNumJoystickButtons(j.handle).max(0) {
                    if sdl::SDL_GetJoystickButton(j.handle, index) {
                        held.push(DeviceEvent::JoystickButton {
                            joystick: j.id,
                            index: index as u8,
                            down: true,
                        });
                    }
                }
                for index in 0..sdl::SDL_GetNumJoystickAxes(j.handle).max(0) {
                    let value = sdl::SDL_GetJoystickAxis(j.handle, index);
                    if value != 0 {
                        held.push(DeviceEvent::JoystickAxis {
                            joystick: j.id,
                            index: index as u8,
                            value: (f32::from(value) / 32767.0).clamp(-1.0, 1.0),
                        });
                    }
                }
                for index in 0..sdl::SDL_GetNumJoystickHats(j.handle).max(0) {
                    let value = sdl::SDL_GetJoystickHat(j.handle, index);
                    if value != 0 {
                        held.push(DeviceEvent::JoystickHat {
                            joystick: j.id,
                            index: index as u8,
                            directions: hat_directions(value),
                        });
                    }
                }
            }
        }
        held
    }

    pub(super) fn close_devices(&mut self) {
        for pad in self.pads.drain(..) {
            // SAFETY: each gamepad is open and closed once.
            unsafe { sdl::SDL_CloseGamepad(pad.handle) };
        }
        for j in self.joysticks.drain(..) {
            // SAFETY: each joystick is open and closed once.
            unsafe { sdl::SDL_CloseJoystick(j.handle) };
        }
    }
}

/// The hat directions of an SDL hat value.
pub(super) fn hat_directions(value: u8) -> Vec<Direction> {
    [
        (sdl::SDL_HAT_UP, Direction::Up),
        (sdl::SDL_HAT_DOWN, Direction::Down),
        (sdl::SDL_HAT_LEFT, Direction::Left),
        (sdl::SDL_HAT_RIGHT, Direction::Right),
    ]
    .into_iter()
    .filter(|&(bit, _)| value & bit != 0)
    .map(|(_, d)| d)
    .collect()
}
