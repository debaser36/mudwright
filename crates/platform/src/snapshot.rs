//! The per-tick input snapshot: the simulation's whole view of input. It holds action
//! values only and exposes no device state (ENG-PLAT-016).

use mudwright_core::math::Vec2;

use crate::action::{ActionId, ActionRegistry, ValueType};

/// A button action's state on one tick.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ButtonState {
    /// Whether the action is down on this tick.
    pub down: bool,
    /// Presses since the previous tick.
    pub presses: u32,
    /// Releases since the previous tick.
    pub releases: u32,
    /// Consecutive ticks, up to and including this one, in which the action was down.
    pub held: u32,
}

/// One action's value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ActionValue {
    /// A button action's state.
    Button(ButtonState),
    /// A 1D axis value.
    Axis1(f32),
    /// A 2D axis value, length at most 1.
    Axis2(Vec2),
    /// The motion since the previous tick.
    Delta2(Vec2),
}

impl ActionValue {
    /// The resting value of an action of this type.
    pub fn rest(value_type: ValueType) -> Self {
        match value_type {
            ValueType::Button => Self::Button(ButtonState::default()),
            ValueType::Axis1(_) => Self::Axis1(0.0),
            ValueType::Axis2 => Self::Axis2(Vec2::ZERO),
            ValueType::Delta2 => Self::Delta2(Vec2::ZERO),
        }
    }
}

/// The value of every registered action on one tick. Reading an action as another value
/// type than it was registered with is a bug and panics.
#[derive(Debug, Clone, PartialEq)]
pub struct InputSnapshot {
    values: Vec<ActionValue>,
}

impl InputSnapshot {
    /// Every action at rest, as on a tick without input.
    pub fn at_rest(registry: &ActionRegistry) -> Self {
        Self {
            values: (0..registry.action_count())
                .map(|i| ActionValue::rest(registry.actions[i].value_type))
                .collect(),
        }
    }

    pub(crate) fn from_values(values: Vec<ActionValue>) -> Self {
        Self { values }
    }

    /// Sets one action's value, as a script of actions does (ENG-ARCH, Reproducibility).
    pub fn set(&mut self, action: ActionId, value: ActionValue) {
        let slot = &mut self.values[action.index()];
        assert!(
            std::mem::discriminant(slot) == std::mem::discriminant(&value),
            "action {action:?} set to a value of another type"
        );
        *slot = value;
    }

    /// An action's value.
    pub fn value(&self, action: ActionId) -> ActionValue {
        self.values[action.index()]
    }

    /// A button action's state.
    pub fn button(&self, action: ActionId) -> ButtonState {
        match self.value(action) {
            ActionValue::Button(b) => b,
            other => panic!("action {action:?} is not a button: {other:?}"),
        }
    }

    /// A 1D axis action's value.
    pub fn axis1(&self, action: ActionId) -> f32 {
        match self.value(action) {
            ActionValue::Axis1(v) => v,
            other => panic!("action {action:?} is not a 1D axis: {other:?}"),
        }
    }

    /// A 2D axis action's value.
    pub fn axis2(&self, action: ActionId) -> Vec2 {
        match self.value(action) {
            ActionValue::Axis2(v) => v,
            other => panic!("action {action:?} is not a 2D axis: {other:?}"),
        }
    }

    /// A 2D delta action's value.
    pub fn delta2(&self, action: ActionId) -> Vec2 {
        match self.value(action) {
            ActionValue::Delta2(v) => v,
            other => panic!("action {action:?} is not a 2D delta: {other:?}"),
        }
    }
}
