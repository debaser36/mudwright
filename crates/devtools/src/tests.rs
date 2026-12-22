//! Debug views switched from the console and from the diagnostics view's list.

use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};

use super::*;

fn registered() -> DebugViews {
    let mut views = DebugViews::new();
    views.register("physics.colliders", "collider shapes");
    views.register("physics.navmesh", "the navigation mesh");
    views.register("world.areas", "area bounds");
    views
}

/// Clicks through egui at `pos` and returns where the list drew each view's switch.
struct Panel {
    ctx: egui::Context,
    list: ViewList,
}

impl Panel {
    fn new() -> Self {
        Self {
            ctx: devtools_context(),
            list: ViewList::new(),
        }
    }

    fn frame(&mut self, views: &mut DebugViews, events: Vec<Event>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            events,
            ..RawInput::default()
        };
        let list = &mut self.list;
        self.ctx
            .run_ui(input, |ui| list.ui(ui, views))
            .drop_without_applying_deltas();
    }

    fn click(&mut self, views: &mut DebugViews, name: &str) {
        let pos = self
            .list
            .rect_of(name)
            .expect("the switch is drawn")
            .center();
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(views, vec![Event::PointerMoved(pos), button(true)]);
        self.frame(views, vec![button(false)]);
    }
}

// req: ENG-DIAG-017
#[test]
fn every_view_switches_on_and_off_from_the_console() {
    let mut views = registered();
    let mut console = Console::new();
    let names: Vec<String> = views.list().map(|(n, _, _)| n.to_owned()).collect();
    for name in &names {
        assert_eq!(
            console.run(&format!("view {name} on"), None, &mut views),
            [format!("{name} is on")]
        );
        assert!(views.is_on(name));
        let on: Vec<&str> = views.list().filter(|v| v.2).map(|v| v.0).collect();
        assert_eq!(on, [name.as_str()]);
        console.run(&format!("view {name} off"), None, &mut views);
        assert!(!views.is_on(name));
    }
    let listed = console.run("views", None, &mut views);
    assert_eq!(listed[1], "physics.navmesh [off]: the navigation mesh");
}

// req: ENG-DIAG-017
#[test]
fn every_view_switches_on_and_off_from_the_diagnostics_views_list() {
    let mut views = registered();
    let mut panel = Panel::new();
    panel.frame(&mut views, Vec::new());
    let names: Vec<String> = views.list().map(|(n, _, _)| n.to_owned()).collect();
    for name in &names {
        panel.click(&mut views, name);
        assert!(views.is_on(name), "{name} switched on");
        assert_eq!(views.list().filter(|v| v.2).count(), 1);
        panel.click(&mut views, name);
        assert!(!views.is_on(name), "{name} switched off");
    }
}

#[test]
fn the_views_that_are_on_are_kept_across_runs() {
    let dir = std::env::temp_dir().join(format!("mw-debug-views-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut views = registered();
    views.set("world.areas", true).unwrap();
    views.set("physics.navmesh", true).unwrap();
    views.store(&dir).unwrap();

    let mut next = DebugViews::new();
    next.register("world.areas", "area bounds");
    next.register("physics.colliders", "collider shapes");
    next.restore(&dir);
    let on: Vec<&str> = next.list().filter(|v| v.2).map(|v| v.0).collect();
    // `physics.navmesh` is no longer registered, so it is skipped.
    assert_eq!(on, ["world.areas"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
// Rust writes source paths with the build machine's separators.
#[cfg_attr(
    not(windows),
    should_panic(expected = "is registered twice: at crates/devtools/src/tests.rs:")
)]
#[cfg_attr(
    windows,
    should_panic(expected = "is registered twice: at crates\\devtools\\src\\tests.rs:")
)]
fn a_duplicate_view_panics_naming_both_registrations() {
    let mut views = registered();
    views.register("world.areas", "again");
}

#[test]
#[should_panic(expected = "isn't a dotted name")]
fn a_view_name_is_dotted() {
    DebugViews::new().register("navmesh", "no crate prefix");
}

/// One frame of the badge alone; returns its output.
fn badge_frame(
    ctx: &egui::Context,
    badge: &mut ErrorBadge,
    counts: mudwright_core::LogCounts,
    events: Vec<Event>,
) -> egui::FullOutput {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
        events,
        ..RawInput::default()
    };
    ctx.run_pass(input, |ctx| {
        badge.ui(ctx, counts, || {
            vec!["     1.000 ERROR main mudwright_content: entry 0 is invalid\n".to_owned()]
        });
    })
}

/// The texts a frame drew.
fn drawn_texts(output: &egui::FullOutput) -> Vec<String> {
    output
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect()
}

// req: ENG-DIAG-018
#[test]
fn the_badge_shows_the_counts_in_a_corner_and_a_click_opens_the_log_panel() {
    use mudwright_core::LogCounts;
    let ctx = devtools_context();
    let mut badge = ErrorBadge::new();
    let counts = LogCounts {
        errors: 20,
        warnings: 3,
    };
    // egui lays out a new area in its second frame.
    badge_frame(&ctx, &mut badge, counts, vec![]).drop_without_applying_deltas();
    let out = badge_frame(&ctx, &mut badge, counts, vec![]);
    assert_eq!(drawn_texts(&out), vec![badge_text(counts)]);
    assert_eq!(badge_text(counts), "20 errors, 3 warnings");
    let rect = badge.rect().unwrap();
    assert!(rect.right() > 780.0 && rect.top() < 20.0, "{rect:?}");
    assert!(!badge.is_open());

    let pos = rect.center();
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    badge_frame(
        &ctx,
        &mut badge,
        counts,
        vec![Event::PointerMoved(pos), button(true)],
    )
    .drop_without_applying_deltas();
    badge_frame(&ctx, &mut badge, counts, vec![button(false)]).drop_without_applying_deltas();
    assert!(badge.is_open());
    let out = badge_frame(&ctx, &mut badge, counts, vec![]);
    let texts = drawn_texts(&out);
    assert!(
        texts.iter().any(|t| t.contains("entry 0 is invalid")),
        "the panel shows the log: {texts:?}"
    );
}
