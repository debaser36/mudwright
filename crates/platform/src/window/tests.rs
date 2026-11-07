//! Device tests of the SDL back end, on the simulated displays of `tools/devices.sh`
//! (Xvfb at 1920×1080 for X11, a headless Weston for Wayland). Tests that need another
//! environment run themselves again as a child process with it.

use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;

use super::*;
use crate::action::{ActionRegistry, ValueType};
use crate::binding::{Binding, Bindings, Slot};
use crate::mapper::EnabledSets;

const CHILD: &str = "MUDWRIGHT_CHILD_TEST";
const TITLE: &str = "Mudwright Test Game";

fn config(driver: Option<&str>) -> WindowConfig {
    WindowConfig {
        title: TITLE.to_owned(),
        video_driver: driver.map(str::to_owned),
        fail_window_creation: false,
    }
}

/// Runs the test `name` of this binary again in a child process with `env` changed, and
/// checks that it ran and passed.
fn run_child(name: &str, env: &[(&str, Option<&str>)]) {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "--exact",
        name,
        "--include-ignored",
        "--nocapture",
        "--test-threads=1",
    ])
    .env(CHILD, "1");
    for &(key, value) in env {
        match value {
            Some(v) => cmd.env(key, v),
            None => cmd.env_remove(key),
        };
    }
    let out = cmd.output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success() && text.contains("1 passed"), "{text}");
}

fn is_child() -> bool {
    std::env::var_os(CHILD).is_some()
}

/// A logger keeping every message, for checking what the back end logs.
struct Capture(Mutex<Vec<String>>);

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        self.0.lock().unwrap().push(record.args().to_string());
    }
    fn flush(&self) {}
}

static LOG: Capture = Capture(Mutex::new(Vec::new()));

fn capture_log() {
    let _ = log::set_logger(&LOG);
    log::set_max_level(log::LevelFilter::Trace);
}

fn logged(part: &str) -> bool {
    LOG.0.lock().unwrap().iter().any(|l| l.contains(part))
}

// req: ENG-PLAT-064, ENG-PLAT-035
#[test]
#[ignore = "device: X11 display"]
fn the_first_window_is_1280x720_centered_with_the_title() {
    let p = Platform::init(&config(Some("x11"))).unwrap();
    assert_eq!(p.display_server(), DisplayServer::X11);
    assert_eq!(p.size_in_pixels(), (1280, 720));
    assert_eq!(p.window_size(), (1280, 720));
    // Centered on the 1920×1080 primary display.
    assert_eq!(p.window_position(), (320, 180));
    assert_eq!(p.title(), TITLE);
    assert_eq!(p.minimum_size(), MIN_SIZE);
    assert_eq!(p.scale_factor(), 1.0);
    assert!(!p.is_hidden());
}

// req: ENG-PLAT-001
#[test]
#[ignore = "device: X11 display"]
fn the_engine_runs_natively_on_x11() {
    capture_log();
    let p = Platform::init(&config(Some("x11"))).unwrap();
    assert!(logged("display server: x11"));
    match p.native_handles() {
        NativeHandles::Xlib { display, window } => assert!(!display.is_null() && window != 0),
        other => panic!("{other:?}"),
    }
}

// req: ENG-PLAT-001, ENG-PLAT-035
#[test]
#[ignore = "device: Wayland display"]
fn the_engine_runs_natively_on_wayland() {
    if !is_child() {
        // DISPLAY unset, as in a Wayland session without XWayland.
        return run_child(
            "window::tests::the_engine_runs_natively_on_wayland",
            &[("DISPLAY", None)],
        );
    }
    capture_log();
    let p = Platform::init(&config(None)).unwrap();
    assert_eq!(p.display_server(), DisplayServer::Wayland);
    assert!(logged("display server: wayland"));
    assert_eq!(p.size_in_pixels(), (1280, 720));
    assert_eq!(p.scale_factor(), 1.0);
    match p.native_handles() {
        NativeHandles::Wayland { display, surface } => {
            assert!(!display.is_null() && !surface.is_null());
        }
        other => panic!("{other:?}"),
    }
}

