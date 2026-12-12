//! The player's rebinding (ENG-UI, Default screens, Rebinding; ENG-PLAT, Default bindings and
//! overrides): the bindings in use, made of the default bindings and the player's overrides,
//! the conflict a new binding would cause within its set, swapping and resetting, the inputs
//! the engine reserves, and the input a listening screen receives. The facade owns it and
//! carries out the requests the rebinding screens make.

use mudwright_platform::{
    ActionId, ActionRegistry, ActionSetId, Binding, Bindings, DPAD, DeviceEvent, DeviceId,
    DeviceType, Direction, GamepadAxis, GamepadButton, Input, JoystickGuid, KeyMatch, Keycode,
    OverrideValue, Overrides, Scancode, Slot, Source, Stick, ValueType, rebound_key,
};

/// The share of an axis's range past which a listening screen counts it as pressed.
const PRESS: f32 = 0.5;

/// The keycode of the Escape key.
const ESCAPE: Keycode = Keycode::from_char('\u{1b}');

/// Whether a binding uses an input the engine reserves for back: the Escape key or a
/// gamepad's Start button (ENG-UI-033).
pub fn is_reserved(binding: &Binding) -> bool {
    let key = |m: KeyMatch| match m {
        KeyMatch::Position(s) => s == Scancode::ESCAPE,
        KeyMatch::Label { keycode, fallback } => keycode == ESCAPE || fallback == Scancode::ESCAPE,
    };
    match binding.source {
        Source::Input(Input::Key(m)) => key(m),
        Source::Input(input) => input == Input::GamepadButton(GamepadButton::Start),
        Source::KeyAxis { negative, positive } => negative.into_iter().chain([positive]).any(key),
        Source::KeyVector {
            up,
            down,
            left,
            right,
        } => [up, down, left, right].into_iter().any(key),
    }
}

/// An input pressed while a screen listens for one (ENG-PLAT, Bindings).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pressed {
    /// A key, with the label the layout gives it.
    Key {
        scancode: Scancode,
        keycode: Keycode,
    },
    /// Any other input: a mouse button or wheel step, a gamepad button, a stick direction or
    /// trigger past half its range, or a joystick's button, hat direction, or axis past half
    /// its range.
    Input(Input),
}

impl Pressed {
    /// The input an event presses, if any; `guid` names a connected joystick. A release, a
    /// key repeat, or an axis within half its range presses none.
    pub fn of(
        event: &DeviceEvent,
        guid: impl Fn(DeviceId) -> Option<JoystickGuid>,
    ) -> Option<Self> {
        let input = match *event {
            DeviceEvent::Key {
                scancode,
                keycode,
                down: true,
                repeat: false,
            } => return Some(Self::Key { scancode, keycode }),
            DeviceEvent::MouseButton { button, down: true } => Input::MouseButton(button),
            DeviceEvent::Wheel { delta } if delta.y >= PRESS => Input::WheelUp,
            DeviceEvent::Wheel { delta } if delta.y <= -PRESS => Input::WheelDown,
            DeviceEvent::GamepadButton {
                button, down: true, ..
            } => Input::GamepadButton(button),
            DeviceEvent::GamepadAxis { axis, value, .. } if value.abs() >= PRESS => {
                let toward = |positive, negative| if value > 0.0 { positive } else { negative };
                match axis {
                    GamepadAxis::LeftX => Input::GamepadStickDirection(
                        Stick::Left,
                        toward(Direction::Right, Direction::Left),
                    ),
                    GamepadAxis::LeftY => Input::GamepadStickDirection(
                        Stick::Left,
                        toward(Direction::Up, Direction::Down),
                    ),
                    GamepadAxis::RightX => Input::GamepadStickDirection(
                        Stick::Right,
                        toward(Direction::Right, Direction::Left),
                    ),
                    GamepadAxis::RightY => Input::GamepadStickDirection(
                        Stick::Right,
                        toward(Direction::Up, Direction::Down),
                    ),
                    GamepadAxis::LeftTrigger | GamepadAxis::RightTrigger => {
                        Input::GamepadAxis(axis)
                    }
                }
            }
            DeviceEvent::JoystickButton {
                joystick,
                index,
                down: true,
            } => Input::JoystickButton {
                guid: guid(joystick)?,
                index,
            },
            DeviceEvent::JoystickHat {
                joystick,
                index,
                ref directions,
            } => Input::JoystickHat {
                guid: guid(joystick)?,
                index,
                direction: *directions.first()?,
            },
            DeviceEvent::JoystickAxis {
                joystick,
                index,
                value,
            } if value.abs() >= PRESS => Input::JoystickAxis {
                guid: guid(joystick)?,
                index,
            },
            _ => return None,
        };
        Some(Self::Input(input))
    }

