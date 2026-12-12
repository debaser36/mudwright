//! Widget IDs, focus, navigation, and scale, through the toolkit's frame.

use log::Level;
use mudwright_core::math::Vec2;
use mudwright_platform::{MouseButton, PointerEvent};

use crate::testing::{capture_log, frame, take_logged};
use crate::{Decl, Dir, FocusGroup, Key, Response, Screen, Ui, Viewport, WidgetId};

const UP: Vec2 = Vec2::Y;
const DOWN: Vec2 = Vec2::NEG_Y;
const LEFT: Vec2 = Vec2::NEG_X;
const RIGHT: Vec2 = Vec2::X;

fn in_viewport(ui: &mut Ui, viewport: Viewport, screen: &str, body: impl FnOnce(&mut Screen<'_>)) {
    ui.begin_frame(viewport);
    ui.declare(screen, body);
    ui.end_frame();
}

fn click(ui: &mut Ui, screen: &str, id: WidgetId) {
    let position = ui.rect_px(screen, id).unwrap().center();
    for down in [true, false] {
        let button = MouseButton::Left;
        ui.pointer(
            screen,
            &PointerEvent::Button {
                button,
                down,
                position,
            },
        );
    }
}

/// A 3 × 3 grid of 100 × 50 buttons, 10 apart, that focuses the center when it opens.
fn grid(ui: &mut Ui, right_of_center: Option<WidgetId>) -> [[WidgetId; 3]; 3] {
    let mut ids = [[WidgetId::root(""); 3]; 3];
    frame(ui, "grid", |s| {
        s.panel(Decl::new().gap(10.0), |s| {
            for (r, row) in ids.iter_mut().enumerate() {
                s.panel(Decl::new().row().gap(10.0), |s| {
                    for (c, id) in row.iter_mut().enumerate() {
                        let mut d = Decl::new().size(100.0, 50.0);
                        if (r, c) == (1, 1) {
                            d = d.default_focus();
                            if let Some(n) = right_of_center {
                                d = d.neighbor(Dir::Right, n);
                            }
                        }
                        *id = s.button(d).id;
                    }
                });
            }
        });
    });
    ids
}

// req: ENG-UI-007
#[test]
fn navigate_focuses_the_adjacent_button_or_the_explicit_neighbor() {
    let mut ui = Ui::new();
    let ids = grid(&mut ui, None);
    assert_eq!(ui.focused("grid"), Some(ids[1][1]));
    for (dir, back, (r, c)) in [
        (UP, DOWN, (0, 1)),
        (DOWN, UP, (2, 1)),
        (LEFT, RIGHT, (1, 0)),
        (RIGHT, LEFT, (1, 2)),
    ] {
        ui.navigate("grid", dir);
        assert_eq!(ui.focused("grid"), Some(ids[r][c]), "{dir}");
        ui.navigate("grid", back);
        assert_eq!(ui.focused("grid"), Some(ids[1][1]));
    }

    // Right of the center leads to the top-left button.
    let ids = grid(&mut ui, Some(ids[0][0]));
    ui.navigate("grid", RIGHT);
    assert_eq!(ui.focused("grid"), Some(ids[0][0]));
}

// req: ENG-UI-045
#[test]
fn the_candidate_with_the_lowest_score_takes_focus_and_a_diagonal_acts_as_its_dominant_axis() {
    for input in [RIGHT, Vec2::new(0.9, 0.4)] {
        let mut ui = Ui::new();
        let mut ids = Vec::new();
        frame(&mut ui, "s", |s| {
            let d = Decl::new().size(40.0, 40.0);
            ids.push(s.button(d.clone().at(0.0, 100.0).default_focus()).id);
            // 100 right and 60 up: 100 + 2 × 60 = 220.
            ids.push(s.button(d.clone().at(140.0, 40.0)).id);
            // 160 right, in line: 160.
            ids.push(s.button(d.at(200.0, 100.0)).id);
        });
        assert_eq!(ui.rect("s", ids[1]).unwrap().min, Vec2::new(140.0, 40.0));
        assert_eq!(ui.focused("s"), Some(ids[0]));
        ui.navigate("s", input);
        assert_eq!(ui.focused("s"), Some(ids[2]));
    }
    assert_eq!(Dir::of(Vec2::new(0.9, 0.4)), Some(Dir::Right));
    assert_eq!(Dir::of(Vec2::new(-0.4, -0.9)), Some(Dir::Down));
    assert_eq!(Dir::of(Vec2::ZERO), None);
}

fn row(ui: &mut Ui, wrap: bool) -> Vec<WidgetId> {
    let mut ids = Vec::new();
    let group = FocusGroup {
        wrap,
        remember: false,
    };
    frame(ui, "row", |s| {
        s.panel(Decl::new().row().gap(10.0).focus_group(group), |s| {
            for _ in 0..5 {
                ids.push(s.button(Decl::new().size(100.0, 50.0)).id);
            }
        });
    });
    ids
}

// req: ENG-UI-008
#[test]
fn a_wrapping_group_moves_focus_from_its_last_child_to_its_first() {
    let mut ui = Ui::new();
    let ids = row(&mut ui, true);
    assert!(ui.set_focus("row", ids[4]));
    ui.navigate("row", RIGHT);
    assert_eq!(ui.focused("row"), Some(ids[0]));
    ui.navigate("row", LEFT);
    assert_eq!(ui.focused("row"), Some(ids[4]));

    let mut ui = Ui::new();
    let ids = row(&mut ui, false);
    assert!(ui.set_focus("row", ids[4]));
    ui.navigate("row", RIGHT);
    assert_eq!(ui.focused("row"), Some(ids[4]));
}

fn menu(ui: &mut Ui, buttons: usize) -> Vec<Response> {
    let mut out = Vec::new();
    in_viewport(ui, Viewport::new(2560, 1440), "menu", |s| {
        s.panel(Decl::new().padding(40.0).gap(10.0), |s| {
            for _ in 0..buttons {
                out.push(s.button(Decl::new().size(300.0, 60.0)));
            }
        });
    });
    out
}

fn focus_flags(responses: &[Response]) -> Vec<bool> {
    responses.iter().map(|r| r.focused).collect()
}

// req: ENG-UI-009
#[test]
fn hovering_then_pressing_down_moves_the_one_focus_and_hides_the_cursor() {
    let mut ui = Ui::new();
    let shown = menu(&mut ui, 3);
    let second = ui.rect_px("menu", shown[1].id).unwrap().center();
    ui.pointer("menu", &PointerEvent::Moved(second));
    assert!(ui.cursor_visible());
    assert_eq!(focus_flags(&menu(&mut ui, 3)), [false, true, false]);

    ui.navigate("menu", DOWN);
    let next = menu(&mut ui, 3);
    assert!(!ui.cursor_visible());
    assert_eq!(focus_flags(&next), [false, false, true]);
}

// req: ENG-UI-009
#[test]
fn focus_moves_to_the_nearest_widget_when_the_focused_one_disappears() {
    let mut ui = Ui::new();
    let shown = menu(&mut ui, 3);
    assert_eq!(ui.focused("menu"), Some(shown[0].id));
    assert!(ui.set_focus("menu", shown[2].id));
    menu(&mut ui, 2);
    assert_eq!(ui.focused("menu"), Some(shown[1].id));
    menu(&mut ui, 0);
    assert_eq!(ui.focused("menu"), None);
    menu(&mut ui, 1);
    assert_eq!(ui.focused("menu"), Some(shown[0].id));
}

// req: ENG-UI-010
#[test]
fn an_opened_screen_focuses_its_default_at_the_end_of_its_first_declaration() {
    let pause = |ui: &mut Ui| {
        let mut out = Vec::new();
        frame(ui, "pause", |s| {
            for (name, default) in [("title", false), ("resume", true), ("quit", false)] {
                let mut d = Decl::new().key(Key::Name(name)).size(300.0, 60.0);
                if default {
                    d = d.default_focus();
                }
                out.push(s.button(d));
            }
        });
        out
    };
    let mut ui = Ui::new();
    let first = pause(&mut ui);
    // The frame's draw reads the focus that the end of its declaration settled.
    assert_eq!(ui.focused("pause"), Some(first[1].id));
    assert!(ui.set_focus("pause", first[2].id));
    assert!(pause(&mut ui)[2].focused);

    // Closed for a frame, then opened again: the default once more.
    frame(&mut ui, "other", |_| {});
    assert_eq!(ui.focused("pause"), None);
    pause(&mut ui);
    assert_eq!(ui.focused("pause"), Some(first[1].id));
}

// req: ENG-UI-023
#[test]
fn a_disabled_button_takes_focus_but_is_never_activated() {
    let declare = |ui: &mut Ui| {
        let mut out = Vec::new();
        frame(ui, "s", |s| {
            out.push(s.button(Decl::new().size(300.0, 60.0)));
            out.push(s.button(Decl::new().size(300.0, 60.0).disabled(true)));
        });
        out
    };
    let mut ui = Ui::new();
    ui.set_theme(crate::theme_tests::sounding());
    let shown = declare(&mut ui);
    ui.navigate("s", DOWN);
    assert_eq!(ui.take_sounds(), ["focus"]);
    assert_eq!(focus_flags(&declare(&mut ui)), [false, true]);

    // No activation, so no UI command and no activation sound.
    ui.confirm("s");
    assert!(ui.take_sounds().is_empty());
    assert!(!declare(&mut ui)[1].activated);
    click(&mut ui, "s", shown[1].id);
    assert!(ui.take_sounds().is_empty());
    let after = declare(&mut ui);
    assert!(!after[1].activated);
    assert!(after[1].focused);

    // The enabled one activates both ways, with its sound.
    ui.navigate("s", UP);
    ui.confirm("s");
    assert_eq!(ui.take_sounds(), ["focus", "activate"]);
    assert!(declare(&mut ui)[0].activated);
    click(&mut ui, "s", shown[0].id);
    assert_eq!(ui.take_sounds(), ["activate"]);
    assert!(declare(&mut ui)[0].activated);
    assert!(!declare(&mut ui)[0].activated);
}

// req: ENG-UI-005
#[test]
fn a_row_keyed_by_its_data_keeps_focus_when_an_item_is_added_above_it() {
    let list = |ui: &mut Ui, items: &[u64]| {
        let mut out = Vec::new();
        frame(ui, "list", |s| {
            s.panel(Decl::new().gap(4.0), |s| {
                for &item in items {
                    out.push(s.button(Decl::new().key(Key::Data(item)).size(400.0, 40.0)));
                }
            });
        });
        out
    };
    let mut ui = Ui::new();
    let mut items: Vec<u64> = (10..20).map(|i| i * 10).collect();
    list(&mut ui, &items);
    for _ in 0..4 {
        ui.navigate("list", DOWN);
    }
    let before = list(&mut ui, &items);
    assert_eq!(focus_flags(&before).iter().position(|&f| f), Some(4));

    items.push(105);
    items.sort_unstable();
    let after = list(&mut ui, &items);
    assert_eq!(focus_flags(&after).iter().filter(|&&f| f).count(), 1);
    assert!(after[5].focused);
    assert_eq!(after[5].id, before[4].id);
}

// req: ENG-UI-006
#[test]
fn two_widgets_with_one_id_log_an_error_each_frame_and_the_first_keeps_its_focus() {
    capture_log();
    let declare = |ui: &mut Ui| {
        let mut out = Vec::new();
        frame(ui, "dup", |s| {
            s.panel(Decl::new().key(Key::Name("buttons")).gap(10.0), |s| {
                for _ in 0..2 {
                    out.push(s.button(Decl::new().key(Key::Name("ok")).size(300.0, 60.0)));
                }
            });
        });
        out
    };
    let mut ui = Ui::new();
    for frame in 0..3 {
        let both = declare(&mut ui);
        assert_eq!(both[0].id, both[1].id);
        // Nothing holds focus before the first navigation; after it, the first button does.
        let want = if frame == 0 {
            [false, false]
        } else {
            [true, false]
        };
        assert_eq!(focus_flags(&both), want);
        let logged = take_logged();
        if cfg!(debug_assertions) {
            assert_eq!(logged.len(), 1, "{logged:?}");
            assert_eq!(logged[0].0, Level::Error);
            assert!(logged[0].1.contains("screen `dup`"), "{}", logged[0].1);
            assert!(logged[0].1.contains("`buttons/ok`"), "{}", logged[0].1);
        } else {
            // A release build skips the check.
            assert!(logged.is_empty(), "{logged:?}");
        }
        // The second takes no input: navigating toward it leaves focus on the first.
        ui.navigate("dup", DOWN);
    }
}

// req: ENG-UI-015
#[test]
fn a_panel_100_units_high_measures_the_window_height_over_1080_times_the_setting() {
    // The viewport is the window's size in physical pixels: a 1920 × 1080 pixel window on a
    // display with a scale factor of 1.5 is the same viewport as at 1.0.
    for (viewport, px) in [
        (Viewport::new(1920, 1080), 100.0),
        (Viewport::new(3840, 2160), 200.0),
        (Viewport::new(1920, 1080).with_scale_setting(1.5), 150.0),
    ] {
        let mut ui = Ui::new();
        let mut panel = None;
        in_viewport(&mut ui, viewport, "s", |s| {
            panel = Some(s.panel(Decl::new().size(300.0, 100.0), |_| {}));
        });
        let r = ui.rect_px("s", panel.unwrap()).unwrap();
        assert!((r.size().y - px).abs() < 1e-3, "{viewport:?}: {r:?}");
        assert!((r.size().x - px * 3.0).abs() < 1e-3);
    }
}

#[test]
fn a_remembering_group_returns_focus_to_its_last_widget() {
    let declare = |ui: &mut Ui| {
        let (mut tabs, mut below) = (Vec::new(), None);
        let group = FocusGroup {
            wrap: false,
            remember: true,
        };
        frame(ui, "tabs", |s| {
            s.panel(Decl::new().row().gap(10.0).focus_group(group), |s| {
                for _ in 0..3 {
                    tabs.push(s.button(Decl::new().size(100.0, 40.0)).id);
                }
            });
            below = Some(s.button(Decl::new().size(100.0, 40.0)).id);
        });
        (tabs, below.unwrap())
    };
    let mut ui = Ui::new();
    let (tabs, below) = declare(&mut ui);
    assert!(ui.set_focus("tabs", tabs[2]));
    ui.navigate("tabs", DOWN);
    assert_eq!(ui.focused("tabs"), Some(below));
    ui.navigate("tabs", UP);
    assert_eq!(ui.focused("tabs"), Some(tabs[2]));
}
