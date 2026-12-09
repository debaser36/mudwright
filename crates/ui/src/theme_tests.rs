//! Themes through the toolkit's frame: looks drawn per state, styles by name, nine-slice
//! images, transitions, padding, and the built-in theme.

use mudwright_core::math::Vec2;

use crate::testing::{capture_log, frame, take_logged};
use crate::{
    Background, Border, Decl, DrawTexture, Easing, Look, Quad, Rect, Theme, ThemeImage, Transition,
    Ui, WidgetKind, WidgetState, WidgetStyle,
};

const GRAY: [u8; 4] = [50, 50, 50, 255];
const GOLD: [u8; 4] = [200, 150, 50, 255];
const RED: [u8; 4] = [180, 20, 20, 255];

/// A theme whose buttons are gray, gold when focused, and play `focus` and `activate` in
/// every state.
pub(crate) fn sounding() -> Theme {
    let mut theme = Theme::new(Theme::built_in(None).fallback_text);
    let look = |color| Look {
        background: Background::Color(color),
        focus_sound: Some("focus".to_owned()),
        activate_sound: Some("activate".to_owned()),
        ..Look::default()
    };
    theme.set_style(
        WidgetKind::Button,
        "default",
        WidgetStyle {
            looks: [look(GRAY), look(GOLD), look(GOLD), look(GRAY)],
        },
    );
    theme.set_style(
        WidgetKind::Button,
        "danger",
        WidgetStyle::uniform(look(RED)),
    );
    theme
}

/// The color of the quad that covers `rect` exactly.
fn fill(quads: &[Quad], rect: Rect) -> Option<[u8; 4]> {
    quads
        .iter()
        .find(|q| q.rect == rect && q.texture == DrawTexture::None)
        .map(|q| q.color)
}

#[test]
fn a_button_draws_the_look_of_its_state_and_named_style() {
    let mut ui = Ui::new();
    ui.set_theme(sounding());
    let mut ids = Vec::new();
    frame(&mut ui, "s", |s| {
        ids.push(s.button(Decl::new().size(200.0, 50.0)).id);
        ids.push(s.button(Decl::new().size(200.0, 50.0)).id);
        ids.push(s.button(Decl::new().size(200.0, 50.0).style("danger")).id);
        ids.push(s.button(Decl::new().size(200.0, 50.0).style("missing")).id);
    });
    let quads = &ui.draw_list().quads;
    let colors: Vec<_> = ids
        .iter()
        .map(|&id| fill(quads, ui.rect_px("s", id).unwrap()))
        .collect();
    // The first is focused when the screen opens; a missing style falls back to `default`.
    assert_eq!(colors, [Some(GOLD), Some(GRAY), Some(RED), Some(GRAY)]);
}

#[test]
fn a_changed_theme_shows_in_the_next_frame_and_keeps_focus() {
    let mut ui = Ui::new();
    let declare = |ui: &mut Ui| {
        let mut ids = Vec::new();
        frame(ui, "s", |s| {
            for _ in 0..3 {
                ids.push(s.button(Decl::new().size(200.0, 50.0)).id);
            }
        });
        ids
    };
    let ids = declare(&mut ui);
    ui.set_focus("s", ids[1]);
    ui.set_theme(sounding());
    declare(&mut ui);
    let rect = ui.rect_px("s", ids[1]).unwrap();
    assert_eq!(fill(&ui.draw_list().quads, rect), Some(GOLD));
    assert_eq!(ui.focused("s"), Some(ids[1]));
}

#[test]
fn a_nine_slice_background_keeps_its_corners_and_stretches_its_middle() {
    let mut theme = Theme::built_in(None);
    theme.images.push(ThemeImage {
        path: "ui/frame.png".to_owned(),
        size: [64, 32],
    });
    let look = Look {
        background: Background::Image {
            image: 0,
            insets: [16.0, 8.0, 16.0, 8.0],
        },
        ..Look::default()
    };
    theme.set_style(WidgetKind::Panel, "framed", WidgetStyle::uniform(look));
    let mut ui = Ui::new();
    ui.set_theme(theme);
    // At 2160 pixels high the scale is 2, so 16 units of inset are 32 pixels.
    ui.begin_frame(crate::Viewport::new(3840, 2160));
    ui.declare("s", |s| {
        s.panel(Decl::new().size(300.0, 100.0).style("framed"), |_| {});
    });
    ui.end_frame();
    let quads: Vec<&Quad> = ui
        .draw_list()
        .quads
        .iter()
        .filter(|q| q.texture == DrawTexture::Image(0))
        .collect();
    assert_eq!(quads.len(), 9);
    let top_left = quads[0];
    assert_eq!(top_left.rect.size(), Vec2::new(32.0, 16.0));
    assert_eq!(top_left.uv.max, Vec2::new(0.25, 0.25));
    let middle = quads[4];
    assert_eq!(middle.rect.size(), Vec2::new(600.0 - 64.0, 200.0 - 32.0));
    assert_eq!(middle.uv.min, Vec2::new(0.25, 0.25));
    assert_eq!(middle.uv.max, Vec2::new(0.75, 0.75));
}

