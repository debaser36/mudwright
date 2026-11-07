//! Device tests of gamepads and joysticks on SDL's virtual joysticks, each on a private
//! display so focus changes from other tests can't gate their input.

use std::sync::Mutex;
use std::time::Duration;

use super::tests::{PrivateDisplay, capture_log, config, is_child, logged, push, window_event};
use super::*;
use crate::action::{ActionId, ActionRegistry, ValueType};
use crate::binding::{Binding, Bindings, Input, KeyMatch, Slot, Source};
use crate::device::{Direction, GamepadButton, JoystickGuid, Stick};
use crate::mapper::EnabledSets;
use crate::rumble::RumbleCall;

/// The rumble calls SDL passed to the virtual pads, as (low, high).
static SDL_RUMBLE: Mutex<Vec<(u16, u16)>> = Mutex::new(Vec::new());

unsafe extern "C" fn record_rumble(_: *mut c_void, low: u16, high: u16) -> bool {
    SDL_RUMBLE.lock().unwrap().push((low, high));
    true
}

/// A virtual device SDL treats like a real one.
struct Virtual {
    id: sdl::SDL_JoystickID,
    handle: *mut sdl::SDL_Joystick,
}

impl Virtual {
    /// A gamepad with the given USB IDs, or a generic joystick with two buttons and a hat.
    fn attach(gamepad: bool, vendor: u16, product: u16, name: &std::ffi::CStr) -> Self {
        let mut desc = sdl::SDL_VirtualJoystickDesc::new();
        desc.r#type = if gamepad {
            sdl::SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16
        } else {
            sdl::SDL_JOYSTICK_TYPE_UNKNOWN.0 as u16
        };
        desc.vendor_id = vendor;
        desc.product_id = product;
        desc.naxes = if gamepad { 6 } else { 2 };
        desc.nbuttons = if gamepad { 15 } else { 2 };
        desc.nhats = if gamepad { 0 } else { 1 };
        desc.name = name.as_ptr();
        desc.Rumble = Some(record_rumble);
        // SAFETY: `desc` is fully initialized and SDL copies it; the joystick subsystem is
        // up, since a platform exists.
        unsafe {
            let id = sdl::SDL_AttachVirtualJoystick(&desc);
            assert_ne!(id.0, 0, "{}", sdl_error());
            let handle = sdl::SDL_OpenJoystick(id);
            assert!(!handle.is_null());
            Self { id, handle }
        }
    }

    fn axis(&self, axis: i32, value: i16) {
        // SAFETY: the joystick is open and virtual.
        assert!(unsafe { sdl::SDL_SetJoystickVirtualAxis(self.handle, axis, value) });
    }

    fn button(&self, button: i32, down: bool) {
        // SAFETY: the joystick is open and virtual.
        assert!(unsafe { sdl::SDL_SetJoystickVirtualButton(self.handle, button, down) });
    }

    fn hat(&self, value: u8) {
        // SAFETY: the joystick is open and virtual.
        assert!(unsafe { sdl::SDL_SetJoystickVirtualHat(self.handle, 0, value) });
    }

    fn guid(&self) -> [u8; 16] {
        // SAFETY: the joystick is open.
        unsafe { sdl::SDL_GetJoystickGUID(self.handle) }.data
    }

    fn detach(self) {
        // SAFETY: the joystick is open and virtual, and is closed and detached once.
        unsafe {
            sdl::SDL_CloseJoystick(self.handle);
            sdl::SDL_DetachVirtualJoystick(self.id);
        }
    }
}

const XBOX: (u16, u16) = (0x045e, 0x028e);
const PS4: (u16, u16) = (0x054c, 0x09cc);
const SWITCH_PRO: (u16, u16) = (0x057e, 0x2009);

