use mudwright_platform::{ActionRegistry, ActionValue, InputSnapshot, ValueType};

fn system(input: &InputSnapshot, jump: mudwright_platform::ActionId) -> bool {
    match input.value(jump) {
        ActionValue::Button(b) => b.presses > 0,
        ActionValue::Axis1(_) | ActionValue::Axis2(_) | ActionValue::Delta2(_) => false,
    }
}

fn main() {
    let mut registry = ActionRegistry::new();
    let set = registry.add_set("on_foot");
    let jump = registry.add_action(set, "jump", ValueType::Button, false);
    let input = InputSnapshot::at_rest(&registry);
    assert!(!system(&input, jump));
}
