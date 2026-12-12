//! Toggles, sliders, cycles, and text buttons, through the toolkit's frame.

use mudwright_core::math::Vec2;
use mudwright_platform::{MouseButton, PointerEvent};

use crate::testing::frame;
use crate::{Decl, DrawTexture, Response, Ui};

const DOWN: Vec2 = Vec2::NEG_Y;
const LEFT: Vec2 = Vec2::NEG_X;
const RIGHT: Vec2 = Vec2::X;

/// The built-in theme's body text color, which marks and fills take.
const MARK: [u8; 4] = [230, 230, 230, 255];

fn click_at(ui: &mut Ui, screen: &str, position: Vec2) {
    for down in [true, false] {
        let button = MouseButton::Left;
        let event = PointerEvent::Button {
            button,
            down,
            position,
        };
        ui.pointer(screen, &event);
    }
}

/// A slider at `value` of 20, focused when the screen opens, over a button.
fn slider_frame(ui: &mut Ui, value: u32, disabled: bool) -> (Response, Response) {
    let mut out = None;
    frame(ui, "s", |s| {
        s.panel(Decl::new().gap(10.0), |s| {
            let d = Decl::new()
                .size(300.0, 40.0)
                .default_focus()
                .disabled(disabled);
            let slider = s.slider(d, value, 20);
            let button = s.button(Decl::new().size(300.0, 40.0));
            out = Some((slider, button));
        });
    });
    out.unwrap()
}

#[test]
fn left_and_right_step_a_focused_slider_and_a_click_moves_it_to_the_step_under_it() {
    let mut ui = Ui::new();
    slider_frame(&mut ui, 5, false);
    // Focus settles at the end of the first declaration, so the second reports it.
    let (slider, _) = slider_frame(&mut ui, 5, false);
    assert!(slider.focused);
    for input in [LEFT, LEFT, RIGHT] {
        ui.navigate("s", input);
    }
    let (slider, button) = slider_frame(&mut ui, 5, false);
    assert_eq!(slider.step, -1);
    assert!(
        slider.focused && !button.focused,
        "left and right keep focus"
    );
    let (slider, _) = slider_frame(&mut ui, 4, false);
    assert_eq!(slider.step, 0, "a step is reported once");

    // The built-in look's padding of 8 insets the track: three quarters along it is step 15.
    let rect = ui.rect_px("s", slider.id).unwrap();
    let x = rect.min.x + 8.0 + 0.75 * (rect.size().x - 16.0);
    click_at(&mut ui, "s", Vec2::new(x, rect.center().y));
    let (slider, _) = slider_frame(&mut ui, 4, false);
    assert_eq!(slider.step, 11);
    assert!(!slider.activated);

    ui.navigate("s", DOWN);
    let (slider, button) = slider_frame(&mut ui, 15, false);
    assert!(
        button.focused && !slider.focused,
        "up and down still move focus"
    );
}

#[test]
fn a_disabled_slider_takes_focus_but_no_steps() {
    let mut ui = Ui::new();
    slider_frame(&mut ui, 5, true);
    ui.navigate("s", RIGHT);
    let (slider, _) = slider_frame(&mut ui, 5, true);
    assert!(slider.focused);
    assert_eq!(slider.step, 0);
}

#[test]
fn a_slider_draws_its_fill_up_to_its_value() {
    let mut ui = Ui::new();
    let (slider, _) = slider_frame(&mut ui, 5, false);
    let rect = ui.rect_px("s", slider.id).unwrap();
    let fill: Vec<_> = ui
        .draw_list()
        .quads
        .iter()
        .filter(|q| q.color == MARK && q.texture == DrawTexture::None)
        .collect();
    assert_eq!(fill.len(), 1);
    assert_eq!(fill[0].rect.min, (rect.min + Vec2::splat(8.0)).round());
    let width = fill[0].rect.size().x;
    assert!(
        (width - (rect.size().x - 16.0) / 4.0).abs() <= 1.0,
        "{width}"
    );
}

fn cycle_frame(ui: &mut Ui) -> Response {
    let mut out = None;
    frame(ui, "c", |s| out = Some(s.cycle(Decl::new(), "medium")));
    out.unwrap()
}

