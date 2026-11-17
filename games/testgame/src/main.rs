//! The engine's test game (ENG-GOAL-001), registered in its library.

fn main() {
    std::process::exit(mudwright::run(testgame::game()));
}
