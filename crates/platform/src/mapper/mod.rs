//! The mapping from device input to action values (ENG-PLAT, From device input to action
//! values). The SDL back end and the test double both feed it [`DeviceEvent`]s in step 1;
//! screens read their actions from it, and each tick takes an [`InputSnapshot`].

use std::collections::{HashMap, HashSet};

use mudwright_core::math::Vec2;

use crate::action::{ActionId, ActionRegistry, ActionSetId, AxisRange, ValueType};
use crate::binding::{Binding, BindingError, Bindings, DPAD, Input, KeyMatch, Source};
use crate::device::{
    DeviceEvent, DeviceId, DeviceType, Direction, GamepadAxis, GamepadButton, JoystickGuid,
    Keycode, MouseButton, Scancode, Stick,
};
use crate::snapshot::{ActionValue, ButtonState, InputSnapshot};

mod keys;

/// The player's tuning of one axis or delta action (ENG-PLAT, Analog tuning).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tuning {
    /// Scales the value, 0.1 to 10.
    pub sensitivity: f32,
    /// Inverts the x component, or a 1D axis.
    pub invert_x: bool,
    /// Inverts the y component.
    pub invert_y: bool,
}

impl Tuning {
    /// The lowest sensitivity.
    pub const MIN_SENSITIVITY: f32 = 0.1;
    /// The highest sensitivity.
    pub const MAX_SENSITIVITY: f32 = 10.0;
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            sensitivity: 1.0,
            invert_x: false,
            invert_y: false,
        }
    }
}

/// What a screen reads of one of its actions in step 1 (ENG-PLAT, Bindings).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenRead {
    /// Presses since the screen's previous read, repeats included.
    pub presses: u32,
    /// Releases since the screen's previous read.
    pub releases: u32,
    /// For an axis bound to keys: presses of its direction keys since the previous read,
    /// and their repeats if the action repeats.
    pub steps: u32,
    /// The action's current value.
    pub value: ActionValue,
}

/// The sets an application state and its screens enable, each list in priority order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnabledSets {
    /// The sets of each active screen, the top screen first.
    pub screens: Vec<Vec<ActionSetId>>,
    /// The sets the application state enables.
    pub state: Vec<ActionSetId>,
}

/// One device input as bindings own it: a key after its label is resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Owned {
    Key(Scancode),
    Mouse(MouseButton),
    WheelUp,
    WheelDown,
    MouseMotion,
    Wheel,
    PadButton(GamepadButton),
    PadAxis(GamepadAxis),
    PadDirection(Stick, Direction),
    JoyButton(JoystickGuid, u8),
    JoyAxis(JoystickGuid, u8),
    JoyHat(JoystickGuid, u8, Direction),
}

#[derive(Debug)]
struct Pad {
    id: DeviceId,
    buttons: HashSet<GamepadButton>,
    axes: [f32; GamepadAxis::COUNT],
}

