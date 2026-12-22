//! The game settings the test game registers, checked at startup.

use std::process::Command;

use mudwright::game_settings;

/// Set in the child run of the startup test: the user data folder it starts with.
const CHILD: &str = "MUDWRIGHT_TEST_NO_LEAVE_TEXT";

// req: ENG-DLG-057
#[test]
fn without_a_leave_text_startup_stops_naming_the_setting_and_with_only_one_reports_the_defaults() {
    if let Some(user_data) = std::env::var_os(CHILD) {
        // The child: the test game registered without a leave text starts up.
        let mut game = testgame::game();
        game.dialogue.leave_text = None;
        std::process::exit(mudwright::run_with_args(
            game,
            vec!["--user-data".into(), user_data],
        ));
    }
    // The test game sets only a leave text: every other dialogue setting takes its default.
    assert_eq!(
        game_settings(&testgame::game()).unwrap(),
        "dialogue settings: detention off, conversation distance 5 m, line advance wait, \
         reading time 1 s + 0.05 s per character, leave text `leave`"
    );
    // Registered without one, startup stops: this test runs again as its own process, with
    // SDL's dummy video driver so the error box returns at once.
    let user_data = std::env::temp_dir().join(format!("mudwright-settings-{}", std::process::id()));
    std::fs::create_dir_all(&user_data).unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "settings::without_a_leave_text_startup_stops_naming_the_setting_and_with_only_one_reports_the_defaults",
            "--exact",
            "--nocapture",
        ])
        .env(CHILD, &user_data)
        .env("SDL_VIDEO_DRIVER", "dummy")
        .output()
        .unwrap();
    let log = std::fs::read_to_string(user_data.join("log.txt")).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&user_data);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("`leave text` isn't set"), "{stderr}");
    assert!(log.contains("`leave text` isn't set"), "{log}");
}

/// Step 1's screen input: a confirm for the focus holder.
struct Confirm(bool);

impl mudwright::FrameSteps for Confirm {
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

// req: ENG-UI-031
#[test]
fn the_test_games_gameplay_toggle_shows_on_its_page_and_changing_it_applies_it_once() {
    use mudwright::{PlayerSettings, Request, Runner, StateId};
    use mudwright_screens::{SETTINGS_SCREEN, Views, settings_control, settings_tab};

    let mut game = testgame::game();
    let mut runner = Runner::new(
        std::mem::take(&mut game.states),
        game.registry.clone(),
        game.tick,
    );
    runner.set_screens(std::mem::take(&mut game.screens));
    let dir = std::env::temp_dir().join(format!("mudwright-hints-{}", std::process::id()));
    let path = dir.join(mudwright_screens::SETTINGS_FILE);
    let mut player = PlayerSettings::new(std::mem::take(&mut game.settings), path);
    // At start, loading applies every setting once.
    player.load();
    assert_eq!(testgame::hints_applied(), [true]);
    let frame = |runner: &mut Runner, player: &mut PlayerSettings, confirm: bool| {
        let report = runner.frame(std::time::Duration::from_millis(16), &mut Confirm(confirm));
        let viewport = mudwright_ui::Viewport::new(1920, 1080);
        runner.ui_update(viewport, Views::new(&player.settings));
        let transitioned = !report.applied.is_empty();
        player.update(
            &mut runner.screens,
            std::time::Duration::from_millis(16),
            transitioned,
        );
    };
    runner.request(Request::to(StateId::MAIN_MENU, "test").0);
    frame(&mut runner, &mut player, false);
    runner.screens.open(SETTINGS_SCREEN);
    frame(&mut runner, &mut player, false);
    frame(&mut runner, &mut player, false);
    let shown = |runner: &Runner, id| runner.ui.rect(SETTINGS_SCREEN, id).is_some();
    let toggle = settings_control(testgame::HINTS);
    assert!(shown(&runner, settings_tab("gameplay")));
    assert!(
        !shown(&runner, toggle),
        "the first page is the engine's audio"
    );

    // The gameplay tab, then the toggle.
    for id in [settings_tab("gameplay"), toggle] {
        assert!(
            runner.ui.set_focus(SETTINGS_SCREEN, id),
            "{id:?} isn't shown"
        );
        frame(&mut runner, &mut player, true);
        frame(&mut runner, &mut player, false);
    }
    assert!(shown(&runner, toggle));
    frame(&mut runner, &mut player, false);
    assert_eq!(testgame::hints_applied(), [true, false], "applied once");
    assert!(runner.screens.is_open(SETTINGS_SCREEN));
    let _ = std::fs::remove_dir_all(&dir);
}

// req: ENG-UI-028
#[test]
fn the_test_game_reads_the_settings_file_at_start_and_writes_it_at_exit() {
    let dir = std::env::temp_dir().join(format!("mudwright-persist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(mudwright_screens::SETTINGS_FILE);
    // Three settings changed in an earlier run.
    std::fs::write(
        &file,
        "[audio]\nplay_unfocused = true\n[audio.volume]\nmusic = 0.5\n[testgame]\nhints = false\n",
    )
    .unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_testgame"))
            .args(["--test-hooks", "--test-quit-at-frame", "5", "--user-data"])
            .arg(&dir)
            .env("SDL_VIDEO_DRIVER", "dummy")
            .status()
            .unwrap()
    };
    let status = run();
    assert!(status.success(), "{status}");
    let text = std::fs::read_to_string(&file).unwrap();
    let table: toml::Table = text.parse().unwrap();
    let get = |owner: &str, path: &[&str]| {
        let mut v = &table[owner];
        for p in path {
            v = &v[p];
        }
        v.clone()
    };
    // The three values were loaded and written back at exit, with every other setting.
    assert_eq!(
        get("audio", &["play_unfocused"]),
        toml::Value::Boolean(true)
    );
    assert_eq!(get("audio", &["volume", "music"]), toml::Value::Float(0.5));
    assert_eq!(get("testgame", &["hints"]), toml::Value::Boolean(false));
    assert_eq!(get("audio", &["volume", "master"]), toml::Value::Float(1.0));
    assert_eq!(
        get("platform", &["window", "mode"]),
        toml::Value::String("windowed".to_owned())
    );
    // A second run without changes leaves them.
    assert!(run().success());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    let _ = std::fs::remove_dir_all(&dir);
}
