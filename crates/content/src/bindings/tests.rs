use std::sync::Arc;

use mudwright_platform::{
    ActionRegistry, DeviceType, GamepadButton, Input, KeyMatch, Scancode, Slot, Source, ValueType,
};

use super::*;
use crate::logic::LogicRegistry;
use crate::schema::KindRegistry;
use crate::stack::{Layer, validate_stack};
use crate::validate::validate;

fn registry() -> Arc<ActionRegistry> {
    let mut r = ActionRegistry::new();
    let set = r.add_set("on_foot");
    r.add_action(set, "jump", ValueType::Button, false);
    r.add_action(set, "interact", ValueType::Button, false);
    r.add_action(set, "move", ValueType::Axis2, false);
    Arc::new(r)
}

fn kinds(registry: &Arc<ActionRegistry>) -> KindRegistry {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(bindings_kind(registry.clone()));
    kinds
}

const ON_FOOT: &str = r#"[[bindings]]
id = "on_foot"

[bindings.actions.jump]
keyboard_mouse = [{ key = "Space", match = "position" }]
gamepad = [{ button = "south" }]

[bindings.actions.interact]
keyboard_mouse = [{ key = "E", match = "label", position = "E" }]
gamepad = [{ button = "west" }]

[bindings.actions.move]
keyboard_mouse = [{ keys = { up = "W", down = "S", left = "A", right = "D" } }]
gamepad = [{ stick = "left", dead_zone = 0.2, curve = "squared" }]
"#;

fn key(b: &Bindings, r: &ActionRegistry, action: &str, device: DeviceType) -> Option<Source> {
    let set = r.set("on_foot")?;
    b.of(r.action(set, action)?)
        .get(device, Slot::Primary)
        .map(|b| b.source)
}

#[test]
fn a_valid_entry_becomes_the_platforms_bindings() {
    let r = registry();
    let v = validate(
        &[("b.toml".to_owned(), ON_FOOT.to_owned())],
        &kinds(&r),
        &LogicRegistry::new(),
    );
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    let b = collect_bindings(v.entries.values().map(|c| &c.entry), &r);
    assert_eq!(
        key(&b, &r, "jump", DeviceType::KeyboardMouse),
        Some(Source::Input(Input::Key(KeyMatch::Position(
            Scancode::SPACE
        ))))
    );
    assert_eq!(
        key(&b, &r, "jump", DeviceType::Gamepad),
        Some(Source::Input(Input::GamepadButton(GamepadButton::South)))
    );
    assert!(matches!(
        key(&b, &r, "move", DeviceType::KeyboardMouse),
        Some(Source::KeyVector { .. })
    ));
    let set = r.set("on_foot").unwrap();
    let stick = b
        .of(r.action(set, "move").unwrap())
        .get(DeviceType::Gamepad, Slot::Primary)
        .unwrap();
    assert_eq!(
        (stick.dead_zone, stick.curve),
        (0.2, mudwright_platform::Curve::Squared)
    );
}

