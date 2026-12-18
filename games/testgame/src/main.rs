//! The engine's test game (ENG-GOAL-001), registered in its library.

/// The engine's allocator, so a failed allocation leaves a crash report (ENG-DIAG-001).
#[global_allocator]
static ALLOCATOR: mudwright::Allocator = mudwright::Allocator;

fn main() {
    std::process::exit(mudwright::run(testgame::game()));
}
