//! Input prompts (ENG-UI, Widgets): an action's binding for the device type the player last
//! used, so prompts switch when the player picks up another device (ENG-PLAT-014).

use mudwright_platform::{ActionId, Slot};
use mudwright_ui::{Decl, Screen, WidgetId};

use crate::rebinding_screen::binding_text;
use crate::stack::ScreenCx;

/// The glyph of `action`'s binding for the device type the player last used: its primary
/// binding, else its secondary, named as the rebinding screen names it. `None` without a
/// binding of that type, or where the views hold no bindings.
pub fn prompt_glyph(cx: &ScreenCx<'_>, action: ActionId) -> Option<String> {
    let bindings = cx.rebinding()?.bindings().of(action);
    let device = cx.last_used();
    [Slot::Primary, Slot::Secondary]
        .into_iter()
        .find_map(|slot| bindings.get(device, slot))
        .map(|b| binding_text(cx.texts(), b))
}

/// Declares the input prompt of `action` for the device type the player last used; an
/// action without a binding of that type shows an empty prompt.
pub fn input_prompt(
    cx: &ScreenCx<'_>,
    s: &mut Screen<'_>,
    decl: Decl,
    action: ActionId,
) -> WidgetId {
    let glyph = prompt_glyph(cx, action).unwrap_or_default();
    s.input_prompt(decl, &glyph)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use mudwright_platform::{
        ActionRegistry, Binding, Bindings, DeviceType, GamepadButton, Input, Scancode, ValueType,
    };
    use mudwright_ui::{Key, Ui, Viewport};

    use super::*;
    use crate::rebinding::Rebinding;
    use crate::settings::Settings;
    use crate::stack::{ScreenDecl, Screens, Views};

    #[test]
    fn a_prompt_shows_the_binding_of_the_device_type_last_used() {
        let mut registry = ActionRegistry::new();
        let set = registry.add_set("on_foot");
        let interact = registry.add_action(set, "interact", ValueType::Button, false);
        let jump = registry.add_action(set, "jump", ValueType::Button, false);
        let mut bindings = Bindings::new(&registry);
        bindings.set(interact, Slot::Primary, Some(Binding::key(Scancode::E)));
        let west = Input::GamepadButton(GamepadButton::West);
        bindings.set(interact, Slot::Secondary, Some(Binding::input(west)));
        bindings.set(jump, Slot::Primary, Some(Binding::key(Scancode::SPACE)));
        let rebinding = Rebinding::new(registry, bindings, Vec::new());
        let mut screens = Screens::new();
        let declared = Rc::new(Cell::new(0));
        let count = declared.clone();
        let code = move |cx: &mut ScreenCx<'_>, s: &mut Screen<'_>| {
            input_prompt(cx, s, Decl::new().key(Key::Name("interact")), interact);
            input_prompt(cx, s, Decl::new().key(Key::Name("jump")), jump);
            count.set(count.get() + 1);
        };
        screens.register("hud", ScreenDecl::overlay(), code);
        screens.show_in_every_state("hud");
        screens.set_state(&[], false, false);
        let settings = Settings::<()>::new();
        let mut ui = Ui::new();
        let mut frame = |device| {
            ui.begin_frame(Viewport::new(1920, 1080));
            let views = Views::new(&settings)
                .with_rebinding(&rebinding)
                .with_device(device);
            screens.declare(&mut ui, views);
            ui.end_frame();
            let text = |name| {
                let id = mudwright_ui::WidgetId::root("hud").child(Key::Name(name));
                ui.text("hud", id).map(str::to_owned)
            };
            (text("interact"), text("jump"))
        };
        let e = Some("E".to_owned());
        let space = Some("Space".to_owned());
        assert_eq!(frame(DeviceType::KeyboardMouse), (e.clone(), space));
        // The secondary binding stands in for a missing primary; no binding shows nothing.
        let empty = Some(String::new());
        let pad = (Some("text.input_button_west".to_owned()), empty.clone());
        assert_eq!(frame(DeviceType::Gamepad), pad);
        assert_eq!(frame(DeviceType::Joystick), (empty.clone(), empty));
        assert_eq!(frame(DeviceType::KeyboardMouse).0, e);
        assert_eq!(declared.get(), 4);
    }
}
