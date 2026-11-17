//! The game settings the test game registers, checked at startup. One test: a run installs
//! the process's logger.

use mudwright::game_settings;

// req: ENG-DLG-057
#[test]
fn without_a_leave_text_startup_stops_naming_the_setting_and_with_only_one_reports_the_defaults() {
    // The test game sets only a leave text: every other dialogue setting takes its default.
    assert_eq!(
        game_settings(&testgame::game()).unwrap(),
        "dialogue settings: detention off, conversation distance 5 m, line advance wait, \
         reading time 1 s + 0.05 s per character, leave text `leave`"
    );
    // Registered without one, startup stops with exit code 1 and logs the setting's name.
    let user_data = std::env::temp_dir().join(format!("mudwright-settings-{}", std::process::id()));
    std::fs::create_dir_all(&user_data).unwrap();
    let mut game = testgame::game();
    game.dialogue.leave_text = None;
    let code = mudwright::run_with_args(game, vec!["--user-data".into(), user_data.clone().into()]);
    let log = std::fs::read_to_string(user_data.join("log.txt")).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&user_data);
    assert_eq!(code, 1);
    assert!(log.contains("`leave text` isn't set"), "{log}");
}
