//! The engine-defined action that opens the debug console (ENG-PLAT, Actions; ENG-DIAG,
//! Debug views and the debug console). It lives in this crate, so only a development build,
//! which links it, registers the action.

use mudwright_platform::{
    ActionId, ActionRegistry, ActionSetId, Binding, Bindings, DeviceType, Scancode, Slot, ValueType,
};

/// The name of the console's action in the engine's action set.
pub const CONSOLE_ACTION: &str = "console";

/// The console's default key. Function keys reach actions while a text field has focus
/// (ENG-PLAT, Text input), so the same key closes the console while its input line has it.
pub const CONSOLE_KEY: Scancode = Scancode::F2;

/// Registers the console's action in the engine's action set, which every state enables.
pub fn register_console_action(registry: &mut ActionRegistry) -> ActionId {
    registry.add_action(
        ActionSetId::ENGINE,
        CONSOLE_ACTION,
        ValueType::Button,
        false,
    )
}

/// Gives the console's action its default key, unless it has a keyboard binding already.
pub fn bind_console_default(action: ActionId, bindings: &mut Bindings) {
    let bound = [Slot::Primary, Slot::Secondary].iter().any(|&s| {
        bindings
            .of(action)
            .get(DeviceType::KeyboardMouse, s)
            .is_some()
    });
    if !bound {
        bindings.set(action, Slot::Primary, Some(Binding::key(CONSOLE_KEY)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // req: ENG-DIAG-013
    #[test]
    fn the_console_action_is_in_the_engine_set_with_its_default_key() {
        let mut registry = ActionRegistry::new();
        let action = register_console_action(&mut registry);
        assert_eq!(
            registry.action(ActionSetId::ENGINE, CONSOLE_ACTION),
            Some(action)
        );
        let mut bindings = Bindings::new(&registry);
        bind_console_default(action, &mut bindings);
        assert_eq!(
            bindings
                .of(action)
                .get(DeviceType::KeyboardMouse, Slot::Primary),
            Some(&Binding::key(CONSOLE_KEY))
        );
        // A game's own binding stays.
        bindings.set(action, Slot::Primary, Some(Binding::key(Scancode::F11)));
        bind_console_default(action, &mut bindings);
        assert_eq!(
            bindings
                .of(action)
                .get(DeviceType::KeyboardMouse, Slot::Primary),
            Some(&Binding::key(Scancode::F11))
        );
    }
}