    /// Whether it is an input the engine reserves for back (ENG-UI-033).
    pub fn is_reserved(self) -> bool {
        match self {
            Self::Key { scancode, keycode } => scancode == Scancode::ESCAPE || keycode == ESCAPE,
            Self::Input(input) => input == Input::GamepadButton(GamepadButton::Start),
        }
    }

    /// The binding it makes for a slot of `device` on an action of `value_type`, keeping the
    /// match kind and tuning of the binding it replaces; none when it doesn't fit there, as a
    /// key doesn't fit a 2D axis and no single input is a combination (ENG-PLAT-039).
    pub fn binding(
        self,
        device: DeviceType,
        value_type: ValueType,
        replaced: Option<&Binding>,
    ) -> Option<Binding> {
        let input = match (self, value_type) {
            (Self::Key { scancode, keycode }, _) => {
                let b = rebound_key(replaced, scancode, keycode);
                return b.fits(device, value_type).then_some(b);
            }
            (Self::Input(Input::GamepadStickDirection(stick, _)), ValueType::Axis2) => {
                Input::GamepadStick(stick)
            }
            (Self::Input(Input::GamepadButton(b)), ValueType::Axis2) if DPAD.contains(&b) => {
                Input::GamepadDpad
            }
            (Self::Input(Input::GamepadStickDirection(stick, d)), ValueType::Axis1(_)) => {
                let (x, y) = stick.axes();
                Input::GamepadAxis(match d {
                    Direction::Left | Direction::Right => x,
                    Direction::Up | Direction::Down => y,
                })
            }
            (Self::Input(input), _) => input,
        };
        let source = Source::Input(input);
        let b = replaced.map_or(Binding::new(source), |r| Binding { source, ..*r });
        b.fits(device, value_type).then_some(b)
    }
}

/// A new binding that uses an input another binding in its set already uses, waiting for the
/// player to swap or cancel (ENG-UI-032).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Conflict {
    /// The action being rebound.
    pub action: ActionId,
    /// The device type of its slot.
    pub device: DeviceType,
    /// The slot.
    pub slot: Slot,
    /// The binding asked for.
    pub binding: Binding,
    /// The action already using the input: `action` itself when its other slot does.
    pub with: ActionId,
    /// The slot of `with` that a swap gives the slot's current binding; none when a swap
    /// isn't possible, because the input is part of a key group or the current binding
    /// doesn't fit `with`.
    pub swap: Option<Slot>,
}

/// A change of the bindings that a screen asks for while it declares its widgets, which the
/// facade carries out with [`Rebinding::request`] at the end of step 4.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BindingRequest {
    /// Bind one slot; a conflict waits for [`Self::Swap`] or [`Self::Cancel`] instead.
    Bind {
        action: ActionId,
        device: DeviceType,
        slot: Slot,
        binding: Binding,
    },
    /// Carry out the waiting conflict as a swap.
    Swap,
    /// Drop the waiting conflict.
    Cancel,
    /// Reset an action to its default bindings.
    Reset(ActionId),
    /// Reset every rebindable set to its default bindings.
    ResetAll,
}

/// The bindings in use: the default bindings with the player's overrides applied.
#[derive(Debug, Clone)]
pub struct Rebinding {
    registry: ActionRegistry,
    rebindable: Vec<ActionSetId>,
    defaults: Bindings,
    overrides: Overrides,
    bindings: Bindings,
    conflict: Option<Conflict>,
}

