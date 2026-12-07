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

pub(super) fn config(driver: Option<&str>) -> WindowConfig {
    WindowConfig {
        title: TITLE.to_owned(),
        video_driver: driver.map(str::to_owned),
        fail_window_creation: false,
        restore: None,
        mapping_files: Vec::new(),
        fail_gamepad_subsystem: false,
    }
}

/// Runs the test `name` of this binary again in a child process with `env` changed, and
/// checks that it ran and passed.
pub(super) fn run_child(name: &str, env: &[(&str, Option<&str>)]) {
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

/// A private Xvfb display at 1920×1080 for one test, so focus changes from other tests'
/// windows can't reach it, with a window manager (openbox) if asked; stopped on drop.
pub(super) struct PrivateDisplay {
    name: String,
    xvfb: std::process::Child,
    wm: Option<std::process::Child>,
}

impl PrivateDisplay {
    pub(super) fn start(window_manager: bool) -> Self {
        Self::start_with(window_manager, "1920x1080x24")
    }

    /// A private display with the given screen, such as `3840x2160x24`.
    pub(super) fn start_with(window_manager: bool, screen: &str) -> Self {
        use std::io::{BufRead, BufReader};
        // Without -noreset, the server resets when its last client leaves, and a test that
        // starts the platform again connects during the reset and finds no display: CI's
        // runner once failed a third `Platform::init` that way.
        let mut xvfb = Command::new("Xvfb")
            .args([
                "-displayfd",
                "1",
                "-screen",
                "0",
                screen,
                "-nolisten",
                "tcp",
                "-noreset",
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("Xvfb runs (inside the dev shell)");
        let mut line = String::new();
        BufReader::new(xvfb.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let name = format!(":{}", line.trim());
        let wm = window_manager.then(|| {
            let marker = std::env::temp_dir().join(format!(
                "mudwright-wm-{}-{}",
                std::process::id(),
                line.trim()
            ));
            let _ = std::fs::remove_file(&marker);
            let wm = Command::new("openbox")
                .args(["--sm-disable", "--startup"])
                .arg(format!("touch {}", marker.display()))
                .env("DISPLAY", &name)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("openbox runs (inside the dev shell)");
            // Wait up to 5 s for the window manager to finish starting.
            for _ in 0..500 {
                if marker.exists() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = std::fs::remove_file(&marker);
            wm
        });
        Self { name, xvfb, wm }
    }

    /// Runs the test `name` as a child on this display, without Wayland.
    pub(super) fn run(&self, name: &str) {
        run_child(
            name,
            &[("DISPLAY", Some(&self.name)), ("WAYLAND_DISPLAY", None)],
        );
    }
}

impl Drop for PrivateDisplay {
    fn drop(&mut self) {
        if let Some(wm) = &mut self.wm {
            let _ = wm.kill();
            let _ = wm.wait();
        }
        let _ = self.xvfb.kill();
        let _ = self.xvfb.wait();
    }
}

pub(super) fn is_child() -> bool {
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

pub(super) fn capture_log() {
    let _ = log::set_logger(&LOG);
    log::set_max_level(log::LevelFilter::Trace);
}

pub(super) fn logged_count(part: &str) -> usize {
    LOG.0
        .lock()
        .unwrap()
        .iter()
        .filter(|l| l.contains(part))
        .count()
}

pub(super) fn logged(part: &str) -> bool {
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

pub(super) fn push(event: sdl::SDL_Event) {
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
    if !is_child() {
        return PrivateDisplay::start(false)
            .run("window::tests::events_reach_the_mapper_and_the_close_request_is_an_event");
    }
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
    if !is_child() {
        return PrivateDisplay::start(false)
            .run("window::tests::the_keyboard_layout_is_read_from_the_os_and_follows_a_switch");
    }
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
    assert_eq!(m.tick().button(by_label).presses, 1);

    // A Russian layout has no Q: the label binding falls back to QWERTY's Q position.
    let status = Command::new("setxkbmap")
        .args(["-layout", "ru"])
        .status()
        .unwrap();
    assert!(status.success());
    for _ in 0..200 {
        p.poll(&mut m);
        if !p
            .keyboard_layout()
            .values()
            .any(|&k| k == Keycode::from_char('q'))
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    p.poll(&mut m);
    assert!(
        !p.keyboard_layout()
            .values()
            .any(|&k| k == Keycode::from_char('q'))
    );
    m.handle(&DeviceEvent::Key {
        scancode: Scancode::A,
        keycode: Keycode::from_char('ф'),
        down: false,
        repeat: false,
    });
    m.handle(&DeviceEvent::Key {
        scancode: Scancode::Q,
        keycode: Keycode::from_char('й'),
        down: true,
        repeat: false,
    });
    m.route();
    assert_eq!(m.tick().button(by_label).presses, 1);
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

pub(super) fn window_event(platform: &Platform, ty: sdl::SDL_EventType) -> sdl::SDL_Event {
    let mut e = sdl::SDL_Event::default();
    e.window = sdl::SDL_WindowEvent {
        r#type: ty,
        // SAFETY: the window is valid.
        windowID: unsafe { sdl::SDL_GetWindowID(platform.window) },
        ..Default::default()
    };
    e
}

// req: ENG-PLAT-005, ENG-PLAT-048
#[test]
#[ignore = "device: X11 display"]
fn x11_modes_switch_at_run_time_and_are_restored() {
    if !is_child() {
        // Borderless fullscreen on X11 needs a window manager.
        return PrivateDisplay::start(true)
            .run("window::tests::x11_modes_switch_at_run_time_and_are_restored");
    }
    let mut p = Platform::init(&config(Some("x11"))).unwrap();
    let windowed = (p.window_size(), p.window_position());
    let start = Instant::now();
    p.set_mode(WindowMode::BorderlessFullscreen);
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(p.mode(), WindowMode::BorderlessFullscreen);
    // The display's own resolution, not a mode change.
    assert_eq!(p.size_in_pixels(), (1920, 1080));
    let start = Instant::now();
    p.set_mode(WindowMode::Windowed);
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(p.mode(), WindowMode::Windowed);
    assert_eq!((p.window_size(), p.window_position()), windowed);

    // Borderless fullscreen is restored on the next start, keeping the windowed size.
    p.set_mode(WindowMode::BorderlessFullscreen);
    let saved = p.window_settings();
    assert_eq!(saved.mode, WindowMode::BorderlessFullscreen);
    assert_eq!(saved.size, (1280, 720));
    drop(p);
    let mut c = config(Some("x11"));
    c.restore = Some(saved);
    let mut p = Platform::init(&c).unwrap();
    assert_eq!(p.mode(), WindowMode::BorderlessFullscreen);
    assert_eq!(p.size_in_pixels(), (1920, 1080));

    // A display-removed event for another display leaves the window as it is.
    let mut removed = sdl::SDL_Event::default();
    removed.display = sdl::SDL_DisplayEvent {
        r#type: sdl::SDL_EVENT_DISPLAY_REMOVED,
        displayID: sdl::SDL_DisplayID(9999),
        ..Default::default()
    };
    push(removed);
    let mut m = InputMapper::new(ActionRegistry::new());
    p.poll(&mut m);
    assert_eq!(p.mode(), WindowMode::BorderlessFullscreen);
    assert_eq!(p.size_in_pixels(), (1920, 1080));
    p.set_mode(WindowMode::Windowed);
    assert_eq!(p.window_size(), (1280, 720));
}

// req: ENG-PLAT-005
#[test]
#[ignore = "device: Wayland display"]
fn borderless_fullscreen_covers_the_display_on_wayland() {
    let mut p = Platform::init(&config(Some("wayland"))).unwrap();
    p.set_mode(WindowMode::BorderlessFullscreen);
    assert_eq!(p.mode(), WindowMode::BorderlessFullscreen);
    assert_eq!(p.size_in_pixels(), (1920, 1080));
}

// req: ENG-PLAT-048
#[test]
#[ignore = "device: X11 display"]
fn saved_window_settings_are_restored() {
    let display = {
        let p = Platform::init(&config(Some("x11"))).unwrap();
        p.display_name()
    };
    let saved = WindowSettings {
        mode: WindowMode::Windowed,
        display: Some(display.clone()),
        size: (1000, 600),
        position: Some((100, 50)),
    };
    let mut c = config(Some("x11"));
    c.restore = Some(saved.clone());
    {
        let p = Platform::init(&c).unwrap();
        assert_eq!(p.window_size(), (1000, 600));
        assert_eq!(p.window_position(), (100, 50));
        assert_eq!(p.window_settings(), saved);
    }
    // A display no longer connected falls back to the primary display.
    let mut gone = saved;
    gone.display = Some("a display that was unplugged".to_owned());
    gone.position = None;
    c.restore = Some(gone);
    let p = Platform::init(&c).unwrap();
    assert_eq!(p.display_name(), display);
    assert_eq!(p.window_position(), (460, 240));
}

// req: ENG-PLAT-048
#[test]
#[ignore = "device: Wayland display"]
fn wayland_restores_the_mode_and_size() {
    let mut c = config(Some("wayland"));
    c.restore = Some(WindowSettings {
        mode: WindowMode::Windowed,
        display: None,
        size: (1000, 600),
        position: None,
    });
    let p = Platform::init(&c).unwrap();
    assert_eq!(p.window_size(), (1000, 600));
    let s = p.window_settings();
    assert_eq!(
        (s.mode, s.size, s.position, s.display),
        (WindowMode::Windowed, (1000, 600), None, None)
    );
}

// req: ENG-PLAT-058
#[test]
#[ignore = "device: X11 display"]
fn a_restored_window_off_its_display_is_fitted() {
    let mut c = config(Some("x11"));
    c.restore = Some(WindowSettings {
        mode: WindowMode::Windowed,
        display: None,
        size: (2560, 1440),
        position: Some((1500, 0)),
    });
    let p = Platform::init(&c).unwrap();
    let (x, y) = p.window_position();
    let (w, h) = p.window_size();
    assert!(
        x >= 0 && y >= 0 && x + w as i32 <= 1920 && y + h as i32 <= 1080,
        "{x},{y} {w}x{h}"
    );
}

// req: ENG-PLAT-052, ENG-PLAT-006
#[test]
#[ignore = "device: X11 display"]
fn capture_gives_relative_motion_and_ends_on_focus_loss() {
    if !is_child() {
        return PrivateDisplay::start(false)
            .run("window::tests::capture_gives_relative_motion_and_ends_on_focus_loss");
    }
    let mut p = Platform::init(&config(Some("x11"))).unwrap();
    let mut r = ActionRegistry::new();
    let set = r.add_set("on_foot");
    let look = r.add_action(set, "look", ValueType::Delta2, false);
    let mut b = Bindings::new(&r);
    b.set(
        look,
        Slot::Primary,
        Some(Binding::input(crate::binding::Input::MouseMotion)),
    );
    let mut m = InputMapper::new(r);
    m.set_bindings(b).unwrap();
    m.enable(&EnabledSets {
        screens: vec![],
        state: vec![set],
    });
    p.poll(&mut m);
    p.set_capture(&mut m, true);
    assert!(p.is_captured());
    // SAFETY: the window is valid.
    assert!(unsafe { sdl::SDL_GetWindowRelativeMouseMode(p.window) });
    // SAFETY: video is initialized.
    let visible = unsafe { sdl::SDL_CursorVisible() };
    assert!(!visible, "the cursor is hidden during capture");
    // 1,000 counts of motion in 100 events sum to 1,000.
    for _ in 0..100 {
        let mut e = sdl::SDL_Event::default();
        e.motion = sdl::SDL_MouseMotionEvent {
            r#type: sdl::SDL_EVENT_MOUSE_MOTION,
            // SAFETY: the window is valid.
            windowID: unsafe { sdl::SDL_GetWindowID(p.window) },
            xrel: 10.0,
            ..Default::default()
        };
        push(e);
    }
    p.poll(&mut m);
    m.route();
    assert_eq!(m.tick().delta2(look).x, 1000.0);

    // Focus lost releases capture; focus regained doesn't take it again.
    push(window_event(&p, sdl::SDL_EVENT_WINDOW_FOCUS_LOST));
    let events = p.poll(&mut m);
    assert!(events.contains(&PlatformEvent::FocusLost));
    assert!(
        !p.is_focused(),
        "step 6 mutes audio from this (ENG-AUD-022)"
    );
    assert!(!p.is_captured());
    // SAFETY: video is initialized.
    let visible = unsafe { sdl::SDL_CursorVisible() };
    assert!(visible, "the cursor is shown again");
    // SAFETY: the window is valid.
    assert!(!unsafe { sdl::SDL_GetWindowRelativeMouseMode(p.window) });
    push(window_event(&p, sdl::SDL_EVENT_WINDOW_FOCUS_GAINED));
    let events = p.poll(&mut m);
    assert!(events.contains(&PlatformEvent::FocusGained));
    assert!(p.is_focused());
    assert!(!p.is_captured());
    // SAFETY: the window is valid.
    assert!(!unsafe { sdl::SDL_GetWindowRelativeMouseMode(p.window) });
}

// req: ENG-PLAT-060
#[test]
#[ignore = "device: X11 display"]
fn the_clipboard_keeps_utf8_text_on_x11() {
    let mut p = Platform::init(&config(Some("x11"))).unwrap();
    let text = "Привет, Γειά σου, café";
    assert!(p.set_clipboard_text(text));
    assert_eq!(p.clipboard_text().as_deref(), Some(text));
}

// req: ENG-PLAT-007
#[test]
#[ignore = "device: X11 display"]
fn a_hidden_window_is_reported_and_takes_the_hidden_frame_cap() {
    let mut p = Platform::init(&config(Some("x11"))).unwrap();
    let mut m = InputMapper::new(ActionRegistry::new());
    p.poll(&mut m);
    assert!(!p.is_hidden());
    // SAFETY: the window is valid.
    unsafe { sdl::SDL_HideWindow(p.window) };
    let events = p.poll(&mut m);
    assert!(events.contains(&PlatformEvent::Hidden), "{events:?}");
    assert!(p.is_hidden());
    let cap = crate::pacing::FrameCap::Fps(144).effective(p.is_hidden());
    assert_eq!(cap, crate::pacing::FrameCap::HIDDEN);
    // SAFETY: the window is valid.
    unsafe { sdl::SDL_ShowWindow(p.window) };
    // SAFETY: the window is valid.
    unsafe { sdl::SDL_SyncWindow(p.window) };
    let events = p.poll(&mut m);
    assert!(events.contains(&PlatformEvent::Shown), "{events:?}");
}

// req: ENG-PLAT-045
#[test]
#[ignore = "device: X11 display"]
fn text_input_turns_on_sdl_and_the_mapper_together() {
    let mut p = Platform::init(&config(Some("x11"))).unwrap();
    let mut m = InputMapper::new(ActionRegistry::new());
    p.set_text_input(&mut m, true);
    assert!(p.text_input_active() && m.text_input());
    p.set_text_input(&mut m, false);
    assert!(!p.text_input_active() && !m.text_input());
}

// req: ENG-PLAT-035
#[test]
#[ignore = "device: X11 display"]
fn a_3840x2160_display_at_150_percent_reports_physical_size_and_1_5() {
    if !is_child() {
        return PrivateDisplay::start_with(true, "3840x2160x24").run(
            "window::tests::a_3840x2160_display_at_150_percent_reports_physical_size_and_1_5",
        );
    }
    // Xft.dpi set to 144, as a desktop at 150 % scaling does.
    let mut xrdb = Command::new("xrdb")
        .arg("-merge")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        xrdb.stdin
            .take()
            .unwrap()
            .write_all(b"Xft.dpi: 144\n")
            .unwrap();
    }
    assert!(xrdb.wait().unwrap().success());
    let mut p = Platform::init(&config(Some("x11"))).unwrap();
    assert_eq!(p.scale_factor(), 1.5);
    p.set_mode(WindowMode::BorderlessFullscreen);
    assert_eq!(p.size_in_pixels(), (3840, 2160));
    assert_eq!(p.scale_factor(), 1.5);
}

/// The SDL back end without any display: SDL's dummy video driver, so these run in every
/// test run, also on the Windows CI runner, which runs no device tests.
#[test]
fn the_back_end_runs_on_the_dummy_driver() {
    let mut p = Platform::init(&config(Some("dummy"))).unwrap();
    assert_eq!(p.display_server(), DisplayServer::Other);
    assert_eq!(p.minimum_size(), MIN_SIZE);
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
    let events = p.poll(&mut m);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, PlatformEvent::Device(DeviceEvent::Key { .. })))
    );
    m.route();
    assert_eq!(m.tick().button(interact).presses, 1);
}
