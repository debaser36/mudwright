//! The game settings the test game registers, checked as startup checks them.

use mudwright::game_settings;

// req: ENG-DLG-057
#[test]
fn without_a_leave_text_startup_names_the_setting_and_with_only_one_reports_the_defaults() {
    let mut game = testgame::game();
    game.dialogue.leave_text = None;
    let error = game_settings(&game).unwrap_err();
    assert!(error.contains("`leave text`"), "{error}");
    // Only a leave text: every other dialogue setting takes its default.
    let mut game = mudwright::Game::new("settings", "Settings");
    game.dialogue.leave_text = Some("leave".to_owned());
    assert_eq!(
        game_settings(&game).unwrap(),
        "dialogue settings: detention off, conversation distance 5 m, line advance wait, \
         reading time 1 s + 0.05 s per character, leave text `leave`"
    );
}
