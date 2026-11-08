use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use mudwright_content::bindings_kind;
use mudwright_platform::{DeviceEvent, EnabledSets, InputMapper, Keycode, Scancode, ValueType};

use super::*;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-dev-content-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn bindings_file(key: &str) -> String {
    format!(
        "[[bindings]]\nid = \"on_foot\"\n\n[bindings.actions.jump]\nkeyboard_mouse = [{{ key = \"{key}\", match = \"position\" }}]\n"
    )
}

fn press(mapper: &mut InputMapper, scancode: Scancode) {
    for down in [true, false] {
        mapper.handle(&DeviceEvent::Key {
            scancode,
            keycode: Keycode(0),
            down,
            repeat: false,
        });
    }
}

// req: ENG-PLAT-017
#[test]
fn changing_jump_from_space_to_j_in_the_bindings_file_makes_j_jump_within_2_s() {
    let mut registry = ActionRegistry::new();
    let on_foot = registry.add_set("on_foot");
    let jump = registry.add_action(on_foot, "jump", ValueType::Button, false);
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(bindings_kind(Arc::new(registry.clone())));
    let root = Dir::new();
    std::fs::write(root.0.join("bindings.toml"), bindings_file("Space")).unwrap();
    let (mut content, errors) =
        DevContent::boot(&root.0, Arc::new(kinds), Arc::new(LogicRegistry::new()));
    assert!(errors.is_empty(), "{errors:?}");
    let mut mapper = InputMapper::new(registry.clone());
    mapper
        .set_bindings(content_bindings(content.store().unwrap(), &registry).unwrap())
        .unwrap();
    mapper.enable(&EnabledSets {
        screens: vec![],
        state: vec![on_foot],
    });
    let jumps = |mapper: &mut InputMapper, key| {
        press(mapper, key);
        mapper.route();
        mapper.tick().button(jump).presses
    };
    assert_eq!(jumps(&mut mapper, Scancode::SPACE), 1);
    assert_eq!(jumps(&mut mapper, Scancode::J), 0);

    // The edit, while running: frames poll every 16 ms of simulated time.
    std::fs::write(root.0.join("bindings.toml"), bindings_file("J")).unwrap();
    let mut pool: WorkerPool<()> = WorkerPool::new();
    let start = Instant::now();
    let mut now = start;
    let applied = loop {
        content.poll(now, &mut pool);
        if pool.pending() > 0 {
            pool.wait_for_results(1);
        }
        pool.apply_results(&mut (), || true);
        if let Some(report) = content.take_applied() {
            break report;
        }
        now += Duration::from_millis(16);
        assert!(now - start < Duration::from_secs(2), "no reload within 2 s");
    };
    assert!(
        touches_bindings(&applied) && applied.errors.is_empty(),
        "{applied:?}"
    );
    mapper
        .set_bindings(content_bindings(content.store().unwrap(), &registry).unwrap())
        .unwrap();
    let elapsed = (now - start) + start.elapsed();
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    assert_eq!(jumps(&mut mapper, Scancode::J), 1, "J jumps");
    assert_eq!(
        jumps(&mut mapper, Scancode::SPACE),
        0,
        "Space no longer does"
    );
    pool.shutdown();
}