#[derive(Debug)]
struct Joystick {
    id: DeviceId,
    guid: JoystickGuid,
    buttons: HashSet<u8>,
    axes: HashMap<u8, f32>,
    hats: HashMap<u8, Vec<Direction>>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Track {
    /// The combined state after the latest event.
    down: bool,
    /// The current down period began without a press edge, so it ends without a release.
    silent: bool,
    held: u32,
}

#[derive(Debug, Clone, Copy, Default)]
struct Edges {
    presses: u32,
    releases: u32,
    /// Key repeats, which only screens read.
    repeats: u32,
    steps: u32,
    delta: Vec2,
}

/// Turns device events into action values for screens and ticks.
#[derive(Debug)]
pub struct InputMapper {
    registry: ActionRegistry,
    bindings: Bindings,
    tuning: Vec<Tuning>,
    by_screen: Vec<bool>,
    by_state: Vec<bool>,
    /// The enabled sets in priority order, the engine's first.
    order: Vec<ActionSetId>,
    owners: HashMap<Owned, ActionId>,
    /// The label of each key in the active layout, and the key of each label.
    layout: HashMap<Scancode, Keycode>,
    labels: HashMap<Keycode, Scancode>,
    keys: HashSet<Scancode>,
    /// Keys whose press was seen while the set owning them was enabled by a screen, so
    /// their repeats count (ENG-PLAT, Key repeat).
    armed: HashMap<Scancode, ActionSetId>,
    text_input: bool,
    /// Keys held that went only to a text field.
    field_keys: HashSet<Scancode>,
    focused: bool,
    /// Events applied as held state read fresh, without edges.
    replaying: bool,
    last_used: DeviceType,
    last_used_changed: bool,
    mouse: HashSet<MouseButton>,
    wheel: f32,
    pulse: Option<Owned>,
    captured: bool,
    pads: Vec<Pad>,
    joysticks: Vec<Joystick>,
    /// Analog inputs bound to buttons that are past their press threshold, by action,
    /// binding index, and device.
    analog_down: HashSet<(ActionId, usize, DeviceId)>,
    tracks: Vec<Track>,
    frame: Vec<Edges>,
    consumed: Vec<bool>,
    queue: Vec<Edges>,
}

impl InputMapper {
    /// A mapper for the registry's actions, with no bindings and only the engine set enabled.
    pub fn new(registry: ActionRegistry) -> Self {
        let actions = registry.action_count();
        let sets = registry.set_count();
        let bindings = Bindings::new(&registry);
        let mut mapper = Self {
            registry,
            bindings,
            tuning: vec![Tuning::default(); actions],
            by_screen: vec![false; sets],
            by_state: vec![false; sets],
            order: Vec::new(),
            owners: HashMap::new(),
            layout: HashMap::new(),
            labels: HashMap::new(),
            keys: HashSet::new(),
            armed: HashMap::new(),
            text_input: false,
            field_keys: HashSet::new(),
            focused: true,
            replaying: false,
            last_used: DeviceType::KeyboardMouse,
            last_used_changed: false,
            mouse: HashSet::new(),
            wheel: 0.0,
            pulse: None,
            captured: false,
            pads: Vec::new(),
            joysticks: Vec::new(),
            analog_down: HashSet::new(),
            tracks: vec![Track::default(); actions],
            frame: vec![Edges::default(); actions],
            consumed: vec![false; actions],
            queue: vec![Edges::default(); actions],
        };
        mapper.enable(&EnabledSets::default());
        mapper
    }

    /// The registry the mapper was built for.
    pub fn registry(&self) -> &ActionRegistry {
        &self.registry
    }

    /// The active bindings.
    pub fn bindings(&self) -> &Bindings {
        &self.bindings
    }

    /// Replaces the bindings after checking them. An input no longer bound reads as
    /// released without a release edge.
    pub fn set_bindings(&mut self, bindings: Bindings) -> Result<(), Vec<BindingError>> {
        bindings.check(&self.registry)?;
        self.bindings = bindings;
        self.analog_down.clear();
        self.rebuild();
        Ok(())
    }

    /// Sets the player's tuning of an action; sensitivity is clamped to its range.
    pub fn set_tuning(&mut self, action: ActionId, mut tuning: Tuning) {
        tuning.sensitivity = tuning
            .sensitivity
            .clamp(Tuning::MIN_SENSITIVITY, Tuning::MAX_SENSITIVITY);
        self.tuning[action.index()] = tuning;
    }

    /// Sets the active keyboard layout: the label of each key. Label bindings resolve
    /// again at once (ENG-PLAT-018); a label on several keys resolves to the lowest scancode.
    pub fn set_layout(&mut self, layout: HashMap<Scancode, Keycode>) {
        let mut keys: Vec<(Scancode, Keycode)> = layout.iter().map(|(&s, &k)| (s, k)).collect();
        keys.sort();
        self.labels.clear();
        for (s, k) in keys {
            self.labels.entry(k).or_insert(s);
        }
        self.layout = layout;
        self.rebuild();
    }

    /// The label of the key a keyboard binding resolves to in the active layout, for
    /// prompts; `None` if the layout gives that key no label.
    pub fn key_label(&self, key: KeyMatch) -> Option<Keycode> {
        self.layout.get(&self.resolve(key)).copied()
    }

