use mudwright_platform::{ActionRegistry, InputSnapshot, Scancode};

fn main() {
    let input = InputSnapshot::at_rest(&ActionRegistry::new());
    let _ = input.key_down(Scancode::SPACE);
}