// req: ENG-DATA-056, ENG-PLAT-021, ENG-PLAT-039
#[test]
fn invalid_bindings_are_reported_naming_file_line_entry_and_action() {
    let r = registry();
    let cases = [
        // An action set that isn't registered.
        (
            "set.toml",
            "[[bindings]]\nid = \"flying\"\n\n[bindings.actions.jump]\ngamepad = [{ button = \"south\" }]\n",
            2,
            "flying",
        ),
        // An action the set doesn't have.
        (
            "action.toml",
            "[[bindings]]\nid = \"on_foot\"\n\n[bindings.actions.crouch]\ngamepad = [{ button = \"east\" }]\n",
            4,
            "crouch",
        ),
        // A source that doesn't fit the value type: a stick on a button action.
        (
            "type.toml",
            "[[bindings]]\nid = \"on_foot\"\n\n[bindings.actions.jump]\ngamepad = [{ stick = \"left\" }]\n",
            4,
            "jump",
        ),
        // Three gamepad bindings.
        (
            "many.toml",
            "[[bindings]]\nid = \"on_foot\"\n\n[bindings.actions.jump]\ngamepad = [{ button = \"south\" }, { button = \"east\" }, { button = \"north\" }]\n",
            5,
            "jump",
        ),
        // One input bound twice within the set.
        (
            "twice.toml",
            "[[bindings]]\nid = \"on_foot\"\n\n[bindings.actions.jump]\ngamepad = [{ button = \"south\" }]\n\n[bindings.actions.interact]\ngamepad = [{ button = \"south\" }]\n",
            7,
            "interact",
        ),
        // A key combination: a key group on a button action.
        (
            "combo.toml",
            "[[bindings]]\nid = \"on_foot\"\n\n[bindings.actions.jump]\nkeyboard_mouse = [{ keys = { negative = \"Left Ctrl\", positive = \"S\" } }]\n",
            4,
            "jump",
        ),
    ];
    for (file, text, line, action) in cases {
        let v = validate(
            &[(file.to_owned(), text.to_owned())],
            &kinds(&r),
            &LogicRegistry::new(),
        );
        // Cook mode reports the same error and writes nothing.
        let root =
            std::env::temp_dir().join(format!("mudwright-bindings-{}-{file}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(file), text).unwrap();
        let package = root.join("out.mwpk");
        let cooked =
            crate::cooked::cook_content_mode(&root, &kinds(&r), &LogicRegistry::new(), &package);
        let _ = std::fs::remove_dir_all(&root);
        match cooked {
            Err(crate::cooked::CookFailure::Invalid(errors)) => {
                assert_eq!(errors, v.errors, "{file}")
            }
            other => panic!("{file}: {other:?}"),
        }
        assert_eq!(v.errors.len(), 1, "{file}: {:?}", v.errors);
        assert!(v.entries.is_empty(), "{file}: the entry is dropped");
        let e = v.errors[0].to_string();
        let entry = if file == "set.toml" {
            "flying"
        } else {
            "on_foot"
        };
        assert!(
            e.contains(file)
                && e.contains(&format!("line {line}"))
                && e.contains(entry)
                && e.contains(&format!("`{action}`")),
            "{file}: {e}"
        );
    }
}

// req: ENG-DATA-057
#[test]
fn a_mod_patches_one_actions_bindings_for_one_device_type() {
    let r = registry();
    let base = Layer {
        mod_id: None,
        files: vec![("b.toml".to_owned(), ON_FOOT.to_owned())],
    };
    let patch = Layer {
        mod_id: Some("pad".to_owned()),
        files: vec![(
            "mods/pad/b.toml".to_owned(),
            "[[bindings]]\nid = \"on_foot\"\npatch = true\n\n[bindings.actions.jump]\ngamepad = [{ button = \"east\" }]\n\n[bindings.actions.interact]\n".to_owned(),
        )],
    };
    let base_only = validate_stack(
        std::slice::from_ref(&base),
        &kinds(&r),
        &LogicRegistry::new(),
    );
    let report = validate_stack(&[base, patch], &kinds(&r), &LogicRegistry::new());
    assert!(report.mods[0].active, "{:?}", report.mods[0].errors);
    let before = collect_bindings(base_only.content.entries.values().map(|c| &c.entry), &r);
    let after = collect_bindings(report.content.entries.values().map(|c| &c.entry), &r);
    assert_eq!(
        key(&after, &r, "jump", DeviceType::Gamepad),
        Some(Source::Input(Input::GamepadButton(GamepadButton::East)))
    );
    for action in ["jump", "interact", "move"] {
        for device in DeviceType::ALL {
            if (action, device) != ("jump", DeviceType::Gamepad) {
                assert_eq!(
                    key(&after, &r, action, device),
                    key(&before, &r, action, device),
                    "{action} {device:?}"
                );
            }
        }
    }
}

// req: ENG-PLAT-038
#[test]
fn the_d_pad_binds_a_2d_axis_and_only_as_true() {
    let r = registry();
    let text = ON_FOOT.replace(
        r#"gamepad = [{ stick = "left", dead_zone = 0.2, curve = "squared" }]"#,
        r#"gamepad = [{ stick = "left" }, { dpad = true }]"#,
    );
    let v = validate(
        &[("b.toml".to_owned(), text)],
        &kinds(&r),
        &LogicRegistry::new(),
    );
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    let b = collect_bindings(v.entries.values().map(|c| &c.entry), &r);
    let set = r.set("on_foot").unwrap();
    let dpad = b
        .of(r.action(set, "move").unwrap())
        .get(DeviceType::Gamepad, Slot::Secondary)
        .map(|b| b.source);
    assert_eq!(dpad, Some(Source::Input(Input::GamepadDpad)));
    // The d-pad drives no button action, and `dpad = false` names no source.
    for wrong in [
        r#"gamepad = [{ dpad = true }]"#,
        r#"gamepad = [{ dpad = false }]"#,
    ] {
        let text = ON_FOOT.replacen(r#"gamepad = [{ button = "south" }]"#, wrong, 1);
        let v = validate(
            &[("b.toml".to_owned(), text)],
            &kinds(&r),
            &LogicRegistry::new(),
        );
        assert_eq!(v.errors.len(), 1, "{wrong}: {:?}", v.errors);
    }
}