#[test]
fn a_transition_blends_the_looks_over_real_frame_time() {
    let mut theme = sounding();
    theme.transitions.push(Transition {
        from: WidgetState::Normal,
        to: WidgetState::Focused,
        duration: 0.2,
        easing: Easing::Linear,
    });
    let mut ui = Ui::new();
    ui.set_theme(theme);
    ui.set_frame_time(0.1);
    let declare = |ui: &mut Ui| {
        let mut ids = Vec::new();
        frame(ui, "s", |s| {
            ids.push(s.button(Decl::new().size(200.0, 50.0)).id);
            ids.push(s.button(Decl::new().size(200.0, 50.0)).id);
        });
        ids
    };
    let ids = declare(&mut ui);
    let rect = ui.rect_px("s", ids[1]).unwrap();
    ui.set_focus("s", ids[1]);
    let mut seen = Vec::new();
    for _ in 0..3 {
        declare(&mut ui);
        seen.push(fill(&ui.draw_list().quads, rect).unwrap());
    }
    // Entered, half way after 0.1 s, then done.
    assert_eq!(seen, [GRAY, [125, 100, 50, 255], GOLD]);
}

#[test]
fn a_look_adds_its_padding_and_draws_its_border() {
    let mut theme = Theme::built_in(None);
    let look = Look {
        border: Some(Border {
            width: 3.0,
            color: RED,
        }),
        padding: 10.0,
        ..Look::default()
    };
    theme.set_style(WidgetKind::Panel, "padded", WidgetStyle::uniform(look));
    let mut ui = Ui::new();
    ui.set_theme(theme);
    let mut inner = None;
    frame(&mut ui, "s", |s| {
        s.panel(Decl::new().padding(5.0).style("padded"), |s| {
            inner = Some(s.button(Decl::new().size(100.0, 40.0)).id);
        });
    });
    let rect = ui.rect("s", inner.unwrap()).unwrap();
    assert_eq!(rect.min, Vec2::splat(15.0));
    let red = ui.draw_list().quads.iter().filter(|q| q.color == RED);
    assert_eq!(red.count(), 4);
}

#[test]
fn the_built_in_theme_styles_every_widget_kind_and_draws_latin_cyrillic_and_greek() {
    let theme = Theme::built_in(None);
    for kind in WidgetKind::ALL {
        assert!(
            *theme.style(kind, Some("default")) != WidgetStyle::default(),
            "{kind:?}"
        );
    }
    capture_log();
    let mut ui = Ui::new();
    assert!(ui.built_in_font().is_some());
    assert_eq!(ui.theme(), &Theme::built_in(ui.built_in_font()));
    frame(&mut ui, "s", |s| {
        s.label(Decl::new(), "Quest Задание Αποστολή");
    });
    let glyphs = ui
        .draw_list()
        .quads
        .iter()
        .filter(|q| matches!(q.texture, DrawTexture::GlyphPage(_)));
    // Every letter has a glyph, so no placeholder box and no warning.
    assert_eq!(glyphs.count(), 20);
    assert!(take_logged().is_empty());
}

#[test]
fn an_opacity_fades_a_widget_and_its_descendants_but_not_its_siblings() {
    let mut theme = Theme::new(Theme::built_in(None).fallback_text);
    let look = Look {
        background: Background::Color(GOLD),
        ..Look::default()
    };
    theme.set_style(WidgetKind::Panel, "default", WidgetStyle::uniform(look));
    let mut ui = Ui::new();
    ui.set_theme(theme);
    ui.set_frame_time(0.25);
    let mut seen = None;
    let mut ids = [None; 3];
    frame(&mut ui, "s", |s| {
        seen = Some(s.frame_time());
        let outer = Decl::new().size(400.0, 200.0).padding(50.0).opacity(0.5);
        ids[0] = Some(s.panel(outer, |s| {
            ids[1] = Some(s.panel(Decl::new().size(100.0, 100.0).opacity(0.5), |_| {}));
        }));
        ids[2] = Some(s.panel(Decl::new().size(100.0, 100.0), |_| {}));
    });
    assert_eq!(seen, Some(0.25));
    let quads = &ui.draw_list().quads;
    let color = |i: usize| fill(quads, ui.rect_px("s", ids[i].unwrap()).unwrap());
    // Premultiplied colors scale as a whole: the outer panel at half, the inner at a quarter.
    assert_eq!(color(0), Some([100, 75, 25, 128]));
    assert_eq!(color(1), Some([50, 38, 13, 64]));
    assert_eq!(color(2), Some(GOLD));
}