// req: ENG-PLAT-059
#[test]
#[ignore = "device: X11 display"]
fn a_failed_wayland_connection_falls_back_to_x11() {
    if !is_child() {
        return run_child(
            "window::tests::a_failed_wayland_connection_falls_back_to_x11",
            &[("WAYLAND_DISPLAY", Some("mudwright-no-such-socket"))],
        );
    }
    capture_log();
    let p = Platform::init(&config(None)).unwrap();
    assert_eq!(p.display_server(), DisplayServer::X11);
    assert!(logged(
        "Wayland connection to `mudwright-no-such-socket` failed"
    ));
}

// req: ENG-PLAT-046
#[test]
#[ignore = "device: display"]
fn no_display_server_and_a_failed_window_are_fatal() {
    if !is_child() {
        return run_child(
            "window::tests::no_display_server_and_a_failed_window_are_fatal",
            &[("DISPLAY", None), ("WAYLAND_DISPLAY", None)],
        );
    }
    let error = Platform::init(&config(None)).unwrap_err();
    assert!(matches!(error, PlatformError::NoDisplay { .. }), "{error}");
    assert!(
        error
            .to_string()
            .starts_with("no display server is reachable")
    );
    assert!(mudwright_core::Classify::is_fatal(&error));
}

// req: ENG-PLAT-046
#[test]
#[ignore = "device: X11 display"]
fn a_window_that_cant_be_created_is_fatal() {
    let mut c = config(Some("x11"));
    c.fail_window_creation = true;
    let error = Platform::init(&c).unwrap_err();
    assert!(matches!(error, PlatformError::Window { .. }), "{error}");
    assert!(error.to_string().contains("window can't be created"));
    assert!(mudwright_core::Classify::is_fatal(&error));
    // SDL was shut down, so the platform can start again.
    Platform::init(&config(Some("x11"))).unwrap();
}

fn push(event: sdl::SDL_Event) {
    let mut event = event;
    // SAFETY: `event` is a fully initialized SDL_Event; SDL copies it.
    assert!(unsafe { sdl::SDL_PushEvent(&mut event) });
}

fn key_event(platform: &Platform, scancode: i32, down: bool) -> sdl::SDL_Event {
    let mut e = sdl::SDL_Event::default();
    e.key = sdl::SDL_KeyboardEvent {
        r#type: if down {
            sdl::SDL_EVENT_KEY_DOWN
        } else {
            sdl::SDL_EVENT_KEY_UP
        },
        // SAFETY: the window is valid.
        windowID: unsafe { sdl::SDL_GetWindowID(platform.window) },
        scancode: sdl::SDL_Scancode(scancode),
        key: sdl::SDL_Keycode(u32::from(b'e')),
        down,
        ..Default::default()
    };
    e
}

// req: ENG-PLAT-033
#[test]
#[ignore = "device: X11 display"]
fn events_reach_the_mapper_and_the_close_request_is_an_event() {
    let mut p = Platform::init(&config(Some("x11"))).unwrap();
    let mut r = ActionRegistry::new();
    let set = r.add_set("on_foot");
    let interact = r.add_action(set, "interact", ValueType::Button, false);
    let mut b = Bindings::new(&r);
    b.set(interact, Slot::Primary, Some(Binding::key(Scancode::E)));
    let mut m = InputMapper::new(r);
    m.set_bindings(b).unwrap();
    m.enable(&EnabledSets {
        screens: vec![],
        state: vec![set],
    });
    p.poll(&mut m);

    push(key_event(&p, i32::from(Scancode::E.0), true));
    let mut close = sdl::SDL_Event::default();
    close.window = sdl::SDL_WindowEvent {
        r#type: sdl::SDL_EVENT_WINDOW_CLOSE_REQUESTED,
        // SAFETY: the window is valid.
        windowID: unsafe { sdl::SDL_GetWindowID(p.window) },
        ..Default::default()
    };
    push(close);
    let events = p.poll(&mut m);
    assert!(
        events.contains(&PlatformEvent::CloseRequested),
        "{events:?}"
    );
    assert!(events.iter().any(|e| matches!(
        e,
        PlatformEvent::Device(DeviceEvent::Key { scancode, down: true, .. }) if *scancode == Scancode::E
    )));
    m.route();
    assert_eq!(m.tick().button(interact).presses, 1);
}

