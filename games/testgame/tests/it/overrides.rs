//! The player's binding overrides in the test game: stored with the settings, applied on top
//! of the default bindings content after a restart, and resolved on load with warnings.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use mudwright::PlayerSettings;
use mudwright_content::{
    KindRegistry, Layer, LogicRegistry, bindings_kind, collect_bindings, read_root, validate_stack,
};
use mudwright_platform::{
    ActionRegistry, Bindings, DeviceEvent, DeviceType, EnabledSets, InputMapper, Keycode, Scancode,
    Slot, rebound_key,
};
use mudwright_screens::{BindingRequest, Rebinding, SETTINGS_FILE};

/// A fresh directory, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("mudwright-overrides-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const BINDINGS_CONTENT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/content/bindings.toml");

/// The bindings the test game's data content sets.
fn content_bindings(registry: &ActionRegistry) -> Bindings {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(bindings_kind(Arc::new(registry.clone())));
    mudwright_world::register_world_kinds(&mut kinds, Arc::new(mudwright_world::NoBounds));
    let layer = Layer {
        mod_id: None,
        files: read_root(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/content"))).unwrap(),
    };
    let report = validate_stack(&[layer], &kinds, &LogicRegistry::new());
    assert!(
        report.content.errors.is_empty(),
        "{:?}",
        report.content.errors
    );
    collect_bindings(report.content.entries.values().map(|c| &c.entry), registry)
}

/// The test game process with `user_data`, quitting after 5 frames; its log.
fn run_game(user_data: &Path) -> String {
    let status = Command::new(env!("CARGO_BIN_EXE_testgame"))
        .args(["--test-hooks", "--test-quit-at-frame", "5", "--user-data"])
        .arg(user_data)
        .env("SDL_VIDEO_DRIVER", "dummy")
        .status()
        .unwrap();
    let log = std::fs::read_to_string(user_data.join("log.txt")).unwrap_or_default();
    assert!(status.success(), "{status}\n{log}");
    log
}

fn key(scancode: Scancode, c: char, down: bool) -> DeviceEvent {
    DeviceEvent::Key {
        scancode,
        keycode: Keycode::from_char(c),
        down,
        repeat: false,
    }
}

// req: ENG-PLAT-019
#[test]
fn jump_rebound_to_j_jumps_after_a_restart_and_the_bindings_content_is_unchanged() {
    let before = std::fs::read(BINDINGS_CONTENT).unwrap();
    let dir = Dir::new("restart");
    let file = dir.0.join(SETTINGS_FILE);
    let game = testgame::game();
    let registry = game.registry.clone();
    let on_foot = registry.set("on_foot").unwrap();
    let jump = registry.action(on_foot, "jump").unwrap();
    let (device, slot) = (DeviceType::KeyboardMouse, Slot::Primary);

    // The rebinding screen's request binds jump's key to J, and closing the settings screen
    // writes the file, as the main loop does.
    let mut rebinding = Rebinding::new(
        registry.clone(),
        content_bindings(&registry),
        game.rebindable.clone(),
    );
    let replaced = rebinding.bindings().of(jump).get(device, slot).copied();
    let binding = rebound_key(replaced.as_ref(), Scancode::J, Keycode::from_char('j'));
    assert!(rebinding.request(BindingRequest::Bind {
        action: jump,
        device,
        slot,
        binding,
    }));
    let mut player = PlayerSettings::new(game.settings, file.clone());
    player.load();
    player.set_overrides(rebinding.overrides(), &registry);
    player.store();

    // A restart of the test game reads the override and writes it back at exit.
    let log = run_game(&dir.0);
    assert!(!log.contains("binding override"), "{log}");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("key = \"J\""), "{text}");

    // The restarted game's bindings, from the file it left: J jumps and Space no longer does.
    let game = testgame::game();
    let mut player = PlayerSettings::new(game.settings, file);
    player.load();
    let mut rebinding = Rebinding::new(
        registry.clone(),
        content_bindings(&registry),
        game.rebindable.clone(),
    );
    rebinding.set_overrides(player.overrides());
    let mut mapper = InputMapper::new(registry.clone());
    mapper.set_bindings(rebinding.bindings().clone()).unwrap();
    mapper.enable(&EnabledSets {
        screens: vec![],
        state: vec![on_foot],
    });
    let mut presses = |scancode, c| {
        mapper.handle(&key(scancode, c, true));
        mapper.handle(&key(scancode, c, false));
        mapper.route();
        mapper.tick().button(jump).presses
    };
    assert_eq!(presses(Scancode::J, 'j'), 1, "J jumps");
    assert_eq!(presses(Scancode::SPACE, ' '), 0, "Space no longer jumps");
    assert_eq!(std::fs::read(BINDINGS_CONTENT).unwrap(), before);
}

// req: ENG-PLAT-054
#[test]
fn an_override_of_a_removed_action_and_one_a_later_default_conflicts_with_load_with_two_warnings() {
    let dir = Dir::new("resolve");
    let file = dir.0.join(SETTINGS_FILE);
    // The player bound `dash`, since removed, to F, and crouch to Space, which the default
    // bindings content now binds to jump in the same set.
    std::fs::write(
        &file,
        r#"
[[bindings.override]]
set = "on_foot"
action = "dash"
device = "keyboard_mouse"
slot = "primary"
binding = { key = "F", match = "position" }

[[bindings.override]]
set = "on_foot"
action = "crouch"
device = "keyboard_mouse"
slot = "primary"
binding = { key = "Space", match = "position" }
"#,
    )
    .unwrap();
    let log = run_game(&dir.0);
    let warnings: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("binding override"))
        .collect();
    assert_eq!(warnings.len(), 2, "{log}");
    assert!(
        warnings[0].contains("`on_foot.dash` dropped: no such action"),
        "{log}"
    );
    assert!(
        warnings[1].contains(
            "`on_foot.crouch` kept; the conflicting default binding of `on_foot.jump` is unbound"
        ),
        "{log}"
    );
    // The dropped override is gone from the file; the kept one stays.
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains("dash"), "{text}");
    assert!(text.contains("crouch"), "{text}");

    // In the game, Space crouches, and jump is unbound on the keyboard.
    let game = testgame::game();
    let registry = game.registry.clone();
    let mut player = PlayerSettings::new(game.settings, file);
    player.load();
    let mut rebinding = Rebinding::new(
        registry.clone(),
        content_bindings(&registry),
        game.rebindable.clone(),
    );
    rebinding.set_overrides(player.overrides());
    let on_foot = registry.set("on_foot").unwrap();
    let (jump, crouch) = (
        registry.action(on_foot, "jump").unwrap(),
        registry.action(on_foot, "crouch").unwrap(),
    );
    let keyboard = |a| {
        rebinding
            .bindings()
            .of(a)
            .get(DeviceType::KeyboardMouse, Slot::Primary)
            .copied()
    };
    assert_eq!(keyboard(jump), None);
    assert_eq!(
        keyboard(crouch).map(|b| b.source),
        Some(mudwright_platform::Source::Input(
            mudwright_platform::Input::Key(mudwright_platform::KeyMatch::Position(Scancode::SPACE))
        ))
    );
}