impl Rebinding {
    /// The default bindings without overrides; the rebinding screen lists the actions of the
    /// `rebindable` sets, in order.
    pub fn new(registry: ActionRegistry, defaults: Bindings, rebindable: Vec<ActionSetId>) -> Self {
        Self {
            registry,
            rebindable,
            bindings: defaults.clone(),
            defaults,
            overrides: Overrides::new(),
            conflict: None,
        }
    }

    /// The registered actions and sets.
    pub fn registry(&self) -> &ActionRegistry {
        &self.registry
    }

    /// The sets the game marks rebindable.
    pub fn rebindable(&self) -> &[ActionSetId] {
        &self.rebindable
    }

    /// The bindings in use, for the input mapper.
    pub fn bindings(&self) -> &Bindings {
        &self.bindings
    }

    /// The default bindings, which overrides never change (ENG-PLAT-019).
    pub fn defaults(&self) -> &Bindings {
        &self.defaults
    }

    /// The player's overrides.
    pub fn overrides(&self) -> &Overrides {
        &self.overrides
    }

    /// The conflict waiting for the player, if any.
    pub fn conflict(&self) -> Option<&Conflict> {
        self.conflict.as_ref()
    }

    /// Replaces the default bindings, as reloaded content does, keeping the overrides.
    pub fn set_defaults(&mut self, defaults: Bindings) {
        self.defaults = defaults;
        self.rebuild();
    }

    /// Replaces the player's overrides, as a settings file holds them. An override that
    /// would change a reserved slot or bind a reserved input is dropped with a warning, so
    /// Escape and Start stay bound to back (ENG-UI-033); returns how many were dropped.
    pub fn set_overrides(&mut self, mut overrides: Overrides) -> usize {
        let before = overrides.bindings.len();
        overrides.bindings.retain(|o| {
            let action = self
                .registry
                .set(&o.set)
                .and_then(|set| self.registry.action(set, &o.action));
            let binds_reserved = matches!(o.value, OverrideValue::Bound(b) if is_reserved(&b));
            let keep = !binds_reserved
                && action.is_none_or(|a| !self.is_reserved(a, o.device, o.slot));
            if !keep {
                let (set, action) = (&o.set, &o.action);
                log::warn!("binding override for `{set}.{action}` dropped: Escape and Start stay bound to back");
            }
            keep
        });
        self.overrides = overrides;
        self.conflict = None;
        self.rebuild();
        before - self.overrides.bindings.len()
    }

    /// Whether a slot holds a reserved input, so the player can't change it (ENG-UI-033).
    pub fn is_reserved(&self, action: ActionId, device: DeviceType, slot: Slot) -> bool {
        let held = |b: &Bindings| b.of(action).get(device, slot).is_some_and(is_reserved);
        held(&self.bindings) || held(&self.defaults)
    }

    /// The conflict that binding `binding` to a slot would cause in its set, if any.
    pub fn conflict_for(
        &self,
        action: ActionId,
        device: DeviceType,
        slot: Slot,
        binding: &Binding,
    ) -> Option<Conflict> {
        let mut clashes = Vec::new();
        for &other in self.registry.actions_of(self.registry.set_of(action)) {
            for d in DeviceType::ALL {
                for s in [Slot::Primary, Slot::Secondary] {
                    if (other, d, s) == (action, device, slot) {
                        continue;
                    }
                    if let Some(b) = self.bindings.of(other).get(d, s)
                        && b.shares_input(binding)
                    {
                        clashes.push((other, d, s, *b));
                    }
                }
            }
        }
        let &(with, d, s, held) = clashes.first()?;
        let current = self.bindings.of(action).get(device, slot);
        let swap = (clashes.len() == 1
            && d == device
            && matches!(held.source, Source::Input(_))
            && !is_reserved(&held)
            && current.is_none_or(|c| c.fits(device, self.registry.value_type(with))))
        .then_some(s);
        Some(Conflict {
            action,
            device,
            slot,
            binding: *binding,
            with,
            swap,
        })
    }

