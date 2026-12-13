//! The transfer view: a guard's body opened beside the player's inventory, operated with only
//! a gamepad or only a keyboard through the menu actions, and its move actions.

use std::time::Duration;

use mudwright_core::math::Vec2;
use mudwright_core::serial::EntryRef;
use mudwright_platform::{
    ActionRegistry, Binding, Bindings, DeviceEvent, DeviceId, EnabledSets, GamepadAxis,
    GamepadButton, Input, InputMapper, KeyMatch, Keycode, Scancode, Slot, Source, Stick,
};
use mudwright_world::TransferRequest;

use super::*;
use crate::menu::{MenuActions, NAV_REPEAT_DELAY, NAV_REPEAT_INTERVAL, NavRepeat};
use crate::texts::tests::{TestTexts, unprefixed};

/// A frame of 60 fps.
const FRAME: Duration = Duration::from_micros(16_667);
const PAD: DeviceId = DeviceId(1);

/// The device a script runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Device {
    Gamepad,
    Keyboard,
}

/// The inventory screen with the menu actions bound to the arrows, Return, and Escape, and to
/// the left stick, south, and east, each frame routing them as the facade's step 1 does.
struct Driver {
    h: Harness,
    mapper: InputMapper,
    menu: MenuActions,
    nav: NavRepeat,
    device: Device,
    /// Every device event sent.
    sent: Vec<DeviceEvent>,
}

impl Driver {
    fn new(device: Device) -> Self {
        let mut h = Harness::new(InventorySetup::default());
        let mut registry = ActionRegistry::new();
        let menu = MenuActions::register(&mut registry);
        let decl = ScreenDecl::modal().pausing().sets(vec![menu.set]);
        register_inventory_screen(&mut h.screens, decl, InventorySetup::default());
        let mut b = Bindings::new(&registry);
        let key = |s| KeyMatch::Position(s);
        let arrows = Source::KeyVector {
            up: key(Scancode::UP),
            down: key(Scancode::DOWN),
            left: key(Scancode::LEFT),
            right: key(Scancode::RIGHT),
        };
        let pad = |button| Some(Binding::input(Input::GamepadButton(button)));
        b.set(menu.navigate, Slot::Primary, Some(Binding::new(arrows)));
        b.set(
            menu.navigate,
            Slot::Primary,
            Some(Binding::input(Input::GamepadStick(Stick::Left))),
        );
        b.set(
            menu.navigate,
            Slot::Secondary,
            Some(Binding::input(Input::GamepadDpad)),
        );
        b.set(
            menu.confirm,
            Slot::Primary,
            Some(Binding::key(Scancode::RETURN)),
        );
        b.set(menu.confirm, Slot::Primary, pad(GamepadButton::South));
        b.set(
            menu.back,
            Slot::Primary,
            Some(Binding::key(Scancode::ESCAPE)),
        );
        b.set(menu.back, Slot::Primary, pad(GamepadButton::East));
        let mut mapper = InputMapper::new(registry);
        mapper.set_bindings(b).unwrap();
        let mut d = Self {
            h,
            mapper,
            menu,
            nav: NavRepeat::default(),
            device,
            sent: Vec::new(),
        };
        if device == Device::Gamepad {
            d.frame(&[DeviceEvent::GamepadConnected { pad: PAD }]);
        }
        d
    }

    /// One frame: step 1's device events routed, then step 4 and the UI commands applied.
    fn frame(&mut self, events: &[DeviceEvent]) {
        for e in events {
            self.mapper.handle(e);
            self.sent.push(e.clone());
        }
        let mut input = self.h.screens.input(&mut self.h.ui);
        self.menu
            .route(&mut self.nav, FRAME, &mut self.mapper, &mut input);
        self.mapper.route();
        self.h.frame();
        let sets = self.h.screens.sets();
        self.mapper.enable(&EnabledSets {
            screens: sets.screens,
            state: Vec::new(),
        });
    }

    fn key(&mut self, scancode: Scancode, down: bool) -> DeviceEvent {
        DeviceEvent::Key {
            scancode,
            keycode: Keycode(0),
            down,
            repeat: false,
        }
    }

