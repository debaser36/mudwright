//! The test game's data content, validated as the engine loads it.

use std::sync::Arc;

use mudwright_content::{
    KindRegistry, Layer, LogicRegistry, bindings_kind, collect_bindings, read_root, validate_stack,
};
use mudwright_platform::{
    ActionRegistry, Bindings, DeviceType, GamepadButton, Input, Slot, Source, ValueType,
};

/// The actions `main.rs` registers.
fn registry() -> ActionRegistry {
    let mut r = ActionRegistry::new();
    let on_foot = r.add_set("on_foot");
    r.add_action(on_foot, "jump", ValueType::Button, false);
    r.add_action(on_foot, "move", ValueType::Axis2, false);
    r
}

fn game_layer() -> Layer {
    Layer {
        mod_id: None,
        files: read_root(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/content"
        )))
        .unwrap(),
    }
}

fn bindings(report: &mudwright_content::StackReport, r: &ActionRegistry) -> Bindings {
    collect_bindings(report.content.entries.values().map(|c| &c.entry), r)
}

// req: ENG-DATA-057
#[test]
fn a_mod_patches_jumps_gamepad_binding_of_the_test_games_on_foot_entry() {
    let r = registry();
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(bindings_kind(Arc::new(r.clone())));
    let logic = LogicRegistry::new();
    let base = validate_stack(&[game_layer()], &kinds, &logic);
    assert!(base.content.errors.is_empty(), "{:?}", base.content.errors);
    let patch = Layer {
        mod_id: Some("pad".to_owned()),
        files: vec![(
            "mods/pad/bindings.toml".to_owned(),
            "[[bindings]]\nid = \"on_foot\"\npatch = true\n\n[bindings.actions.jump]\ngamepad = [{ button = \"east\" }]\n".to_owned(),
        )],
    };
    let modded = validate_stack(&[game_layer(), patch], &kinds, &logic);
    assert!(modded.mods[0].active, "{:?}", modded.mods[0].errors);
    let (before, after) = (bindings(&base, &r), bindings(&modded, &r));
    let set = r.set("on_foot").unwrap();
    let jump = r.action(set, "jump").unwrap();
    assert_eq!(
        after
            .of(jump)
            .get(DeviceType::Gamepad, Slot::Primary)
            .map(|b| b.source),
        Some(Source::Input(Input::GamepadButton(GamepadButton::East)))
    );
    for action in r.actions_of(set) {
        for device in DeviceType::ALL {
            for slot in [Slot::Primary, Slot::Secondary] {
                if (*action, device) != (jump, DeviceType::Gamepad) {
                    assert_eq!(
                        after.of(*action).get(device, slot),
                        before.of(*action).get(device, slot)
                    );
                }
            }
        }
    }
}
