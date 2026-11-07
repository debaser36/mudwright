//! The test game builds and runs on the engine (ENG-GOAL-001).

use std::process::Command;

// req: ENG-GOAL-001
#[test]
fn the_test_game_runs_and_exits_cleanly() {
    let status = Command::new(env!("CARGO_BIN_EXE_testgame"))
        .status()
        .expect("start the test game");
    assert!(status.success(), "the test game exited with {status}");
}