/// Polls until `f` finds what it looks for in the events, for up to 1 s.
fn poll_until(
    p: &mut Platform,
    m: &mut InputMapper,
    mut f: impl FnMut(&[PlatformEvent]) -> bool,
) -> Vec<PlatformEvent> {
    let mut all = Vec::new();
    for _ in 0..100 {
        let events = p.poll(m);
        let found = f(&events);
        all.extend(events);
        if found {
            return all;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("not found in {all:?}");
}

fn connected(events: &[PlatformEvent]) -> Option<GamepadInfo> {
    events.iter().find_map(|e| match e {
        PlatformEvent::GamepadConnected(info) => Some(info.clone()),
        _ => None,
    })
}

struct Play {
    mapper: InputMapper,
    movement: ActionId,
    attack: ActionId,
}

fn play() -> Play {
    let mut r = ActionRegistry::new();
    let set = r.add_set("on_foot");
    let movement = r.add_action(set, "move", ValueType::Axis2, false);
    let attack = r.add_action(set, "attack", ValueType::Button, false);
    let mut b = Bindings::new(&r);
    b.set(
        movement,
        Slot::Primary,
        Some(Binding::new(Source::KeyVector {
            up: KeyMatch::Position(Scancode::W),
            down: KeyMatch::Position(Scancode::S),
            left: KeyMatch::Position(Scancode::A),
            right: KeyMatch::Position(Scancode::D),
        })),
    );
    b.set(
        movement,
        Slot::Primary,
        Some(Binding::input(Input::GamepadStick(Stick::Left))),
    );
    b.set(
        attack,
        Slot::Primary,
        Some(Binding::input(Input::GamepadButton(GamepadButton::South))),
    );
    let mut mapper = InputMapper::new(r);
    mapper.set_bindings(b).unwrap();
    mapper.enable(&EnabledSets {
        screens: vec![],
        state: vec![set],
    });
    Play {
        mapper,
        movement,
        attack,
    }
}

// req: ENG-PLAT-008, ENG-PLAT-009
#[test]
#[ignore = "device: X11 display"]
fn every_pad_drives_the_player_and_hotplug_gives_events() {
    if !is_child() {
        return PrivateDisplay::start(false)
            .run("window::gamepad_tests::every_pad_drives_the_player_and_hotplug_gives_events");
    }
    let mut p = Platform::init(&config(Some("x11"))).unwrap();
    let Play {
        mapper: mut m,
        movement,
        attack,
    } = play();
    p.poll(&mut m);
    let one = Virtual::attach(true, XBOX.0, XBOX.1, c"Pad One");
    poll_until(&mut p, &mut m, |e| connected(e).is_some());
    let two = Virtual::attach(true, XBOX.0, XBOX.1, c"Pad Two");
    poll_until(&mut p, &mut m, |e| connected(e).is_some());
    assert_eq!(p.gamepads().len(), 2);

    // Either pad's left stick moves the player, as does W, with no selection step.
    for pad in [&one, &two] {
        pad.axis(sdl::SDL_GAMEPAD_AXIS_LEFTY.0, -32767);
        poll_until(&mut p, &mut m, |e| {
            e.iter()
                .any(|e| matches!(e, PlatformEvent::Device(DeviceEvent::GamepadAxis { .. })))
        });
        m.route();
        assert!(m.tick().axis2(movement).y > 0.9);
        pad.axis(sdl::SDL_GAMEPAD_AXIS_LEFTY.0, 0);
        poll_until(&mut p, &mut m, |e| {
            e.iter()
                .any(|e| matches!(e, PlatformEvent::Device(DeviceEvent::GamepadAxis { .. })))
        });
        m.route();
        assert_eq!(m.tick().axis2(movement), Vec2::ZERO);
    }
    m.handle(&DeviceEvent::Key {
        scancode: Scancode::W,
        keycode: Keycode::from_char('w'),
        down: true,
        repeat: false,
    });
    m.route();
    assert_eq!(m.tick().axis2(movement), Vec2::Y);

    // Disconnecting a pad while its attack button is held: a disconnect event, and attack
    // reads released on the next tick without a release edge.
    one.button(sdl::SDL_GAMEPAD_BUTTON_SOUTH.0, true);
    poll_until(&mut p, &mut m, |e| {
        e.iter()
            .any(|e| matches!(e, PlatformEvent::Device(DeviceEvent::GamepadButton { .. })))
    });
    m.route();
    assert_eq!(m.tick().button(attack).presses, 1);
    let gone = DeviceId(one.id.0);
    one.detach();
    poll_until(&mut p, &mut m, |e| {
        e.contains(&PlatformEvent::GamepadDisconnected(gone))
    });
    m.route();
    let a = m.tick().button(attack);
    assert!(!a.down && a.releases == 0, "{a:?}");

    // Ten more connects and disconnects each give their event.
    for i in 0..10 {
        let name = std::ffi::CString::new(format!("Pad {i}")).unwrap();
        let pad = Virtual::attach(true, XBOX.0, XBOX.1, &name);
        poll_until(&mut p, &mut m, |e| connected(e).is_some());
        let id = DeviceId(pad.id.0);
        pad.detach();
        poll_until(&mut p, &mut m, |e| {
            e.contains(&PlatformEvent::GamepadDisconnected(id))
        });
    }
    two.detach();
}

// req: ENG-PLAT-010
#[test]
#[ignore = "device: X11 display"]
fn each_pad_reports_its_type_and_face_labels() {
    if !is_child() {
        return PrivateDisplay::start(false)
            .run("window::gamepad_tests::each_pad_reports_its_type_and_face_labels");
    }
    let mut p = Platform::init(&config(Some("x11"))).unwrap();
    let mut m = InputMapper::new(ActionRegistry::new());
    for ((vendor, product), kind, south) in [
        (XBOX, GamepadType::Xbox, FaceLabel::A),
        (PS4, GamepadType::PlayStation, FaceLabel::Cross),
        (SWITCH_PRO, GamepadType::Nintendo, FaceLabel::B),
    ] {
        let pad = Virtual::attach(true, vendor, product, c"Test Pad");
        let events = poll_until(&mut p, &mut m, |e| connected(e).is_some());
        let info = connected(&events).unwrap();
        assert_eq!(info.kind, kind, "{info:?}");
        assert_eq!(info.label(GamepadButton::South), Some(south), "{info:?}");
        let id = info.pad;
        pad.detach();
        poll_until(&mut p, &mut m, |e| {
            e.contains(&PlatformEvent::GamepadDisconnected(id))
        });
    }
}

// req: ENG-PLAT-011, ENG-PLAT-050
#[test]
#[ignore = "device: X11 display"]
fn rumble_reaches_sdl_and_stops_on_focus_loss_disconnect_and_exit() {
    if !is_child() {
        return PrivateDisplay::start(false).run(
            "window::gamepad_tests::rumble_reaches_sdl_and_stops_on_focus_loss_disconnect_and_exit",
        );
    }
    let mut p = Platform::init(&config(Some("x11"))).unwrap();
    let mut m = InputMapper::new(ActionRegistry::new());
    let pad = Virtual::attach(true, XBOX.0, XBOX.1, c"Rumble Pad");
    let id = connected(&poll_until(&mut p, &mut m, |e| connected(e).is_some()))
        .unwrap()
        .pad;
    SDL_RUMBLE.lock().unwrap().clear();

    // 0.5 s at full strength on the low-frequency motor.
    p.rumble(id, 1.0, 0.0, Duration::from_millis(500));
    let log = p.take_rumble_log();
    assert_eq!(
        log,
        [RumbleCall {
            pad: id,
            low: 1.0,
            high: 0.0,
            duration: Duration::from_millis(500)
        }]
    );
    assert_eq!(SDL_RUMBLE.lock().unwrap().first(), Some(&(65535, 0)));
    // A second request replaces it; strength 0 on both stops it.
    p.rumble(id, 0.0, 0.5, Duration::from_secs(10));
    assert_eq!(p.take_rumble_log()[0].high, 0.5);
    p.rumble(id, 0.0, 0.0, Duration::from_secs(1));
    assert!(p.take_rumble_log()[0].is_stop());
    assert_eq!(SDL_RUMBLE.lock().unwrap().last(), Some(&(0, 0)));

    // Focus loss during a 10 s rumble stops it; a request while unfocused records nothing.
    p.rumble(id, 1.0, 1.0, Duration::from_secs(10));
    p.take_rumble_log();
    SDL_RUMBLE.lock().unwrap().clear();
    push(window_event(&p, sdl::SDL_EVENT_WINDOW_FOCUS_LOST));
    p.poll(&mut m);
    assert!(
        p.take_rumble_log()
            .iter()
            .any(|c| c.pad == id && c.is_stop())
    );
    assert_eq!(SDL_RUMBLE.lock().unwrap().last(), Some(&(0, 0)));
    p.rumble(id, 1.0, 1.0, Duration::from_secs(10));
    assert!(p.take_rumble_log().is_empty());
    push(window_event(&p, sdl::SDL_EVENT_WINDOW_FOCUS_GAINED));
    p.poll(&mut m);

    // Entering Exit stops it.
    p.rumble(id, 1.0, 1.0, Duration::from_secs(10));
    p.take_rumble_log();
    SDL_RUMBLE.lock().unwrap().clear();
    p.stop_rumble();
    assert!(
        p.take_rumble_log()
            .iter()
            .any(|c| c.pad == id && c.is_stop())
    );
    assert_eq!(SDL_RUMBLE.lock().unwrap().last(), Some(&(0, 0)));

    // Disconnecting the pad stops it.
    p.rumble(id, 1.0, 1.0, Duration::from_secs(10));
    p.take_rumble_log();
    pad.detach();
    poll_until(&mut p, &mut m, |e| {
        e.contains(&PlatformEvent::GamepadDisconnected(id))
    });
    assert!(
        p.take_rumble_log()
            .iter()
            .any(|c| c.pad == id && c.is_stop())
    );
}

fn guid_text(guid: [u8; 16]) -> String {
    guid.iter().map(|b| format!("{b:02x}")).collect()
}

fn mapping_name(guid: [u8; 16]) -> Option<String> {
    // SAFETY: SDL returns a NUL-terminated copy that the caller frees, or null.
    unsafe {
        let ptr = sdl::SDL_GetGamepadMappingForGUID(sdl::SDL_GUID { data: guid });
        if ptr.is_null() {
            return None;
        }
        let text = std::ffi::CStr::from_ptr(ptr).to_string_lossy().into_owned();
        sdl::SDL_free(ptr.cast());
        text.split(',').nth(1).map(str::to_owned)
    }
}

// req: ENG-PLAT-049, ENG-PLAT-065
#[test]
#[ignore = "device: X11 display"]
fn the_players_mapping_replaces_the_games_which_replaces_sdls() {
    if !is_child() {
        return PrivateDisplay::start(false).run(
            "window::gamepad_tests::the_players_mapping_replaces_the_games_which_replaces_sdls",
        );
    }
    capture_log();
    let mut m = InputMapper::new(ActionRegistry::new());
    // The GUIDs of a virtual gamepad, which SDL maps by itself, standing in for a pad in
    // SDL's database, and of a generic joystick that only a mapping file makes a gamepad.
    let (pad_guid, sdl_name, stick_guid) = {
        let mut p = Platform::init(&config(Some("x11"))).unwrap();
        let pad = Virtual::attach(true, 0x1234, 0x0001, c"Database Pad");
        poll_until(&mut p, &mut m, |e| connected(e).is_some());
        let pad_guid = pad.guid();
        let sdl_name = mapping_name(pad_guid).unwrap();
        let stick = Virtual::attach(false, 0x1234, 0x0002, c"Unmapped Pad");
        let stick_guid = stick.guid();
        assert_eq!(mapping_name(stick_guid), None);
        pad.detach();
        stick.detach();
        (pad_guid, sdl_name, stick_guid)
    };
    let (pg, sg) = (guid_text(pad_guid), guid_text(stick_guid));
    let dir = std::env::temp_dir().join(format!("mudwright-mappings-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let game = dir.join("gamecontrollerdb.txt");
    let player = dir.join("player").join("gamecontrollerdb.txt");
    std::fs::create_dir_all(player.parent().unwrap()).unwrap();
    std::fs::write(
        &game,
        format!(
            "# game\nthis line is not a mapping\n{pg},Game Pad,a:b0,b:b1,\n{sg},Game Stick,a:b0,b:b1,\n"
        ),
    )
    .unwrap();
    std::fs::write(&player, format!("{pg},Player Pad,a:b1,b:b0,\n")).unwrap();

    let mut c = config(Some("x11"));
    c.mapping_files = vec![game.clone(), player.clone()];
    {
        let mut p = Platform::init(&c).unwrap();
        let pad = Virtual::attach(true, 0x1234, 0x0001, c"Database Pad");
        poll_until(&mut p, &mut m, |e| connected(e).is_some());
        assert_eq!(mapping_name(pad_guid).as_deref(), Some("Player Pad"));
        assert_ne!(sdl_name, "Player Pad");
        pad.detach();
        // The malformed line was logged with the file and line, and the rest applied.
        assert!(logged(&format!(
            "{}:2: invalid gamepad mapping",
            game.display()
        )));
        // A pad that only the game's file maps is recognized as a gamepad.
        let stick = Virtual::attach(false, 0x1234, 0x0002, c"Unmapped Pad");
        let info = connected(&poll_until(&mut p, &mut m, |e| connected(e).is_some())).unwrap();
        assert_eq!(info.name, "Game Stick");
        stick.detach();
    }
    // Without the player's file, the game's mapping is used.
    c.mapping_files = vec![game.clone()];
    {
        let mut p = Platform::init(&c).unwrap();
        let pad = Virtual::attach(true, 0x1234, 0x0001, c"Database Pad");
        poll_until(&mut p, &mut m, |e| connected(e).is_some());
        assert_eq!(mapping_name(pad_guid).as_deref(), Some("Game Pad"));
        pad.detach();
    }
    // An unreadable player file is logged once, naming the file, and handled as missing.
    let unreadable = dir.join("player");
    c.mapping_files = vec![game, unreadable.clone()];
    {
        let _p = Platform::init(&c).unwrap();
        let errors = super::tests::logged_count(&format!(
            "can't read the gamepad mapping file {}",
            unreadable.display()
        ));
        assert_eq!(errors, 1);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// req: ENG-PLAT-065
#[test]
#[ignore = "device: X11 display"]
fn a_failed_gamepad_subsystem_is_logged_and_the_game_runs() {
    if !is_child() {
        return PrivateDisplay::start(false)
            .run("window::gamepad_tests::a_failed_gamepad_subsystem_is_logged_and_the_game_runs");
    }
    capture_log();
    let mut c = config(Some("x11"));
    c.fail_gamepad_subsystem = true;
    let mut p = Platform::init(&c).unwrap();
    assert!(logged(
        "gamepads and joysticks are unavailable, keyboard and mouse only"
    ));
    // Keyboard input still drives actions.
    let Play {
        mapper: mut m,
        movement,
        ..
    } = play();
    p.poll(&mut m);
    m.handle(&DeviceEvent::Key {
        scancode: Scancode::W,
        keycode: Keycode::from_char('w'),
        down: true,
        repeat: false,
    });
    m.route();
    assert_eq!(m.tick().axis2(movement), Vec2::Y);
}

// req: ENG-PLAT-009, ENG-PLAT-061
#[test]
#[ignore = "device: X11 display"]
fn a_generic_joystick_reports_its_guid_buttons_and_hat() {
    if !is_child() {
        return PrivateDisplay::start(false)
            .run("window::gamepad_tests::a_generic_joystick_reports_its_guid_buttons_and_hat");
    }
    let mut p = Platform::init(&config(Some("x11"))).unwrap();
    let mut m = InputMapper::new(ActionRegistry::new());
    let j = Virtual::attach(false, 0x0738, 0x2221, c"Flight Stick");
    let guid = JoystickGuid(j.guid());
    let events = poll_until(&mut p, &mut m, |e| {
        e.iter().any(|e| {
            matches!(
                e,
                PlatformEvent::Device(DeviceEvent::JoystickConnected { .. })
            )
        })
    });
    assert!(events.iter().any(
        |e| matches!(e, PlatformEvent::Device(DeviceEvent::JoystickConnected { guid: g, .. }) if *g == guid)
    ));
    j.button(1, true);
    poll_until(&mut p, &mut m, |e| {
        e.iter().any(|e| {
            matches!(
                e,
                PlatformEvent::Device(DeviceEvent::JoystickButton {
                    index: 1,
                    down: true,
                    ..
                })
            )
        })
    });
    j.hat(sdl::SDL_HAT_UP);
    poll_until(&mut p, &mut m, |e| {
        e.iter().any(|e| matches!(e, PlatformEvent::Device(DeviceEvent::JoystickHat { directions, .. }) if directions == &[Direction::Up]))
    });
    j.axis(0, 16384);
    poll_until(&mut p, &mut m, |e| {
        e.iter().any(|e| matches!(e, PlatformEvent::Device(DeviceEvent::JoystickAxis { index: 0, value, .. }) if (*value - 0.5).abs() < 0.01))
    });
    let id = DeviceId(j.id.0);
    j.detach();
    poll_until(&mut p, &mut m, |e| {
        e.contains(&PlatformEvent::Device(DeviceEvent::JoystickDisconnected {
            joystick: id,
        }))
    });
}

// req: ENG-PLAT-006
#[test]
#[ignore = "device: X11 display"]
fn a_stick_held_through_focus_loss_reads_held_when_focus_returns() {
    if !is_child() {
        return PrivateDisplay::start(false).run(
            "window::gamepad_tests::a_stick_held_through_focus_loss_reads_held_when_focus_returns",
        );
    }
    let mut p = Platform::init(&config(Some("x11"))).unwrap();
    let Play {
        mapper: mut m,
        movement,
        attack,
    } = play();
    let pad = Virtual::attach(true, XBOX.0, XBOX.1, c"Held Pad");
    poll_until(&mut p, &mut m, |e| connected(e).is_some());
    pad.axis(sdl::SDL_GAMEPAD_AXIS_LEFTY.0, -32767);
    pad.button(sdl::SDL_GAMEPAD_BUTTON_SOUTH.0, true);
    poll_until(&mut p, &mut m, |e| {
        e.iter()
            .any(|e| matches!(e, PlatformEvent::Device(DeviceEvent::GamepadButton { .. })))
    });
    m.route();
    assert!(m.tick().axis2(movement).y > 0.9);

    push(window_event(&p, sdl::SDL_EVENT_WINDOW_FOCUS_LOST));
    p.poll(&mut m);
    m.route();
    let t = m.tick();
    assert_eq!(t.axis2(movement), Vec2::ZERO);
    assert!(!t.button(attack).down);
    // Focus returns with the stick and the button still held and unmoved: both read held,
    // and the button without a press edge.
    push(window_event(&p, sdl::SDL_EVENT_WINDOW_FOCUS_GAINED));
    p.poll(&mut m);
    m.route();
    let t = m.tick();
    assert!(t.axis2(movement).y > 0.9, "{:?}", t.axis2(movement));
    let a = t.button(attack);
    assert!(a.down && a.presses == 0, "{a:?}");
    pad.detach();
}
