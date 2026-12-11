//! The menu action set (ENG-UI, Navigation): the actions every screen uses, which the engine
//! registers and games bind in their default bindings like any action, and the step 1 routing
//! of their edges to the screen holding input focus.

use std::time::Duration;

use mudwright_core::math::Vec2;
use mudwright_platform::{
    ActionId, ActionRegistry, ActionSetId, ActionValue, DeviceType, InputMapper, ValueType,
};

use crate::stack::ScreenInput;

/// How long a stick direction is held before the UI toolkit repeats its navigation.
pub const NAV_REPEAT_DELAY: Duration = Duration::from_millis(400);
/// How often the UI toolkit repeats a held stick direction's navigation after the delay.
pub const NAV_REPEAT_INTERVAL: Duration = Duration::from_millis(100);

/// The UI toolkit's repeat of navigation from a gamepad, which has no OS repeat (ENG-UI,
/// Menu actions): a direction moves focus once when the stick passes half its range, again
/// after [`NAV_REPEAT_DELAY`], and then every [`NAV_REPEAT_INTERVAL`] while held.
#[derive(Debug, Default, Clone)]
pub struct NavRepeat {
    /// The direction held, as a unit vector along one axis.
    held: Option<Vec2>,
    /// How long it has been held.
    time: Duration,
    /// When its next repeat is due.
    next: Duration,
}

impl NavRepeat {
    /// The navigation steps of a frame `frame_time` long with the stick at `value`.
    pub(crate) fn steps(&mut self, value: Vec2, frame_time: Duration) -> (Vec2, u32) {
        let dir = if value.x.abs() >= value.y.abs() {
            Vec2::new(value.x.signum(), 0.0)
        } else {
            Vec2::new(0.0, value.y.signum())
        };
        if value.x.abs().max(value.y.abs()) <= 0.5 {
            self.held = None;
            return (dir, 0);
        }
        if self.held != Some(dir) {
            self.held = Some(dir);
            self.time = Duration::ZERO;
            self.next = NAV_REPEAT_DELAY;
            return (dir, 1);
        }
        self.time += frame_time;
        let mut steps = 0;
        while self.time >= self.next {
            steps += 1;
            self.next += NAV_REPEAT_INTERVAL;
        }
        (dir, steps)
    }
}

/// The menu action set's name.
pub const MENU_SET: &str = "menu";

/// The menu action set and its actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuActions {
    /// The set.
    pub set: ActionSetId,
    /// A 2D axis that moves focus, with key repeat.
    pub navigate: ActionId,
    /// Activates the focused widget.
    pub confirm: ActionId,
    /// Closes the topmost modal screen, unless it handles back itself.
    pub back: ActionId,
    /// The previous page, such as a tab.
    pub previous_page: ActionId,
    /// The next page.
    pub next_page: ActionId,
}

impl MenuActions {
    /// Registers the menu action set. A game registering a set of the same name panics.
    pub fn register(registry: &mut ActionRegistry) -> Self {
        let set = registry.add_set(MENU_SET);
        let mut add =
            |name, value_type, repeats| registry.add_action(set, name, value_type, repeats);
        Self {
            set,
            navigate: add("navigate", ValueType::Axis2, true),
            confirm: add("confirm", ValueType::Button, false),
            back: add("back", ValueType::Button, false),
            previous_page: add("previous_page", ValueType::Button, true),
            next_page: add("next_page", ValueType::Button, true),
        }
    }

    /// Step 1, after the frame's device events reached the mapper and the screens: the menu
    /// actions' edges since the previous frame go to the screen holding input focus, which
    /// consumes them. Each step of navigate moves in the direction held, then each confirm
    /// press activates and each back press goes back. Keys step by their presses and OS
    /// repeats; while a gamepad is the device last used, `repeat` steps a held stick over
    /// the frame's `frame_time`.
    pub fn route(
        &self,
        repeat: &mut NavRepeat,
        frame_time: Duration,
        mapper: &mut InputMapper,
        input: &mut ScreenInput<'_>,
    ) {
        let navigate = mapper.read(self.navigate);
        let v = match navigate.value {
            ActionValue::Axis2(v) => v,
            _ => Vec2::ZERO,
        };
        let (dir, steps) = if mapper.last_used() == DeviceType::Gamepad {
            repeat.steps(v, frame_time)
        } else {
            *repeat = NavRepeat::default();
            (v, navigate.steps)
        };
        if input.holder().is_none() {
            return;
        }
        if dir != Vec2::ZERO {
            for _ in 0..steps {
                input.navigate(dir);
            }
        }
        for _ in 0..mapper.read(self.confirm).presses {
            input.confirm();
        }
        for _ in 0..mapper.read(self.back).presses {
            input.back();
        }
        for action in [self.navigate, self.confirm, self.back] {
            mapper.consume(action);
        }
    }
}
