//! Lists that declare only the rows in view, and layout that reuses the last frame's where
//! a tree keeps its shape.

use mudwright_core::math::Vec2;
use mudwright_platform::PointerEvent;

use crate::testing::frame;
use crate::{Decl, Key, Length, Ui, Viewport, WidgetId};

const DOWN: Vec2 = Vec2::NEG_Y;
const UP: Vec2 = Vec2::Y;
const ROWS: usize = 100;

fn list_id() -> WidgetId {
    WidgetId::root("l")
        .child(Key::Index(0))
        .child(Key::Name("list"))
}

fn row(i: usize) -> WidgetId {
    list_id().child(Key::Data(i as u64))
}

/// A list of 100 buttons 40 units tall, 10 of them in view, and a button beside it.
fn list_frame(ui: &mut Ui) -> Vec<usize> {
    let mut declared = Vec::new();
    frame(ui, "l", |s| {
        s.panel(Decl::new().size(400.0, 900.0), |s| {
            let decl = Decl::new()
                .key(Key::Name("list"))
                .height(Length::Units(400.0));
            s.list(decl, ROWS, 40.0, |s, i| {
                declared.push(i);
                let decl = Decl::new().key(Key::Data(i as u64)).size(200.0, 40.0);
                s.button(decl);
            });
            let below = Decl::new().key(Key::Name("below")).size(100.0, 40.0);
            s.button(below.at(250.0, 600.0));
        });
    });
    declared
}

fn focused_row(ui: &Ui) -> Option<usize> {
    (0..ROWS).find(|&i| ui.focused("l") == Some(row(i)))
}

#[test]
fn a_list_declares_the_rows_in_view_and_the_one_past_its_edge_and_clips_it() {
    let mut ui = Ui::new();
    let declared = list_frame(&mut ui);
    assert_eq!(declared, (0..11).collect::<Vec<_>>());
    let list = ui.rect("l", list_id()).unwrap();
    assert_eq!(list.size().y, 400.0);
    // Row 10 lies below the list's box and draws nothing.
    let past = ui.rect("l", row(10)).unwrap();
    assert_eq!(past.min.y, list.max.y);
    let quads = &ui.draw_list().quads;
    assert!(
        quads
            .iter()
            .filter(|q| q.rect.min.x < 200.0)
            .all(|q| q.rect.max.y <= list.max.y),
        "nothing of the list is drawn below it"
    );
}

#[test]
fn navigating_past_the_last_row_in_view_scrolls_the_list_and_back_up_scrolls_back() {
    let mut ui = Ui::new();
    list_frame(&mut ui);
    list_frame(&mut ui);
    assert_eq!(focused_row(&ui), Some(0));
    for _ in 0..30 {
        ui.navigate("l", DOWN);
        list_frame(&mut ui);
    }
    assert_eq!(focused_row(&ui), Some(30));
    let declared = list_frame(&mut ui);
    // Row 30 is the last in view: rows 21 to 30 show, with one row past each edge.
    assert_eq!(declared, (20..32).collect::<Vec<_>>());
    let list = ui.rect("l", list_id()).unwrap();
    let focused = ui.rect("l", row(30)).unwrap();
    assert!(list.min.y <= focused.min.y && focused.max.y <= list.max.y + 1e-3);
    for _ in 0..25 {
        ui.navigate("l", UP);
        list_frame(&mut ui);
    }
    assert_eq!(focused_row(&ui), Some(5));
    let declared = list_frame(&mut ui);
    assert_eq!(declared, (4..16).collect::<Vec<_>>());
    let focused = ui.rect("l", row(5)).unwrap();
    assert!(
        (focused.min.y - list.min.y).abs() < 1e-3,
        "row 5 is at the top"
    );
}

#[test]
fn the_pointer_hits_no_row_outside_the_list() {
    let mut ui = Ui::new();
    list_frame(&mut ui);
    list_frame(&mut ui);
    let past = ui.rect_px("l", row(10)).unwrap();
    ui.pointer("l", &PointerEvent::Moved(past.center()));
    assert_eq!(focused_row(&ui), Some(0), "row 10 lies outside the list");
    let inside = ui.rect_px("l", row(3)).unwrap();
    ui.pointer("l", &PointerEvent::Moved(inside.center()));
    assert_eq!(focused_row(&ui), Some(3));
}

/// A label of `text` beside a button, in a row.
fn label_frame(ui: &mut Ui, text: &str, gap: f32, viewport: Viewport) -> f32 {
    ui.begin_frame(viewport);
    ui.declare("t", |s| {
        s.panel(Decl::new().row().gap(gap), |s| {
            s.label(Decl::new(), text);
            s.button(Decl::new().key(Key::Name("b")).size(50.0, 40.0));
        });
    });
    ui.end_frame();
    let b = WidgetId::root("t")
        .child(Key::Index(0))
        .child(Key::Name("b"));
    ui.rect("t", b).unwrap().min.x
}

#[test]
fn a_changed_text_gap_or_scale_lays_the_tree_out_again() {
    let mut ui = Ui::new();
    let full = Viewport::new(1920, 1080);
    let short = label_frame(&mut ui, "ab", 0.0, full);
    assert_eq!(label_frame(&mut ui, "ab", 0.0, full), short);
    let long = label_frame(&mut ui, "a much longer text", 0.0, full);
    assert!(long > short + 50.0, "{long} after {short}");
    let gapped = label_frame(&mut ui, "a much longer text", 20.0, full);
    assert!((gapped - long - 20.0).abs() < 1e-3);
    // At half the scale, text measures the same in UI units.
    let half = label_frame(&mut ui, "a much longer text", 20.0, Viewport::new(960, 540));
    assert!(
        (half - gapped).abs() < 2.0,
        "{half} at half scale, {gapped} at full"
    );
    assert_eq!(label_frame(&mut ui, "ab", 0.0, full), short);
}