    /// Presses and releases an input over two frames.
    fn tap(&mut self, down: DeviceEvent, up: DeviceEvent) {
        self.frame(&[down]);
        self.frame(&[up]);
    }

    fn button(&mut self, scancode: Scancode, button: GamepadButton) {
        match self.device {
            Device::Keyboard => {
                let (down, up) = (self.key(scancode, true), self.key(scancode, false));
                self.tap(down, up);
            }
            Device::Gamepad => {
                let e = |down| DeviceEvent::GamepadButton {
                    pad: PAD,
                    button,
                    down,
                };
                self.tap(e(true), e(false));
            }
        }
    }

    /// One step of navigation in `dir`: an arrow key, or the stick pushed and let go.
    fn nav(&mut self, dir: Vec2) {
        match self.device {
            Device::Keyboard => {
                let scancode = match (dir.x as i32, dir.y as i32) {
                    (1, _) => Scancode::RIGHT,
                    (-1, _) => Scancode::LEFT,
                    (_, 1) => Scancode::UP,
                    _ => Scancode::DOWN,
                };
                let (down, up) = (self.key(scancode, true), self.key(scancode, false));
                self.tap(down, up);
            }
            Device::Gamepad => {
                let axis = |axis, value| DeviceEvent::GamepadAxis {
                    pad: PAD,
                    axis,
                    value,
                };
                self.frame(&[
                    axis(GamepadAxis::LeftX, dir.x),
                    axis(GamepadAxis::LeftY, dir.y),
                ]);
                self.frame(&[axis(GamepadAxis::LeftX, 0.0), axis(GamepadAxis::LeftY, 0.0)]);
            }
        }
    }

    fn confirm(&mut self) {
        self.button(Scancode::RETURN, GamepadButton::South);
    }

    fn back(&mut self) {
        self.button(Scancode::ESCAPE, GamepadButton::East);
    }

    fn focused(&self) -> Option<WidgetId> {
        self.h.ui.focused(INVENTORY_SCREEN)
    }

    /// Navigates in `dir` until `target` holds focus, at most 8 steps.
    fn nav_to(&mut self, dir: Vec2, target: WidgetId) {
        for _ in 0..8 {
            if self.focused() == Some(target) {
                return;
            }
            self.nav(dir);
        }
        assert_eq!(self.focused(), Some(target));
    }

    /// Whether every event sent came from the script's device.
    fn only_from_device(&self) -> bool {
        self.sent.iter().all(|e| match self.device {
            Device::Gamepad => matches!(
                e,
                DeviceEvent::GamepadConnected { .. }
                    | DeviceEvent::GamepadButton { .. }
                    | DeviceEvent::GamepadAxis { .. }
            ),
            Device::Keyboard => matches!(e, DeviceEvent::Key { .. }),
        })
    }
}

const RIGHT: Vec2 = Vec2::new(1.0, 0.0);
const DOWN: Vec2 = Vec2::new(0.0, -1.0);

/// Spawns the guard, whose body carries its stacks, and returns its persistent ID.
fn guard(h: &mut Harness) -> u64 {
    let (id, e) = with_streaming(&mut h.world, |world, s| {
        let mut next = s.counter();
        let mut ids = || {
            next += 1;
            next - 1
        };
        let entry = EntryRef {
            kind: "character".to_owned(),
            id: "guard".to_owned(),
        };
        let spawned = s.spawn_defined(world, &mut ids, &entry, Transform::default());
        s.set_counter(next);
        spawned
    })
    .flatten()
    .unwrap();
    h.world.insert(e, Carrier {});
    id
}

fn count(h: &Harness, carrier: u64, item: &str) -> u32 {
    let s = h.world.resource::<Streaming>();
    s.carried_items(carrier)
        .into_iter()
        .filter(|&id| s.item_entry(id).as_deref() == Some(item))
        .map(|id| s.count_of(&h.world, id))
        .sum()
}