    /// Turns the text input stream on or off. While it is on, keys that produce text, the
    /// editing keys, and keys pressed with Ctrl or Alt held drive no action (ENG-PLAT-045).
    pub fn set_text_input(&mut self, on: bool) {
        self.text_input = on;
        if !on {
            self.field_keys.clear();
        }
    }

    /// Whether the text input stream is on.
    pub fn text_input(&self) -> bool {
        self.text_input
    }

    /// The window lost focus: every input reads released without edges, capture ends, and
    /// device events drive nothing until focus returns (ENG-PLAT-006).
    pub fn focus_lost(&mut self) {
        self.focused = false;
        self.captured = false;
        self.keys.clear();
        self.mouse.clear();
        self.field_keys.clear();
        self.armed.clear();
        self.wheel = 0.0;
        for pad in &mut self.pads {
            pad.buttons.clear();
            pad.axes = [0.0; GamepadAxis::COUNT];
        }
        for j in &mut self.joysticks {
            j.buttons.clear();
            j.axes.clear();
            j.hats.clear();
        }
        self.analog_down.clear();
        self.update_buttons(true);
    }

    /// The window gained focus; `held` is the device state read fresh, as events, which
    /// read as held without press edges, and whose later releases give no release edges.
    pub fn focus_gained(&mut self, held: &[DeviceEvent]) {
        self.focused = true;
        self.replaying = true;
        for event in held {
            self.handle(event);
        }
        self.replaying = false;
    }

    /// Whether the window has focus, as the mapper was told.
    pub fn focused(&self) -> bool {
        self.focused
    }

    /// The device type the player used last (ENG-PLAT-014).
    pub fn last_used(&self) -> DeviceType {
        self.last_used
    }

    /// The new last-used device type, once per change.
    pub fn take_last_used_change(&mut self) -> Option<DeviceType> {
        std::mem::take(&mut self.last_used_changed).then_some(self.last_used)
    }

    /// Turns relative mouse motion on or off; outside capture, mouse motion reads zero.
    pub fn set_captured(&mut self, captured: bool) {
        self.captured = captured;
    }

    /// Whether relative mouse motion is on.
    pub fn captured(&self) -> bool {
        self.captured
    }

    /// Sets which sets are enabled, and in which order (ENG-PLAT, Action sets). Actions of a
    /// set that turns off read released without a release edge; actions that turn on while
    /// held read down without a press edge.
    pub fn enable(&mut self, sets: &EnabledSets) {
        let count = self.registry.set_count();
        let mut order = vec![ActionSetId::ENGINE];
        self.by_screen = vec![false; count];
        self.by_state = vec![false; count];
        self.by_state[ActionSetId::ENGINE.index()] = true;
        for &set in sets.screens.iter().flatten() {
            self.by_screen[set.index()] = true;
            if !order.contains(&set) {
                order.push(set);
            }
        }
        for &set in &sets.state {
            self.by_state[set.index()] = true;
            if !order.contains(&set) {
                order.push(set);
            }
        }
        self.order = order;
        let by_screen = &self.by_screen;
        self.armed.retain(|_, set| by_screen[set.index()]);
        self.rebuild_owners();
        self.update_buttons(true);
    }

    fn rebuild_owners(&mut self) {
        self.owners.clear();
        for &set in &self.order {
            for &action in self.registry.actions_of(set) {
                for (_, binding) in self.bindings.of(action).iter() {
                    for key in self.owned_keys(binding.source) {
                        self.owners.entry(key).or_insert(action);
                    }
                }
            }
        }
    }

    /// Rebuilds ownership and analog states after the bindings or the layout changed.
    fn rebuild(&mut self) {
        self.rebuild_owners();
        let pads: Vec<DeviceId> = self.pads.iter().map(|p| p.id).collect();
        let joysticks: Vec<DeviceId> = self.joysticks.iter().map(|j| j.id).collect();
        for id in pads.into_iter().chain(joysticks) {
            self.update_analog(id);
        }
        self.update_buttons(true);
    }

