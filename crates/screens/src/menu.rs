//! The menu action set (ENG-UI, Navigation): the actions every screen uses, which the engine
//! registers and games bind in their default bindings like any action, and the step 1 routing
//! of their edges to the screen holding input focus.

use mudwright_core::math::Vec2;
use mudwright_platform::{
    ActionId, ActionRegistry, ActionSetId, ActionValue, InputMapper, ValueType,
};

use crate::stack::ScreenInput;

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
    /// press activates and each back press goes back. The toolkit's own repeat of a held
    /// stick comes with ENG-PLAT-038.
    pub fn route(&self, mapper: &mut InputMapper, input: &mut ScreenInput<'_>) {
        if input.holder().is_none() {
            return;
        }
        let navigate = mapper.read(self.navigate);
        if let ActionValue::Axis2(v) = navigate.value
            && v != Vec2::ZERO
        {
            for _ in 0..navigate.steps {
                input.navigate(v);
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