/// The player with bread and a sword, the guard with 20 arrows and a pebble, and the
/// transfer view opened by a transfer the game started.
fn looting(device: Device) -> (Driver, u64, u64) {
    let mut d = Driver::new(device);
    d.h.give(PLAYER, "bread", 3);
    d.h.give(PLAYER, "sword", 1);
    let guard = guard(&mut d.h);
    let arrows = d.h.give(guard, "arrow", 20);
    d.h.give(guard, "pebble", 1);
    open_transfer(&mut d.h.world, guard);
    for _ in 0..3 {
        d.frame(&[]);
    }
    assert!(d.h.screens.is_open(INVENTORY_SCREEN));
    (d, guard, arrows)
}

/// The run of ENG-UI-001's transfer: from the player's list to the guard's arrows, the count
/// slider stepped to 5 and confirmed, then back out of the transfer view.
fn move_part_of_a_stack(device: Device) {
    let (mut d, guard, arrows) = looting(device);
    d.nav_to(RIGHT, transfer_row(arrows));
    d.nav_to(RIGHT, InventoryWidget::MoveCount.id());
    d.confirm();
    assert_eq!(d.focused(), Some(InventoryWidget::CountSlider.id()));
    for _ in 0..4 {
        d.nav(RIGHT);
    }
    let shown = d.h.text(InventoryWidget::Count.id()).map(str::to_owned);
    assert_eq!(shown.as_deref(), Some("5"));
    d.nav_to(DOWN, InventoryWidget::CountConfirm.id());
    d.confirm();
    assert_eq!(
        (count(&d.h, PLAYER, "arrow"), count(&d.h, guard, "arrow")),
        (5, 15)
    );
    // Back leaves the transfer view, which ends the transfer.
    d.back();
    d.frame(&[]);
    assert!(!d.h.screens.is_open(INVENTORY_SCREEN));
    assert!(!d.h.world.contains_resource::<Transfer>());
    assert!(d.only_from_device(), "{:?}", d.sent);
}

// req: ENG-UI-001
#[test]
fn a_gamepad_alone_moves_part_of_a_stack_in_a_transfer_view_with_the_count_slider() {
    move_part_of_a_stack(Device::Gamepad);
}

// req: ENG-UI-002
#[test]
fn a_keyboard_alone_moves_part_of_a_stack_in_a_transfer_view_with_the_count_slider() {
    move_part_of_a_stack(Device::Keyboard);
}

// req: ENG-UI-001
#[test]
fn move_moves_a_whole_stack_move_all_the_whole_list_and_a_refusal_shows_its_reason() {
    let (mut d, guard, arrows) = looting(Device::Keyboard);
    d.h.press(transfer_row(arrows));
    d.h.press(InventoryWidget::Move.id());
    assert_eq!(
        (count(&d.h, PLAYER, "arrow"), count(&d.h, guard, "arrow")),
        (20, 0)
    );
    // Move all from the player's list gives the guard every stack the player has.
    let bread = d.h.carried()[0];
    d.h.press(inventory_row(bread));
    d.h.press(InventoryWidget::MoveAll.id());
    assert!(d.h.carried().is_empty());
    assert_eq!(count(&d.h, guard, "sword"), 1);
    // A transfer check that refuses pebbles shows its reason and moves nothing.
    d.h.world
        .insert_resource(TransferCheck(Box::new(|w: &World, r: &TransferRequest| {
            let s = w.resource::<Streaming>();
            match s.item_entry(r.stack).as_deref() {
                Some("pebble") => Err("too heavy".to_owned()),
                _ => Ok(()),
            }
        })));
    let pebble = d.h.world.resource::<Streaming>().carried_items(guard);
    let pebble = pebble
        .into_iter()
        .find(|&id| d.h.world.resource::<Streaming>().item_entry(id).as_deref() == Some("pebble"))
        .unwrap();
    d.h.press(transfer_row(pebble));
    d.h.press(InventoryWidget::Move.id());
    d.frame(&[]);
    assert_eq!(d.h.text(InventoryWidget::Reason.id()), Some("too heavy"));
    assert_eq!(count(&d.h, guard, "pebble"), 1);
}

