//! The test game's close handler: the engine's close confirmation, which a close request
//! shows, a second close request skips, and the OS's quit requests never show.

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use mudwright::{PlayerSettings, Request, Runner, StateId};
use mudwright_screens::{CLOSE_CONFIRM_SCREEN, MAIN_MENU_SCREEN, Views, close_button};

/// The log line of a close request the game's handler handles.
const HANDLED: &str = "close request: the game's close handler handles it";

/// A fresh user data folder, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-close-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.0.join("log.txt")).unwrap_or_default()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The test game with SDL's dummy video driver and the test hooks on.
fn game(dir: &Dir, hooks: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_testgame"));
    cmd.arg("--user-data")
        .arg(&dir.0)
        .arg("--test-hooks")
        .args(hooks)
        .env("SDL_VIDEO_DRIVER", "dummy");
    cmd
}

fn run(dir: &Dir, hooks: &[&str]) -> Output {
    game(dir, hooks).output().expect("start the test game")
}

/// A step that confirms nothing: the test sets focus and confirms through the screens.
struct Steps(bool);

impl mudwright::FrameSteps for Steps {
    fn input(&mut self, _: &mut mudwright_platform::InputMapper) {}

    fn screens(
        &mut self,
        _: &mut mudwright_platform::InputMapper,
        input: &mut mudwright_screens::ScreenInput<'_>,
    ) {
        if std::mem::take(&mut self.0) {
            input.confirm();
        }
    }

    fn tick(&mut self, _: &mut mudwright::TickCx<'_>) {}
}

// req: ENG-PLAT-033
#[test]
fn the_test_games_close_handler_shows_the_confirmation_with_no_focused() {
    let mut game = testgame::game();
    let mut handler = game
        .close_handler
        .take()
        .expect("the test game has a close handler");
    let mut runner = Runner::new(
        std::mem::take(&mut game.states),
        game.registry.clone(),
        game.tick,
    );
    runner.set_screens(std::mem::take(&mut game.screens));
    let player = PlayerSettings::new(
        std::mem::take(&mut game.settings),
        std::env::temp_dir().join("mudwright-close-unused.toml"),
    );
    let frame = |runner: &mut Runner, confirm: bool| {
        runner.frame(Duration::from_millis(16), &mut Steps(confirm));
        let viewport = mudwright_ui::Viewport::new(1920, 1080);
        runner.ui_update(viewport, Views::new(&player.settings));
    };
    runner.request(Request::to(StateId::MAIN_MENU, "test").0);
    frame(&mut runner, false);
    frame(&mut runner, false);
    assert_eq!(runner.screens.focus_holder(), Some(MAIN_MENU_SCREEN));
    // The handler opens the confirmation over the main menu, shown with no focused.
    handler(&mut runner.screens);
    frame(&mut runner, false);
    frame(&mut runner, false);
    assert_eq!(runner.screens.focus_holder(), Some(CLOSE_CONFIRM_SCREEN));
    for yes in [true, false] {
        assert!(
            runner
                .ui
                .rect(CLOSE_CONFIRM_SCREEN, close_button(yes))
                .is_some()
        );
    }
    assert_eq!(
        runner.ui.focused(CLOSE_CONFIRM_SCREEN),
        Some(close_button(false))
    );
    // Confirming no dismisses the close request, and the game goes on.
    frame(&mut runner, true);
    assert_eq!(
        runner.screens.take_menu_requests(),
        [mudwright_screens::MenuRequest::DismissClose]
    );
    frame(&mut runner, false);
    assert!(!runner.screens.is_open(CLOSE_CONFIRM_SCREEN));
}

// req: ENG-PLAT-033
#[test]
fn a_close_request_in_the_main_menu_goes_to_the_handler_and_the_game_keeps_running() {
    let dir = Dir::new("one");
    let out = run(
        &dir,
        &["--test-close-at-frame", "5", "--test-quit-at-frame", "40"],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let log = dir.log();
    assert_eq!(log.matches(HANDLED).count(), 1, "{log}");
    assert!(!log.contains("close request: requesting Exit"), "{log}");
    assert!(log.contains("quitting at frame 40"), "{log}");
}

// req: ENG-PLAT-055
#[test]
fn a_second_close_request_while_the_confirmation_shows_exits_also_within_one_frame() {
    for (name, second) in [("later", "10"), ("same", "5")] {
        let dir = Dir::new(name);
        let out = run(
            &dir,
            &[
                "--test-close-at-frame",
                "5",
                "--test-close-at-frame",
                second,
                "--test-quit-at-frame",
                "2000",
            ],
        );
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let log = dir.log();
        assert_eq!(log.matches(HANDLED).count(), 1, "{name}: {log}");
        assert!(
            log.contains("close request: requesting Exit"),
            "{name}: {log}"
        );
        // The close request, not the quit hook, ends the main menu. With no frame cap, the hook's
        // frame may come while Exit shuts down, which ignores it.
        let before_exit = log.split("main_menu -> exit").next().unwrap();
        assert!(log.contains("main_menu -> exit"), "{name}: {log}");
        assert!(
            !before_exit.contains("quitting at frame 2000"),
            "{name}: {log}"
        );
    }
}

/// Waits up to 10 s for the log file to contain `text`.
#[cfg(unix)]
fn wait_for_log(dir: &Dir, text: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if dir.log().contains(text) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

// req: ENG-PLAT-047
#[cfg(unix)]
#[test]
fn sigterm_and_sigint_end_the_test_game_without_the_confirmation() {
    for signal in ["-TERM", "-INT"] {
        let dir = Dir::new("signal");
        // At 30 fps, the hook's quit is 100 s away.
        let mut child = game(&dir, &["--frame-cap", "30", "--test-quit-at-frame", "3000"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        assert!(
            wait_for_log(&dir, MAIN_MENU_SCREEN),
            "{signal}: no main menu"
        );
        let sent = Command::new("kill")
            .args([signal, &child.id().to_string()])
            .status()
            .unwrap();
        assert!(sent.success());
        let started = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if started.elapsed() > Duration::from_secs(10) {
                let _ = child.kill();
                panic!("{signal}: the test game still runs");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(status.success(), "{signal}: {status}");
        let log = dir.log();
        assert!(
            log.contains("OS quit request: requesting Exit"),
            "{signal}: {log}"
        );
        assert!(!log.contains(HANDLED), "{signal}: {log}");
    }
}