// req: ENG-PLAT-047
#[cfg(unix)]
#[test]
#[ignore = "device: X11 display"]
fn sigterm_and_sigint_are_quit_requests() {
    let mut p = Platform::init(&config(Some("x11"))).unwrap();
    let mut m = InputMapper::new(ActionRegistry::new());
    p.poll(&mut m);
    for signal in ["-TERM", "-INT"] {
        let status = Command::new("kill")
            .args([signal, &std::process::id().to_string()])
            .status()
            .unwrap();
        assert!(status.success());
        let mut quit = false;
        for _ in 0..100 {
            let events = p.poll(&mut m);
            assert!(!events.contains(&PlatformEvent::CloseRequested));
            if events.contains(&PlatformEvent::QuitRequested) {
                quit = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(quit, "{signal} gave no quit request");
    }
}

// req: ENG-PLAT-018
#[test]
#[ignore = "device: X11 display"]
fn the_keyboard_layout_is_read_from_the_os_and_follows_a_switch() {
    // No other test reads the layout of the shared Xvfb; it is switched back at the end.
    let mut p = Platform::init(&config(Some("x11"))).unwrap();
    let layout = p.keyboard_layout();
    // Xvfb's default layout is US QWERTY.
    assert_eq!(layout.get(&Scancode::Q), Some(&Keycode::from_char('q')));
    assert_eq!(layout.get(&Scancode::A), Some(&Keycode::from_char('a')));

    let mut r = ActionRegistry::new();
    let set = r.add_set("on_foot");
    let by_label = r.add_action(set, "by_label", ValueType::Button, false);
    let mut b = Bindings::new(&r);
    let label = crate::binding::KeyMatch::Label {
        keycode: Keycode::from_char('q'),
        fallback: Scancode::Q,
    };
    b.set(
        by_label,
        Slot::Primary,
        Some(Binding::input(crate::binding::Input::Key(label))),
    );
    let mut m = InputMapper::new(r);
    m.set_bindings(b).unwrap();
    m.set_layout(layout);
    assert_eq!(m.key_label(label), Some(Keycode::from_char('q')));

    // The OS layout switches to AZERTY while the game runs.
    let status = Command::new("setxkbmap")
        .args(["-layout", "fr"])
        .status()
        .unwrap();
    assert!(status.success());
    for _ in 0..200 {
        p.poll(&mut m);
        if p.keyboard_layout().get(&Scancode::Q) == Some(&Keycode::from_char('a')) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    p.poll(&mut m);
    assert_eq!(
        p.keyboard_layout().get(&Scancode::Q),
        Some(&Keycode::from_char('a'))
    );
    // The label binding to Q now resolves to the key in QWERTY's A position.
    m.enable(&EnabledSets {
        screens: vec![],
        state: vec![set],
    });
    m.handle(&DeviceEvent::Key {
        scancode: Scancode::A,
        keycode: Keycode::from_char('q'),
        down: true,
        repeat: false,
    });
    m.route();
    let presses = m.tick().button(by_label).presses;
    let _ = Command::new("setxkbmap").args(["-layout", "us"]).status();
    assert_eq!(presses, 1);
}

// req: ENG-PLAT-025
#[test]
fn the_precise_sleep_wakes_at_its_deadline() {
    for ms in [1, 5, 16] {
        let deadline = Instant::now() + Duration::from_millis(ms);
        sleep_until(deadline);
        assert!(Instant::now() >= deadline);
    }
}
