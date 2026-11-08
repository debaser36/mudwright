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

fn item_kinds() -> Arc<KindRegistry> {
    use mudwright_content::{ContentKind, Field, FieldType, Schema};
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(ContentKind {
        name: "item".to_owned(),
        schema: Schema::new(vec![Field::optional("value", FieldType::Int)]),
        cook_version: 1,
        check: None,
    });
    Arc::new(kinds)
}

/// Runs frames 10 ms apart in simulated time until a batch applies, returning it and the
/// simulated time it took.
fn frames_until_applied(
    content: &mut DevContent,
    pool: &mut WorkerPool<()>,
    now: &mut Instant,
) -> ReloadReport {
    for _ in 0..300 {
        content.poll(*now, pool);
        if pool.pending() > 0 {
            pool.wait_for_results(1);
        }
        pool.apply_results(&mut (), || true);
        if let Some(report) = content.take_applied() {
            return report;
        }
        *now += Duration::from_millis(10);
    }
    panic!("no batch applied");
}

// req: ENG-DATA-030
#[test]
fn an_entry_moved_between_two_files_written_40_ms_apart_is_one_change() {
    let root = Dir::new();
    let gem = "[[item]]\nid = \"gem\"\nvalue = 7\n";
    std::fs::write(root.0.join("a.toml"), gem).unwrap();
    std::fs::write(root.0.join("b.toml"), "[[item]]\nid = \"rock\"\n").unwrap();
    let (mut content, errors) =
        DevContent::boot(&root.0, item_kinds(), Arc::new(LogicRegistry::new()));
    assert!(errors.is_empty());
    let mut pool: WorkerPool<()> = WorkerPool::new();
    let mut now = Instant::now();
    content.poll(now, &mut pool);
    // The paste into b.toml, then 40 ms later the removal from a.toml.
    std::fs::write(
        root.0.join("b.toml"),
        format!("[[item]]\nid = \"rock\"\n\n{gem}"),
    )
    .unwrap();
    now += POLL_INTERVAL;
    content.poll(now, &mut pool);
    std::fs::write(root.0.join("a.toml"), "").unwrap();
    now += Duration::from_millis(40);
    let report = frames_until_applied(&mut content, &mut pool, &mut now);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert!(report.removed.is_empty(), "no absence");
    let gem = content.store().unwrap().get("item", "gem").unwrap();
    assert_eq!(gem.entry.file, "b.toml");
    pool.shutdown();
}

// req: ENG-DATA-030
#[test]
fn writes_every_50_ms_give_batches_that_never_split_a_write() {
    let root = Dir::new();
    let write = |i: u32| {
        std::fs::write(
            root.0.join("pair.toml"),
            // A comment as long as the value, so every write changes the file's size, which
            // the watcher sees where file times are coarse.
            format!(
                "#{}\n[[item]]\nid = \"left\"\nvalue = {i}\n\n[[item]]\nid = \"right\"\nvalue = {i}\n",
                "-".repeat(i as usize)
            ),
        )
        .unwrap();
    };
    write(0);
    let (mut content, _) = DevContent::boot(&root.0, item_kinds(), Arc::new(LogicRegistry::new()));
    let mut pool: WorkerPool<()> = WorkerPool::new();
    let start = Instant::now();
    let mut batches = 0;
    let value = |c: &DevContent, id: &str| {
        c.store()
            .and_then(|s| s.get("item", id))
            .and_then(|e| e.entry.fields.get("value").map(|v| v.kind.clone()))
    };
    // 2 s of frames 10 ms apart, with a write every 50 ms.
    for frame in 0..=200u32 {
        let now = start + Duration::from_millis(u64::from(frame) * 10);
        if frame % 5 == 0 {
            // A distinct length each time, so the watcher's size stamp changes.
            write(1000 + frame);
        }
        content.poll(now, &mut pool);
        if pool.pending() > 0 {
            pool.wait_for_results(1);
        }
        pool.apply_results(&mut (), || true);
        if content.take_applied().is_some() {
            batches += 1;
            assert_eq!(
                value(&content, "left"),
                value(&content, "right"),
                "frame {frame}"
            );
        }
    }
    // Batches close 500 ms after their first change while writes keep coming.
    assert!((3..=5).contains(&batches), "{batches} batches");
    pool.shutdown();
}
