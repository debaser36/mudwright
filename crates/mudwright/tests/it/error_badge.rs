//! A development build's error badge (ENG-DIAG-018): a hot reload of a file with 20 invalid
//! entries raises the badge's error count by 20, through the installed log sink, and puts
//! nothing else on screen. It installs the process's logger, which nextest's process per test allows.
#![cfg(feature = "devtools")]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mudwright::mudwright_devtools::egui::{self, Pos2, RawInput, Rect, vec2};
use mudwright::{DevContent, DevTools};
use mudwright_content::{ContentKind, Field, FieldType, KindRegistry, LogicRegistry, Schema};
use mudwright_core::{LogConfig, LogSink, WorkerPool, logging};
use mudwright_platform::ActionRegistry;

/// A fresh folder, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "mudwright-error-badge-{name}-{}",
            std::process::id()
        ));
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

fn item_kinds() -> Arc<KindRegistry> {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(ContentKind {
        name: "item".to_owned(),
        schema: Schema::new(vec![Field::optional("value", FieldType::Int)]),
        cook_version: 1,
        check: None,
    });
    Arc::new(kinds)
}

/// `n` item entries, each valid or each with a value of the wrong type.
fn items(n: usize, valid: bool) -> String {
    let value = if valid { "1" } else { "\"not a number\"" };
    (0..n)
        .map(|i| format!("[[item]]\nid = \"item_{i}\"\nvalue = {value}\n\n"))
        .collect()
}

/// One frame of the development tools' egui with the badge; returns its output.
fn frame(ctx: &egui::Context, tools: &mut DevTools, sink: &LogSink) -> egui::FullOutput {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0))),
        ..RawInput::default()
    };
    ctx.run_pass(input, |ctx| tools.badge_ui(ctx, sink))
}

/// The texts a frame drew, and whether every shape lies inside `rect`.
fn drawn(output: &egui::FullOutput, rect: Rect) -> (Vec<String>, bool) {
    let texts = output
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect();
    let inside = output.shapes.iter().all(|c| {
        rect.expand(1.0)
            .contains_rect(c.shape.visual_bounding_rect())
    });
    (texts, inside)
}

/// The badge's text and whether it alone is on screen, after two frames, since egui lays out
/// a new area in its second.
fn badge_alone(ctx: &egui::Context, tools: &mut DevTools, sink: &LogSink) -> (String, bool) {
    frame(ctx, tools, sink).drop_without_applying_deltas();
    let out = frame(ctx, tools, sink);
    let (texts, inside) = drawn(&out, tools.badge.rect().unwrap());
    assert_eq!(texts.len(), 1, "{texts:?}");
    (texts[0].clone(), inside && !tools.badge.is_open())
}

// req: ENG-DIAG-018
#[test]
fn hot_reloading_a_file_with_20_invalid_entries_raises_the_error_count_by_20() {
    let logs = Dir::new("logs");
    let sink = LogSink::start(LogConfig {
        dir: logs.0.clone(),
        cook: false,
        filter: None,
        stderr: None,
        home: None,
    });
    logging::install(sink.clone());
    let root = Dir::new("content");
    std::fs::write(root.0.join("items.toml"), items(20, true)).unwrap();
    let (mut content, errors) =
        DevContent::boot(&root.0, item_kinds(), Arc::new(LogicRegistry::new()));
    assert!(errors.is_empty(), "{errors:?}");
    let mut tools = DevTools::register(&mut ActionRegistry::new());
    let ctx = mudwright::mudwright_devtools::devtools_context();
    let before = sink.counts();
    let (text, alone) = badge_alone(&ctx, &mut tools, &sink);
    assert_eq!(text, mudwright::mudwright_devtools::badge_text(before));
    assert!(alone);

    // The edit, while running: frames poll every 10 ms of simulated time.
    std::fs::write(root.0.join("items.toml"), items(20, false)).unwrap();
    let mut pool: WorkerPool<()> = WorkerPool::new();
    let start = Instant::now();
    let mut now = start;
    let report = loop {
        content.poll(now, &mut pool);
        if pool.pending() > 0 {
            pool.wait_for_results(1);
        }
        pool.apply_results(&mut (), || true);
        if let Some(report) = content.take_applied() {
            break report;
        }
        now += Duration::from_millis(10);
        assert!(now - start < Duration::from_secs(5), "no reload");
    };
    pool.shutdown();
    assert_eq!(report.errors.len(), 20, "{report:?}");

    let after = sink.counts();
    assert_eq!(after.errors, before.errors + 20);
    let (text, alone) = badge_alone(&ctx, &mut tools, &sink);
    assert_eq!(text, mudwright::mudwright_devtools::badge_text(after));
    assert!(
        text.starts_with(&format!("{} errors", before.errors + 20)),
        "{text}"
    );
    assert!(alone, "the burst opens nothing beside the badge");
    sink.flush();
}
