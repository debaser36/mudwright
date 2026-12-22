//! The test game builds and runs on the engine (ENG-GOAL-001).

use std::process::Command;

// req: ENG-GOAL-001
#[test]
fn the_test_game_runs_and_exits_cleanly() {
    let dir = std::env::temp_dir().join(format!("mudwright-runs-{}", std::process::id()));
    let status = Command::new(env!("CARGO_BIN_EXE_testgame"))
        .args(["--test-hooks", "--test-quit-at-frame", "5", "--user-data"])
        .arg(&dir)
        // SDL's dummy video driver: no display needed.
        .env("SDL_VIDEO_DRIVER", "dummy")
        .status()
        .expect("start the test game");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(status.success(), "the test game exited with {status}");
}