    /// Handles one device event.
    pub fn handle(&mut self, event: &DeviceEvent) {
        let connection = matches!(
            event,
            DeviceEvent::GamepadConnected { .. }
                | DeviceEvent::GamepadDisconnected { .. }
                | DeviceEvent::JoystickConnected { .. }
                | DeviceEvent::JoystickDisconnected { .. }
        );
        if !self.focused && !connection {
            return;
        }
        if !self.replaying {
            self.note_use(event);
        }
        let silent = self.replaying;
        match *event {
            DeviceEvent::Key {
                scancode,
                down,
                repeat,
                ..
            } => self.key(scancode, down, repeat),
            DeviceEvent::MouseButton { button, down } => {
                if down {
                    self.mouse.insert(button);
                } else {
                    self.mouse.remove(&button);
                }
                self.update_buttons(silent);
            }
            DeviceEvent::MouseMotion { delta, .. } => {
                if self.captured {
                    self.add_delta(Owned::MouseMotion, delta);
                }
            }
            DeviceEvent::Wheel { delta } => {
                self.add_delta(Owned::Wheel, delta);
                self.wheel += delta.y;
                while self.wheel >= 1.0 {
                    self.wheel -= 1.0;
                    self.pulse(Owned::WheelUp);
                }
                while self.wheel <= -1.0 {
                    self.wheel += 1.0;
                    self.pulse(Owned::WheelDown);
                }
            }
            DeviceEvent::GamepadConnected { pad } => {
                if !self.pads.iter().any(|p| p.id == pad) {
                    self.pads.push(Pad {
                        id: pad,
                        buttons: HashSet::new(),
                        axes: [0.0; GamepadAxis::COUNT],
                    });
                }
            }
            DeviceEvent::GamepadDisconnected { pad } => {
                self.pads.retain(|p| p.id != pad);
                self.analog_down.retain(|&(_, _, d)| d != pad);
                self.update_buttons(true);
            }
            DeviceEvent::GamepadButton { pad, button, down } => {
                if let Some(p) = self.pads.iter_mut().find(|p| p.id == pad) {
                    if down {
                        p.buttons.insert(button);
                    } else {
                        p.buttons.remove(&button);
                    }
                    self.update_buttons(silent);
                }
            }
            DeviceEvent::GamepadAxis { pad, axis, value } => {
                if let Some(p) = self.pads.iter_mut().find(|p| p.id == pad) {
                    p.axes[axis.index()] = value;
                    self.update_analog(pad);
                    self.update_buttons(silent);
                }
            }
            DeviceEvent::JoystickConnected { joystick, guid } => {
                if !self.joysticks.iter().any(|j| j.id == joystick) {
                    self.joysticks.push(Joystick {
                        id: joystick,
                        guid,
                        buttons: HashSet::new(),
                        axes: HashMap::new(),
                        hats: HashMap::new(),
                    });
                }
            }
            DeviceEvent::JoystickDisconnected { joystick } => {
                self.joysticks.retain(|j| j.id != joystick);
                self.analog_down.retain(|&(_, _, d)| d != joystick);
                self.update_buttons(true);
            }
            DeviceEvent::JoystickButton {
                joystick,
                index,
                down,
            } => {
                if let Some(j) = self.joysticks.iter_mut().find(|j| j.id == joystick) {
                    if down {
                        j.buttons.insert(index);
                    } else {
                        j.buttons.remove(&index);
                    }
                    self.update_buttons(silent);
                }
            }
            DeviceEvent::JoystickAxis {
                joystick,
                index,
                value,
            } => {
                if let Some(j) = self.joysticks.iter_mut().find(|j| j.id == joystick) {
                    j.axes.insert(index, value);
                    self.update_analog(joystick);
                    self.update_buttons(silent);
                }
            }
            DeviceEvent::JoystickHat {
                joystick,
                index,
                ref directions,
            } => {
                if let Some(j) = self.joysticks.iter_mut().find(|j| j.id == joystick) {
                    j.hats.insert(index, directions.clone());
                    self.update_buttons(silent);
                }
            }
        }
    }

