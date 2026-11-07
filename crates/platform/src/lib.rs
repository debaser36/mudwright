//! The platform crate: the engine's only contact with the OS's windowing and input
//! facilities, input bindings and their mapping to actions, frame pacing, and file system
//! paths (ENG-PLAT).

pub mod action;
pub mod binding;
pub mod device;
pub mod mapper;
pub mod snapshot;

pub use action::{ActionId, ActionRegistry, ActionSetId, AxisRange, ValueType};
pub use binding::{
    ActionBindings, Binding, BindingError, Bindings, Curve, Input, KeyMatch, Slot, Source,
};
pub use device::{
    DeviceEvent, DeviceId, DeviceType, Direction, GamepadAxis, GamepadButton, JoystickGuid,
    Keycode, MouseButton, Scancode, Stick,
};
pub use mapper::{EnabledSets, InputMapper, ScreenRead, Tuning};
pub use snapshot::{ActionValue, ButtonState, InputSnapshot};
