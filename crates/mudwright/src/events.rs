//! A game's handler for the platform's window and device events (ENG-PLAT, OS events and
//! Input devices): focus, visibility, the window's size and scale, the device type the
//! player last used, and gamepads connected and disconnected. Input reaches games through
//! actions, and close requests through the close handler, so neither comes here.

use mudwright_ecs::World;
use mudwright_platform::PlatformEvent;
use mudwright_screens::Screens;

use crate::states::StateId;

/// What a game's event handler reads and can do.
pub struct EventCx<'a> {
    /// The application state the frame's ticks ran in.
    pub state: StateId,
    /// The screens, which the handler opens and closes like game code, such as a pausing
    /// screen on focus loss.
    pub screens: &'a mut Screens,
    /// The world, where one is loaded, for messages to the player (ENG-UI, Notifications).
    pub world: Option<&'a World>,
}

/// A game's event handler, called with each of the frame's window and device events in
/// order, after step 3 and before the screens declare in step 4, so a screen it opens opens
/// at the end of the same frame's step 4.
pub type EventHandler = Box<dyn FnMut(&mut EventCx<'_>, &PlatformEvent)>;

/// Whether an event goes to a game's event handler: every event but input and close
/// requests.
pub fn for_game(event: &PlatformEvent) -> bool {
    !matches!(
        event,
        PlatformEvent::Device(_)
            | PlatformEvent::Pointer(_)
            | PlatformEvent::Text(_)
            | PlatformEvent::CloseRequested
            | PlatformEvent::QuitRequested
    )
}

/// Calls `handler` with each of `events` that goes to a game, in order.
pub fn pass_events(handler: &mut EventHandler, events: &[PlatformEvent], cx: &mut EventCx<'_>) {
    for event in events.iter().filter(|e| for_game(e)) {
        handler(cx, event);
    }
}

#[cfg(test)]
mod tests {
    use mudwright_platform::{DeviceEvent, DeviceId, DeviceType, MouseButton};

    use super::*;

    #[test]
    fn a_handler_gets_window_and_device_changes_in_order_and_no_input() {
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = seen.clone();
        let mut handler: EventHandler = Box::new(move |cx, e| {
            log.borrow_mut().push((cx.state, e.clone()));
        });
        let events = [
            PlatformEvent::Device(DeviceEvent::MouseButton {
                button: MouseButton::Left,
                down: true,
            }),
            PlatformEvent::FocusLost,
            PlatformEvent::Text("e".to_owned()),
            PlatformEvent::CloseRequested,
            PlatformEvent::LastUsedChanged(DeviceType::Gamepad),
            PlatformEvent::QuitRequested,
            PlatformEvent::GamepadDisconnected(DeviceId(3)),
        ];
        let mut screens = Screens::new();
        let mut cx = EventCx {
            state: StateId::PLAY,
            screens: &mut screens,
            world: None,
        };
        pass_events(&mut handler, &events, &mut cx);
        let expected = [
            PlatformEvent::FocusLost,
            PlatformEvent::LastUsedChanged(DeviceType::Gamepad),
            PlatformEvent::GamepadDisconnected(DeviceId(3)),
        ]
        .map(|e| (StateId::PLAY, e));
        assert_eq!(*seen.borrow(), expected);
    }
}