    /// What a screen reads of an action of one of its sets since the previous frame; an
    /// action no screen enables reads nothing.
    pub fn read(&self, action: ActionId) -> ScreenRead {
        let set = self.registry.set_of(action);
        if !self.by_screen[set.index()] {
            return ScreenRead {
                presses: 0,
                releases: 0,
                steps: 0,
                value: ActionValue::rest(self.registry.value_type(action)),
            };
        }
        let edges = self.frame[action.index()];
        let repeats = if self.registry.repeats(action) {
            edges.repeats
        } else {
            0
        };
        let value = match self.registry.value_type(action) {
            ValueType::Button => ActionValue::Button(ButtonState {
                down: self.tracks[action.index()].down,
                presses: edges.presses + repeats,
                releases: edges.releases,
                held: 0,
            }),
            ValueType::Delta2 => ActionValue::Delta2(self.tuned_delta(action, edges.delta)),
            _ => self.axis_value(action),
        };
        ScreenRead {
            presses: edges.presses + repeats,
            releases: edges.releases,
            steps: edges.steps,
            value,
        }
    }

    /// Marks a screen action's edges of this frame as consumed: they reach no tick.
    pub fn consume(&mut self, action: ActionId) {
        self.consumed[action.index()] = true;
    }

    /// Ends step 1's event handling: edges no screen consumed go to the next tick if the
    /// application state enables their set, and are dropped otherwise.
    pub fn route(&mut self) {
        for i in 0..self.registry.action_count() {
            let action = ActionId(i as u32);
            let edges = std::mem::take(&mut self.frame[i]);
            let consumed = std::mem::take(&mut self.consumed[i]);
            if consumed {
                if edges.presses > 0 && self.tracks[i].down {
                    self.tracks[i].silent = true;
                }
                continue;
            }
            if self.by_state[self.registry.set_of(action).index()] {
                let delta = self.tuned_delta(action, edges.delta);
                let queued = &mut self.queue[i];
                queued.presses += edges.presses;
                queued.releases += edges.releases;
                queued.delta += delta;
            }
        }
    }

    /// Drops the edges queued for the simulation, as states that run no ticks do.
    pub fn discard_tick_edges(&mut self) {
        for q in &mut self.queue {
            *q = Edges::default();
        }
    }

    /// The snapshot of one tick. The first tick after [`Self::route`] takes the queued edges
    /// and deltas.
    pub fn tick(&mut self) -> InputSnapshot {
        let mut values = Vec::with_capacity(self.registry.action_count());
        for i in 0..self.registry.action_count() {
            let action = ActionId(i as u32);
            let value_type = self.registry.value_type(action);
            let on = self.by_state[self.registry.set_of(action).index()];
            let queued = std::mem::take(&mut self.queue[i]);
            let value = match value_type {
                ValueType::Button => {
                    let down = on && (self.tracks[i].down || queued.presses > 0);
                    let track = &mut self.tracks[i];
                    track.held = if down { track.held + 1 } else { 0 };
                    ActionValue::Button(ButtonState {
                        down,
                        presses: queued.presses,
                        releases: queued.releases,
                        held: track.held,
                    })
                }
                ValueType::Delta2 => ActionValue::Delta2(queued.delta),
                _ if !on => ActionValue::rest(value_type),
                _ => self.axis_value(action),
            };
            values.push(value);
        }
        InputSnapshot::from_values(values)
    }

    // --- Internals ---

    fn resolve(&self, key: KeyMatch) -> Scancode {
        match key {
            KeyMatch::Position(s) => s,
            KeyMatch::Label { keycode, fallback } => {
                self.labels.get(&keycode).copied().unwrap_or(fallback)
            }
        }
    }

