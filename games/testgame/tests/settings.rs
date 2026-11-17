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
            "without_a_leave_text_startup_stops_naming_the_setting_and_with_only_one_reports_the_defaults",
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
