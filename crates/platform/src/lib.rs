//! The platform crate: the engine's only contact with the OS's windowing and input
//! facilities, input bindings and their mapping to actions, frame pacing, file system paths
//! (ENG-PLAT), the audio output SDL's audio subsystem gives the audio crate (ADR-0028), and a
//! count of the RAM the process allocates.

pub mod action;
pub mod audio;
pub mod binding;
pub mod device;
pub mod error;
pub mod files;
pub mod locale;
pub mod mapper;
pub mod memory;
pub mod names;
pub mod options;
pub mod overrides;
pub mod pacing;
pub mod paths;
pub mod rumble;
pub mod snapshot;
pub mod window;

pub use action::{ActionId, ActionRegistry, ActionSetId, AxisRange, ValueType};
pub use audio::{
    AudioOut, AudioSource, OutputConfig, OutputDevice, OutputFormat, OutputStats, SILENT_FORMAT,
};
pub use binding::{
    ActionBindings, Binding, BindingError, Bindings, Curve, DPAD, Input, KeyMatch, Slot, Source,
};
pub use device::{
    DeviceEvent, DeviceId, DeviceType, Direction, GamepadAxis, GamepadButton, JoystickGuid,
    Keycode, MouseButton, Scancode, Stick,
};
pub use error::PlatformError;
pub use files::{ReplaceStep, replace_file, temporary_path};
pub use locale::preferred_languages;
pub use mapper::{EnabledSets, InputMapper, ScreenRead, Tuning};
pub use memory::{CountingAllocator, allocated, peak_allocated, reset_peak, thread_calls};
pub use names::{keycode_from_name, keycode_name, scancode_from_name, scancode_name};
pub use options::Options;
pub use overrides::{
    Override, OverrideValue, OverrideWarning, Overrides, TuningOverride, rebound_key,
};
pub use pacing::{FrameCap, FramePacer};
pub use paths::{Dirs, Environment, GameDir, InstanceLock, Os};
pub use rumble::{Rumble, RumbleCall};
pub use snapshot::{ActionValue, ButtonState, InputSnapshot};
pub use window::{
    DisplayServer, FaceLabel, GamepadInfo, GamepadType, NativeHandles, Platform, PlatformEvent,
    PointerEvent, Rect, WindowConfig, WindowMode, WindowSettings, fit, open_folder, show_error_box,
    sleep_until,
};