    fn owned_input(&self, input: Input) -> Vec<Owned> {
        match input {
            Input::Key(m) => vec![Owned::Key(self.resolve(m))],
            Input::MouseButton(b) => vec![Owned::Mouse(b)],
            Input::WheelUp => vec![Owned::WheelUp],
            Input::WheelDown => vec![Owned::WheelDown],
            Input::MouseMotion => vec![Owned::MouseMotion],
            Input::Wheel => vec![Owned::Wheel],
            Input::GamepadButton(b) => vec![Owned::PadButton(b)],
            Input::GamepadAxis(a) => vec![Owned::PadAxis(a)],
            Input::GamepadStick(s) => {
                let (x, y) = s.axes();
                vec![Owned::PadAxis(x), Owned::PadAxis(y)]
            }
            Input::GamepadStickDirection(s, d) => vec![Owned::PadDirection(s, d)],
            Input::GamepadDpad => DPAD.into_iter().map(Owned::PadButton).collect(),
            Input::JoystickButton { guid, index } => vec![Owned::JoyButton(guid, index)],
            Input::JoystickAxis { guid, index } => vec![Owned::JoyAxis(guid, index)],
            Input::JoystickHat {
                guid,
                index,
                direction,
            } => vec![Owned::JoyHat(guid, index, direction)],
        }
    }

    fn owned_keys(&self, source: Source) -> Vec<Owned> {
        match source {
            Source::Input(input) => self.owned_input(input),
            Source::KeyAxis { negative, positive } => negative
                .into_iter()
                .chain([positive])
                .map(|k| Owned::Key(self.resolve(k)))
                .collect(),
            Source::KeyVector {
                up,
                down,
                left,
                right,
            } => [up, down, left, right]
                .into_iter()
                .map(|k| Owned::Key(self.resolve(k)))
                .collect(),
        }
    }

    fn owns(&self, action: ActionId, key: Owned) -> bool {
        self.owners.get(&key) == Some(&action)
    }

    fn key_down(&self, action: ActionId, key: KeyMatch) -> bool {
        let s = self.resolve(key);
        self.owns(action, Owned::Key(s)) && self.keys.contains(&s)
    }

    /// The combined state of a button action from its bindings.
    fn button_down(&self, action: ActionId) -> bool {
        self.bindings
            .of(action)
            .iter()
            .enumerate()
            .any(|(index, (_, binding))| {
                let Source::Input(input) = binding.source else {
                    return false;
                };
                let owned = self.owned_input(input);
                if !owned.iter().all(|&k| self.owns(action, k)) {
                    return false;
                }
                match input {
                    Input::Key(m) => self.keys.contains(&self.resolve(m)),
                    Input::MouseButton(b) => self.mouse.contains(&b),
                    Input::WheelUp => self.pulse == Some(Owned::WheelUp),
                    Input::WheelDown => self.pulse == Some(Owned::WheelDown),
                    Input::GamepadButton(b) => self.pads.iter().any(|p| p.buttons.contains(&b)),
                    Input::GamepadAxis(_)
                    | Input::GamepadStickDirection(..)
                    | Input::JoystickAxis { .. } => self
                        .analog_down
                        .iter()
                        .any(|&(a, i, _)| a == action && i == index),
                    Input::JoystickButton { guid, index } => self
                        .joysticks
                        .iter()
                        .any(|j| j.guid == guid && j.buttons.contains(&index)),
                    Input::JoystickHat {
                        guid,
                        index,
                        direction,
                    } => self.joysticks.iter().any(|j| {
                        j.guid == guid && j.hats.get(&index).is_some_and(|d| d.contains(&direction))
                    }),
                    Input::MouseMotion
                    | Input::Wheel
                    | Input::GamepadStick(_)
                    | Input::GamepadDpad => false,
                }
            })
    }

    /// Recomputes every button action's combined state, giving edges unless `silent`.
    fn update_buttons(&mut self, silent: bool) {
        for i in 0..self.registry.action_count() {
            let action = ActionId(i as u32);
            if self.registry.value_type(action) != ValueType::Button {
                continue;
            }
            let down = self.button_down(action);
            let track = &mut self.tracks[i];
            if down == track.down {
                continue;
            }
            track.down = down;
            if down {
                track.silent = silent;
                if !silent {
                    self.frame[i].presses += 1;
                }
            } else {
                if !silent && !track.silent {
                    self.frame[i].releases += 1;
                }
                track.silent = false;
            }
        }
    }