#[test]
fn a_cycle_steps_back_with_left_and_on_with_right_and_activation() {
    let mut ui = Ui::new();
    cycle_frame(&mut ui);
    assert!(cycle_frame(&mut ui).focused);
    ui.navigate("c", RIGHT);
    ui.confirm("c");
    let r = cycle_frame(&mut ui);
    assert_eq!(r.step, 2);
    assert!(!r.activated);
    ui.navigate("c", LEFT);
    assert_eq!(cycle_frame(&mut ui).step, -1);
    let rect = ui.rect_px("c", r.id).unwrap();
    click_at(&mut ui, "c", rect.center());
    assert_eq!(cycle_frame(&mut ui).step, 1);
}

#[test]
fn a_toggle_shows_a_mark_while_on_and_reports_activation() {
    let mut ui = Ui::new();
    let marks = |ui: &Ui| {
        let quads = &ui.draw_list().quads;
        quads.iter().filter(|q| q.color == MARK).count()
    };
    let toggle = |ui: &mut Ui, on: bool| {
        let mut out = None;
        frame(ui, "t", |s| {
            out = Some(s.toggle(Decl::new().size(40.0, 40.0), on));
        });
        out.unwrap()
    };
    toggle(&mut ui, false);
    assert_eq!(marks(&ui), 0);
    ui.confirm("t");
    assert!(toggle(&mut ui, false).activated);
    assert_eq!(marks(&ui), 0);
    assert!(!toggle(&mut ui, true).activated);
    assert_eq!(marks(&ui), 1);
}

#[test]
fn a_text_button_draws_its_text_and_a_click_on_the_text_activates_it() {
    let mut ui = Ui::new();
    let button = |ui: &mut Ui| {
        let mut out = None;
        frame(ui, "b", |s| {
            out = Some(s.text_button(Decl::new(), "Resume"))
        });
        out.unwrap()
    };
    let r = button(&mut ui);
    let glyphs = ui
        .draw_list()
        .quads
        .iter()
        .filter(|q| matches!(q.texture, DrawTexture::GlyphPage(_)))
        .count();
    assert_eq!(glyphs, "Resume".len());
    let rect = ui.rect_px("b", r.id).unwrap();
    click_at(&mut ui, "b", rect.center());
    assert!(button(&mut ui).activated);
}

#[test]
fn a_widget_shows_its_labels_text_or_that_of_the_label_inside_it() {
    let mut ui = Ui::new();
    let (mut label, mut button, mut panel) = (None, None, None);
    frame(&mut ui, "s", |s| {
        label = Some(s.label(Decl::new(), "text.title"));
        button = Some(s.text_button(Decl::new(), "text.ok").id);
        panel = Some(s.panel(Decl::new(), |_| {}));
    });
    assert_eq!(ui.text("s", label.unwrap()), Some("text.title"));
    assert_eq!(ui.text("s", button.unwrap()), Some("text.ok"));
    assert_eq!(ui.text("s", panel.unwrap()), None);
    assert_eq!(ui.text("other", label.unwrap()), None);
}

#[test]
fn an_input_prompt_shows_its_glyph_in_the_text_style_of_its_own_look() {
    use crate::{Look, TextStyle, Theme, WidgetKind, WidgetStyle};
    let mut theme = Theme::built_in(None);
    theme
        .text_styles
        .insert("key".to_owned(), TextStyle::new(Vec::new(), 48.0));
    let look = Look {
        text: Some("key".to_owned()),
        ..Look::default()
    };
    theme.set_style(
        WidgetKind::InputPrompt,
        "default",
        WidgetStyle::uniform(look),
    );
    let mut ui = Ui::new();
    ui.set_theme(theme);
    let (mut prompt, mut label) = (None, None);
    frame(&mut ui, "s", |s| {
        prompt = Some(s.input_prompt(Decl::new(), "E"));
        label = Some(s.label(Decl::new(), "E"));
    });
    assert_eq!(ui.text("s", prompt.unwrap()), Some("E"));
    let height = |id| ui.rect("s", id).unwrap().size().y;
    assert!(height(prompt.unwrap()) > 1.5 * height(label.unwrap()));
}