// req: ENG-PLAT-038
#[test]
fn a_held_d_pad_moves_focus_once_then_at_the_toolkits_repeat_rate() {
    let (mut d, _, _) = looting(Device::Gamepad);
    let dpad = |down| DeviceEvent::GamepadButton {
        pad: PAD,
        button: GamepadButton::DpadDown,
        down,
    };
    // A tap moves focus one step, as the stick does.
    let start = d.focused();
    d.tap(dpad(true), dpad(false));
    let first = d.focused();
    assert_ne!(first, start);
    let mut stick = looting(Device::Gamepad).0;
    stick.nav(DOWN);
    assert_eq!(stick.focused(), first);
    assert!(d.only_from_device(), "{:?}", d.sent);
    // Held, it moves at the toolkit's repeat rate: nothing more before the delay, then again.
    let mut d = looting(Device::Gamepad).0;
    let before = d.focused();
    d.frame(&[dpad(true)]);
    let pressed = d.focused();
    assert_ne!(pressed, before);
    let frames = |t: Duration| (t.as_micros() / FRAME.as_micros()) as usize;
    for _ in 1..frames(NAV_REPEAT_DELAY) {
        d.frame(&[]);
    }
    assert_eq!(d.focused(), pressed, "no repeat before the delay");
    for _ in 0..2 {
        d.frame(&[]);
    }
    assert_ne!(d.focused(), pressed, "a repeat after the delay");
    d.frame(&[dpad(false)]);
    assert!(d.only_from_device(), "{:?}", d.sent);
}

// req: ENG-PLAT-038
#[test]
fn a_held_stick_moves_focus_once_then_after_0_4_s_and_every_0_1_s() {
    let mut nav = NavRepeat::default();
    let down = Vec2::new(0.0, -0.9);
    // Under half its range, the stick moves nothing.
    assert_eq!(nav.steps(Vec2::new(0.0, -0.5), FRAME).1, 0);
    let mut steps = vec![nav.steps(down, FRAME).1];
    // 1 s of 10 ms frames.
    for _ in 0..100 {
        steps.push(nav.steps(down, Duration::from_millis(10)).1);
    }
    assert_eq!(steps[0], 1);
    let at: Vec<usize> = (1..steps.len()).filter(|&i| steps[i] > 0).collect();
    let delay = NAV_REPEAT_DELAY.as_millis() as usize / 10;
    let every = NAV_REPEAT_INTERVAL.as_millis() as usize / 10;
    let want: Vec<usize> = (delay..=100).step_by(every).collect();
    assert_eq!(at, want);
    assert!(steps.iter().all(|&s| s <= 1));
    // Turning the stick to another direction moves at once, in that direction.
    assert_eq!(
        nav.steps(Vec2::new(0.8, 0.1), FRAME),
        (Vec2::new(1.0, 0.0), 1)
    );
}

// req: ENG-LOC-001
#[test]
fn in_a_language_that_prefixes_every_message_the_transfer_view_shows_only_messages() {
    let (mut d, _, arrows) = looting(Device::Keyboard);
    let names: Vec<(String, String)> = ["bread", "sword", "arrow", "pebble"]
        .into_iter()
        .map(|item| (item_name_key(item), item.to_owned()))
        .collect();
    let mut content: Vec<(&str, &str)> = names.iter().map(|(k, t)| (&**k, &**t)).collect();
    content.push(("item.sword.description", "A plain sword."));
    d.h.texts = TestTexts::prefixed(&content);
    d.frame(&[]);
    assert_eq!(unprefixed(&d.h.ui, INVENTORY_SCREEN, &[]), [""; 0]);
    d.nav_to(RIGHT, transfer_row(arrows));
    d.nav_to(RIGHT, InventoryWidget::MoveCount.id());
    d.confirm();
    assert_eq!(d.focused(), Some(InventoryWidget::CountSlider.id()));
    assert_eq!(unprefixed(&d.h.ui, INVENTORY_SCREEN, &[]), [""; 0]);
}