    /// One whole wheel step: a press and a release of the wheel button.
    fn pulse(&mut self, key: Owned) {
        self.pulse = Some(key);
        self.update_buttons(false);
        self.pulse = None;
        self.update_buttons(false);
    }

    fn add_delta(&mut self, key: Owned, delta: Vec2) {
        if let Some(&action) = self.owners.get(&key)
            && self.registry.value_type(action) == ValueType::Delta2
        {
            self.frame[action.index()].delta += delta;
        }
    }

    fn tuned_delta(&self, action: ActionId, delta: Vec2) -> Vec2 {
        let t = self.tuning[action.index()];
        let mut d = delta * t.sensitivity;
        if t.invert_x {
            d.x = -d.x;
        }
        if t.invert_y {
            d.y = -d.y;
        }
        d
    }

    /// The value an analog input bound to a button reads on one device, after the dead zone
    /// and curve.
    fn analog_button_value(&self, binding: &Binding, device: DeviceId) -> Option<f32> {
        let Source::Input(input) = binding.source else {
            return None;
        };
        match input {
            Input::GamepadAxis(axis) => {
                let pad = self.pads.iter().find(|p| p.id == device)?;
                Some(tune_1d(pad.axes[axis.index()], binding))
            }
            Input::GamepadStickDirection(stick, direction) => {
                let pad = self.pads.iter().find(|p| p.id == device)?;
                Some(tune_2d(stick_raw(pad, stick), binding).dot(direction.vector()))
            }
            Input::JoystickAxis { guid, index } => {
                let j = self
                    .joysticks
                    .iter()
                    .find(|j| j.id == device && j.guid == guid)?;
                Some(tune_1d(j.axes.get(&index).copied().unwrap_or(0.0), binding))
            }
            _ => None,
        }
    }

    /// Applies the press and release thresholds of every analog button binding on one
    /// device to its current values.
    fn update_analog(&mut self, device: DeviceId) {
        for i in 0..self.registry.action_count() {
            let action = ActionId(i as u32);
            if self.registry.value_type(action) != ValueType::Button {
                continue;
            }
            let found: Vec<(usize, f32, f32, f32)> = self
                .bindings
                .of(action)
                .iter()
                .enumerate()
                .filter_map(|(index, (_, b))| {
                    self.analog_button_value(b, device)
                        .map(|v| (index, v, b.press, b.release))
                })
                .collect();
            for (index, value, press, release) in found {
                let key = (action, index, device);
                let down = self.analog_down.contains(&key);
                if !down && value >= press {
                    self.analog_down.insert(key);
                } else if down && value < release {
                    self.analog_down.remove(&key);
                }
            }
        }
    }

