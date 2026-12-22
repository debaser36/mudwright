use mudwright_platform::{ActionRegistry, ActionValue, InputSnapshot, ValueType};

fn main() {
    let mut registry = ActionRegistry::new();
    let set = registry.add_set("on_foot");
    let jump = registry.add_action(set, "jump", ValueType::Button, false);
    let input = InputSnapshot::at_rest(&registry);
    if let ActionValue::Key(_) = input.value(jump) {}
}