    /// Carries out a screen's request, returning whether the bindings in use changed. A
    /// request that would change a reserved slot or bind a reserved input, or that names an
    /// action outside the rebindable sets, is refused with an error: no screen offers it.
    pub fn request(&mut self, request: BindingRequest) -> bool {
        match request {
            BindingRequest::Bind {
                action,
                device,
                slot,
                binding,
            } => {
                if let Err(reason) = self.check_bind(action, device, slot, &binding) {
                    let name = self.registry.action_name(action);
                    log::error!("rebinding `{name}` refused: {reason}");
                    return false;
                }
                self.conflict = self.conflict_for(action, device, slot, &binding);
                if self.conflict.is_some() {
                    return false;
                }
                self.set(action, device, slot, Some(binding));
                self.rebuild();
                true
            }
            BindingRequest::Swap => {
                let Some(c) = self.conflict.take() else {
                    return false;
                };
                let Some(other_slot) = c.swap else {
                    log::error!("a swap was asked of a conflict that offers none");
                    return false;
                };
                let previous = self.bindings.of(c.action).get(c.device, c.slot).copied();
                self.set(c.action, c.device, c.slot, Some(c.binding));
                self.set(c.with, c.device, other_slot, previous);
                self.rebuild();
                true
            }
            BindingRequest::Cancel => {
                self.conflict = None;
                false
            }
            BindingRequest::Reset(action) => {
                self.conflict = None;
                self.reset(action);
                true
            }
            BindingRequest::ResetAll => {
                self.conflict = None;
                let registry = &self.registry;
                let sets: Vec<&str> = self
                    .rebindable
                    .iter()
                    .map(|&s| registry.set_name(s))
                    .collect();
                self.overrides
                    .bindings
                    .retain(|o| !sets.contains(&o.set.as_str()));
                self.rebuild();
                true
            }
        }
    }

    fn check_bind(
        &self,
        action: ActionId,
        device: DeviceType,
        slot: Slot,
        binding: &Binding,
    ) -> Result<(), &'static str> {
        if !self.rebindable.contains(&self.registry.set_of(action)) {
            Err("its set isn't rebindable")
        } else if is_reserved(binding) || self.is_reserved(action, device, slot) {
            Err("Escape and Start stay bound to back")
        } else if !binding.fits(device, self.registry.value_type(action)) {
            Err("the binding doesn't fit the action or slot")
        } else {
            Ok(())
        }
    }

    fn set(&mut self, action: ActionId, device: DeviceType, slot: Slot, b: Option<Binding>) {
        let value = b.map_or(OverrideValue::Unbound, OverrideValue::Bound);
        self.overrides
            .set(&self.registry, action, device, slot, value);
    }

    /// Drops the action's overrides, then unbinds the other actions' overridden bindings that
    /// conflict with its defaults, so the defaults apply in full.
    fn reset(&mut self, action: ActionId) {
        let set = self
            .registry
            .set_name(self.registry.set_of(action))
            .to_owned();
        let name = self.registry.action_name(action).to_owned();
        self.overrides
            .bindings
            .retain(|o| !(o.set == set && o.action == name));
        self.rebuild();
        let defaults: Vec<Binding> = self.defaults.of(action).iter().map(|(_, b)| *b).collect();
        let mut clashing = Vec::new();
        for &other in self.registry.actions_of(self.registry.set_of(action)) {
            if other == action {
                continue;
            }
            for d in DeviceType::ALL {
                for s in [Slot::Primary, Slot::Secondary] {
                    let held = self.bindings.of(other).get(d, s);
                    if held.is_some_and(|h| defaults.iter().any(|b| b.shares_input(h))) {
                        clashing.push((other, d, s));
                    }
                }
            }
        }
        for (other, d, s) in clashing {
            self.set(other, d, s, None);
        }
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let (bindings, warnings) = self.overrides.apply(&self.registry, &self.defaults);
        for w in warnings {
            log::warn!("{w}");
        }
        self.bindings = bindings;
    }
}

#[cfg(test)]
mod tests;