    /// A 1D or 2D axis action's value from the current held state: the input with the
    /// largest magnitude after tuning wins, the first in tie-breaking order on a tie.
    fn axis_value(&self, action: ActionId) -> ActionValue {
        let tuning = self.tuning[action.index()];
        let value_type = self.registry.value_type(action);
        let mut best = Vec2::ZERO;
        let mut consider = |v: Vec2| {
            if v.length() > best.length() {
                best = v;
            }
        };
        for (_, binding) in self.bindings.of(action).iter() {
            let owned = self.owned_keys(binding.source);
            if !owned.iter().all(|&k| self.owns(action, k)) {
                // A partly shadowed key group still drives the action from its own keys.
                if !matches!(
                    binding.source,
                    Source::KeyAxis { .. } | Source::KeyVector { .. }
                ) {
                    continue;
                }
            }
            match (binding.source, value_type) {
                (Source::KeyAxis { negative, positive }, ValueType::Axis1(_)) => {
                    let pos = f32::from(u8::from(self.key_down(action, positive)));
                    let neg =
                        negative.map_or(0.0, |k| f32::from(u8::from(self.key_down(action, k))));
                    consider(invert(Vec2::new(pos - neg, 0.0), tuning));
                }
                (
                    Source::KeyVector {
                        up,
                        down,
                        left,
                        right,
                    },
                    ValueType::Axis2,
                ) => {
                    let on = |k| f32::from(u8::from(self.key_down(action, k)));
                    let v = Vec2::new(on(right) - on(left), on(up) - on(down));
                    consider(invert(v.normalize_or_zero(), tuning));
                }
                (Source::Input(Input::GamepadAxis(axis)), ValueType::Axis1(range)) => {
                    for pad in &self.pads {
                        let raw =
                            map_range(pad.axes[axis.index()], range, axis.is_trigger(), binding);
                        consider(tune_axis1(raw, binding, range, tuning));
                    }
                }
                (Source::Input(Input::JoystickAxis { guid, index }), ValueType::Axis1(range)) => {
                    for j in self.joysticks.iter().filter(|j| j.guid == guid) {
                        let read = j.axes.get(&index).copied().unwrap_or(0.0);
                        let raw = map_range(read, range, false, binding);
                        consider(tune_axis1(raw, binding, range, tuning));
                    }
                }
                (Source::Input(Input::GamepadDpad), ValueType::Axis2) => {
                    for pad in &self.pads {
                        let [up, down, left, right] =
                            DPAD.map(|b| f32::from(u8::from(pad.buttons.contains(&b))));
                        let v = Vec2::new(right - left, up - down);
                        consider(invert(v.normalize_or_zero(), tuning));
                    }
                }
                (Source::Input(Input::GamepadStick(stick)), ValueType::Axis2) => {
                    for pad in &self.pads {
                        let v = tune_2d(stick_raw(pad, stick), binding) * tuning.sensitivity;
                        consider(invert(v.clamp_length_max(1.0), tuning));
                    }
                }
                _ => {}
            }
        }
        match value_type {
            ValueType::Axis1(_) => ActionValue::Axis1(best.x),
            _ => ActionValue::Axis2(best),
        }
    }
}

fn stick_raw(pad: &Pad, stick: Stick) -> Vec2 {
    let (x, y) = stick.axes();
    Vec2::new(pad.axes[x.index()], pad.axes[y.index()])
}

/// Rescales a magnitude so the dead zone reads 0 and the rest starts at 0, then applies
/// the curve.
fn shape(magnitude: f32, binding: &Binding) -> f32 {
    let dz = binding.dead_zone.clamp(0.0, 1.0);
    if magnitude <= dz || dz >= 1.0 {
        return 0.0;
    }
    binding
        .curve
        .apply(((magnitude - dz) / (1.0 - dz)).min(1.0))
}

fn tune_1d(value: f32, binding: &Binding) -> f32 {
    value.signum() * shape(value.abs(), binding)
}

fn tune_2d(value: Vec2, binding: &Binding) -> Vec2 {
    let m = value.length();
    if m == 0.0 {
        return Vec2::ZERO;
    }
    value * (shape(m, binding) / m)
}

/// Maps an analog input onto a 1D axis action's range (ENG-PLAT, Input range).
fn map_range(value: f32, range: AxisRange, trigger: bool, binding: &Binding) -> f32 {
    match range {
        AxisRange::Signed => value,
        AxisRange::Positive if trigger => value,
        AxisRange::Positive if binding.full_range => (value + 1.0) / 2.0,
        AxisRange::Positive => value.max(0.0),
    }
}

/// Dead zone, curve, sensitivity, clamp, and invert of a 1D axis, as a vector along x.
fn tune_axis1(raw: f32, binding: &Binding, range: AxisRange, tuning: Tuning) -> Vec2 {
    let v = tune_1d(raw, binding) * tuning.sensitivity;
    let v = match range {
        AxisRange::Signed => v.clamp(-1.0, 1.0),
        AxisRange::Positive => v.clamp(0.0, 1.0),
    };
    if range == AxisRange::Signed {
        invert(Vec2::new(v, 0.0), tuning)
    } else {
        Vec2::new(v, 0.0)
    }
}

fn invert(mut v: Vec2, tuning: Tuning) -> Vec2 {
    if tuning.invert_x {
        v.x = -v.x;
    }
    if tuning.invert_y {
        v.y = -v.y;
    }
    v
}

#[cfg(test)]
mod tests;
