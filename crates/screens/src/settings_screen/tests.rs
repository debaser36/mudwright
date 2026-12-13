//! The settings screen and the confirmation of a risky change, on a test registry, with the
//! setting requests carried out at the end of each frame as the facade does.

use std::time::Duration;

use mudwright_core::math::Vec2;
use mudwright_ui::{Ui, Viewport};

use super::*;
use crate::settings::Settings;
use crate::stack::StateClass;
use crate::texts::tests::in_english;

const LEFT: Vec2 = Vec2::NEG_X;
const RIGHT: Vec2 = Vec2::X;

const MUSIC: &str = "audio.volume.music";
const MASTER: &str = "audio.volume.master";
const HINTS: &str = "game.hints";
const MODE: &str = "platform.window.mode";

/// Each apply call, in order.
#[derive(Default)]
struct Applied(Vec<(String, SettingValue)>);

struct Harness {
    screens: Screens,
    ui: Ui,
    settings: Settings<Applied>,
    applied: Applied,
}

impl Harness {
    fn new(defs: Vec<SettingDef>) -> Self {
        let mut settings = Settings::new();
        for def in defs {
            let name = def.name.clone();
            let apply =
                move |a: &mut Applied, v: &SettingValue| a.0.push((name.clone(), v.clone()));
            settings.register(def, apply).unwrap();
        }
        let mut screens = Screens::new();
        register_settings_screens(&mut screens, &[]);
        Self {
            screens,
            ui: Ui::new(),
            settings,
            applied: Applied::default(),
        }
    }

    /// Step 4 of one frame in Paused, then the setting requests carried out.
    fn frame(&mut self) {
        self.ui.begin_frame(Viewport::new(1920, 1080));
        self.screens.declare(&mut self.ui, &self.settings);
        self.ui.end_frame();
        self.screens.end_update(StateClass::Paused, false);
        for request in self.screens.take_setting_requests() {
            self.settings.request(&mut self.applied, request);
        }
    }

    /// Opens the settings screen: declared in the second frame, taking input from the third.
    fn open(&mut self) {
        self.screens.open(SETTINGS_SCREEN);
        self.frame();
        self.frame();
    }

    fn shown(&self, id: WidgetId) -> bool {
        self.ui.rect(SETTINGS_SCREEN, id).is_some()
    }

    /// Focuses a widget of the screen holding input focus and confirms it, in step 1.
    fn press(&mut self, id: WidgetId) {
        let holder = self.screens.focus_holder().unwrap().to_owned();
        assert!(self.ui.set_focus(&holder, id), "{id:?} isn't shown");
        self.screens.input(&mut self.ui).confirm();
    }

    fn navigate(&mut self, id: WidgetId, inputs: &[Vec2]) {
        assert!(self.ui.set_focus(SETTINGS_SCREEN, id));
        for &input in inputs {
            self.screens.input(&mut self.ui).navigate(input);
        }
    }
}

// req: ENG-UI-031
#[test]
fn a_setting_a_game_registers_shows_on_its_categorys_page_and_applies_once() {
    let mut h = Harness::new(vec![
        SettingDef::decimal(MUSIC, 0.0, 1.0, 0.05, 1.0),
        SettingDef::decimal(MASTER, 0.0, 1.0, 0.05, 1.0),
        SettingDef::toggle(HINTS, true).category("gameplay"),
    ]);
    h.open();
    assert!(h.shown(settings_tab("audio")) && h.shown(settings_tab("gameplay")));
    assert!(h.shown(settings_control(MUSIC)) && h.shown(settings_control(MASTER)));
    assert!(!h.shown(settings_control(HINTS)), "the first page is audio");

    h.press(settings_tab("gameplay"));
    h.frame();
    assert!(h.shown(settings_control(HINTS)));
    assert!(!h.shown(settings_control(MUSIC)));

    h.press(settings_control(HINTS));
    h.frame();
    let off = SettingValue::Toggle(false);
    assert_eq!(h.applied.0, [(HINTS.to_owned(), off.clone())]);
    assert_eq!(h.settings.get(HINTS), Some(&off));
    h.frame();
    h.frame();
    assert_eq!(h.applied.0.len(), 1, "applied once");
    assert!(h.screens.is_open(SETTINGS_SCREEN));
}

#[test]
fn left_and_right_on_a_control_step_its_setting_at_the_end_of_the_frame() {
    let mut h = Harness::new(vec![
        SettingDef::decimal(MUSIC, 0.0, 1.0, 0.05, 1.0),
        SettingDef::whole("audio.channels", 1, 8, 1, 2),
        SettingDef::choice(
            "audio.output",
            &["speakers", "headphones", "mono"],
            "speakers",
        ),
    ]);
    h.open();
    // Ten repeats of left halve the music volume, with the screen still open.
    h.navigate(settings_control(MUSIC), &[LEFT; 10]);
    h.navigate(settings_control("audio.channels"), &[RIGHT, RIGHT, RIGHT]);
    h.navigate(settings_control("audio.output"), &[LEFT]);
    h.frame();
    let music = h.settings.get(MUSIC).cloned();
    assert!(matches!(music, Some(SettingValue::Decimal(v)) if (v - 0.5).abs() < 1e-9));
    assert_eq!(
        h.settings.get("audio.channels"),
        Some(&SettingValue::Whole(5))
    );
    let mono = SettingValue::Choice("mono".to_owned());
    assert_eq!(
        h.settings.get("audio.output"),
        Some(&mono),
        "a choice wraps"
    );
    assert_eq!(h.applied.0.len(), 3);
    assert!(h.screens.is_open(SETTINGS_SCREEN));

    // At the end of its range a slider stays and applies nothing.
    h.navigate(settings_control("audio.channels"), &[RIGHT; 5]);
    h.frame();
    h.navigate(settings_control("audio.channels"), &[RIGHT]);
    h.frame();
    assert_eq!(
        h.settings.get("audio.channels"),
        Some(&SettingValue::Whole(8))
    );
    assert_eq!(h.applied.0.len(), 4);
}

#[test]
fn the_back_button_closes_the_settings_screen() {
    let mut h = Harness::new(vec![SettingDef::toggle(HINTS, true)]);
    h.open();
    let back = WidgetId::root(SETTINGS_SCREEN)
        .child(BODY)
        .child(BACK_BUTTON);
    h.press(back);
    h.frame();
    assert!(!h.screens.is_open(SETTINGS_SCREEN));
}

/// Navigates the screen holding input focus with `inputs`, from the focus it has.
fn keys(h: &mut Harness, inputs: &[Vec2]) {
    for &input in inputs {
        h.screens.input(&mut h.ui).navigate(input);
    }
}

fn focused(h: &Harness) -> Option<WidgetId> {
    h.ui.focused(SETTINGS_SCREEN)
}

// req: ENG-UI-007
#[test]
fn up_and_down_go_from_the_tabs_through_every_control_to_back_and_return() {
    let mut h = Harness::new(vec![
        SettingDef::decimal(MUSIC, 0.0, 1.0, 0.05, 1.0),
        SettingDef::toggle(HINTS, true).category("audio"),
        SettingDef::decimal(MASTER, 0.0, 1.0, 0.05, 1.0),
        SettingDef::choice(MODE, &["windowed", "borderless_fullscreen"], "windowed")
            .category("display"),
    ]);
    h.open();
    let back = back_button();
    assert_eq!(focused(&h), Some(settings_tab("audio")));
    // A toggle sits further right than a slider, and back across the whole body: spatial
    // navigation alone would go from the tabs to back.
    for (input, to) in [
        (Vec2::NEG_Y, settings_control(MUSIC)),
        (Vec2::NEG_Y, settings_control(HINTS)),
        (Vec2::NEG_Y, settings_control(MASTER)),
        (Vec2::NEG_Y, back),
        (Vec2::Y, settings_control(MASTER)),
        (Vec2::Y, settings_control(HINTS)),
        (Vec2::Y, settings_control(MUSIC)),
        (Vec2::Y, settings_tab("audio")),
    ] {
        keys(&mut h, &[input]);
        assert_eq!(focused(&h), Some(to));
    }
    // The display page, by keys alone: its tab, its one control, which steps, and back.
    keys(&mut h, &[RIGHT]);
    assert_eq!(focused(&h), Some(settings_tab("display")));
    h.screens.input(&mut h.ui).confirm();
    h.frame();
    h.frame();
    keys(&mut h, &[Vec2::NEG_Y]);
    assert_eq!(focused(&h), Some(settings_control(MODE)));
    keys(&mut h, &[RIGHT]);
    h.frame();
    let borderless = SettingValue::Choice("borderless_fullscreen".to_owned());
    assert_eq!(h.settings.get(MODE), Some(&borderless));
    h.screens.close(CONFIRM_SCREEN);
    h.frame();
    keys(&mut h, &[Vec2::NEG_Y]);
    assert_eq!(focused(&h), Some(back));
    keys(&mut h, &[Vec2::Y, Vec2::Y]);
    assert_eq!(focused(&h), Some(settings_tab("display")));
}

fn confirm_button(key: Key) -> WidgetId {
    let body = WidgetId::root(CONFIRM_SCREEN).child(BODY);
    body.child(BUTTONS).child(key)
}

// req: ENG-UI-027
#[test]
fn a_risky_change_opens_its_confirmation_which_reverts_after_15_s_or_keeps_it() {
    let mut h = Harness::new(vec![
        SettingDef::choice(MODE, &["windowed", "borderless"], "windowed").risky(),
    ]);
    let windowed = SettingValue::Choice("windowed".to_owned());
    let borderless = SettingValue::Choice("borderless".to_owned());
    h.open();
    h.navigate(settings_control(MODE), &[RIGHT]);
    h.frame();
    assert_eq!(h.settings.get(MODE), Some(&borderless), "applied at once");
    assert!(h.screens.is_open(CONFIRM_SCREEN));
    assert_eq!(h.screens.focus_holder(), Some(CONFIRM_SCREEN));
    h.frame();
    assert_eq!(h.ui.focused(CONFIRM_SCREEN), Some(confirm_button(REVERT)));
    let left = h.settings.confirmation().unwrap().left;
    assert_eq!(
        in_english(|t| countdown_text(t, left)),
        "Reverting in 15 seconds"
    );

    // The countdown runs on frame time, which the facade passes in each frame.
    h.settings
        .advance(&mut h.applied, Duration::from_millis(14_900));
    h.frame();
    assert!(h.screens.is_open(CONFIRM_SCREEN));
    assert_eq!(h.settings.get(MODE), Some(&borderless));
    assert!(
        h.settings
            .advance(&mut h.applied, Duration::from_millis(100))
    );
    assert_eq!(h.settings.get(MODE), Some(&windowed));
    assert_eq!(h.applied.0.last().map(|(_, v)| v), Some(&windowed));
    h.frame();
    assert!(!h.screens.is_open(CONFIRM_SCREEN), "it closes itself");
    assert_eq!(h.screens.focus_holder(), Some(SETTINGS_SCREEN));

    // Keeping the change ends the countdown.
    h.navigate(settings_control(MODE), &[RIGHT]);
    h.frame();
    h.frame();
    h.press(confirm_button(KEEP));
    h.frame();
    assert!(!h.screens.is_open(CONFIRM_SCREEN));
    assert!(h.settings.confirmation().is_none());
    assert!(!h.settings.advance(&mut h.applied, Duration::from_secs(20)));
    assert_eq!(h.settings.get(MODE), Some(&borderless));

    // Revert brings back the previous value at once.
    h.navigate(settings_control(MODE), &[RIGHT]);
    h.frame();
    h.frame();
    h.press(confirm_button(REVERT));
    h.frame();
    assert!(!h.screens.is_open(CONFIRM_SCREEN));
    assert_eq!(h.settings.get(MODE), Some(&borderless));
    assert_eq!(h.applied.0.last().map(|(_, v)| v), Some(&borderless));
}

// req: ENG-UI-021
#[test]
fn an_unchanged_settings_screen_shapes_no_text_after_its_first_frame() {
    let mut h = Harness::new(vec![
        SettingDef::choice(
            "video.window_mode",
            &["windowed", "borderless"],
            "borderless",
        ),
        SettingDef::whole("video.frame_cap", 20, 500, 1, 144),
        SettingDef::toggle("video.vsync", true),
        SettingDef::decimal("video.ui_scale", 0.75, 1.5, 0.05, 1.0),
        SettingDef::decimal("video.brightness", 0.0, 1.0, 0.1, 0.5),
    ]);
    h.screens.open(SETTINGS_SCREEN);
    h.frame();
    h.frame();
    // Title, tab, five names, the cycle's value, three numbers, and back.
    let shaped = h.ui.texts_shaped();
    assert!(shaped >= 12, "{shaped}");
    for n in 2..4 {
        h.frame();
        assert_eq!(h.ui.texts_shaped(), 0, "frame {n}");
    }
}

#[test]
fn texts_are_keys_and_numbers_show_the_steps_digits() {
    assert_eq!(category_key("audio"), "text.settings_audio");
    let def = SettingDef::choice(MODE, &["windowed"], "windowed").label("text.window_mode");
    assert_eq!(choice_key(&def, "windowed"), "text.window_mode.windowed");
    in_english(|t| {
        let countdown = |ms| countdown_text(t, Duration::from_millis(ms));
        assert_eq!(countdown(14_100), "Reverting in 15 seconds");
        assert_eq!(countdown(200), "Reverting in 1 second");
        assert_eq!(countdown(0), "Reverting in 0 seconds");
        let decimal = |step| SettingType::Decimal {
            min: 0.0,
            max: 1.0,
            step,
        };
        let text = |step, v| number_text(t, &decimal(step), &SettingValue::Decimal(v));
        assert_eq!(text(0.05, 0.55), "0.55");
        assert_eq!(text(0.05, 0.5), "0.5");
        assert_eq!(text(0.1, 0.1 + 0.2), "0.3");
        assert_eq!(text(1.0, 1.0), "1");
        let whole = SettingType::Whole {
            min: 0,
            max: 5000,
            step: 1,
        };
        assert_eq!(number_text(t, &whole, &SettingValue::Whole(1440)), "1,440");
    });
}

#[test]
fn a_slider_position_counts_steps_from_the_minimum() {
    let decimal = SettingType::Decimal {
        min: 0.75,
        max: 1.5,
        step: 0.05,
    };
    assert_eq!(decimal.position(&SettingValue::Decimal(1.0)), Some((5, 15)));
    assert_eq!(
        decimal.position(&SettingValue::Decimal(1.5)),
        Some((15, 15))
    );
    let whole = SettingType::Whole {
        min: 0,
        max: 10,
        step: 3,
    };
    assert_eq!(whole.position(&SettingValue::Whole(9)), Some((3, 3)));
    let stepped = whole.stepped(&SettingValue::Whole(9), 1);
    assert_eq!(stepped, Some(SettingValue::Whole(9)), "10 isn't on a step");
    assert_eq!(
        SettingType::Toggle.position(&SettingValue::Toggle(true)),
        None
    );
    let flipped = SettingType::Toggle.stepped(&SettingValue::Toggle(true), -1);
    assert_eq!(flipped, Some(SettingValue::Toggle(false)));
}

#[test]
fn a_choice_shown_as_a_name_shows_that_name_and_other_choices_their_keys() {
    const LANGUAGE: &str = "localization.language";
    let shown = vec![
        ("en".to_owned(), "English".to_owned()),
        ("de".to_owned(), "Deutsch".to_owned()),
    ];
    let def = SettingDef::choice(LANGUAGE, &["en", "de", "xx"], "de").shown_as(shown);
    let t = ShownTexts::keys();
    assert_eq!(choice_text(t, &def, "de"), "Deutsch");
    assert_eq!(choice_text(t, &def, "xx"), "localization.language.xx");
    let mut h = Harness::new(vec![def]);
    h.open();
    let control = settings_control(LANGUAGE);
    assert_eq!(h.ui.text(SETTINGS_SCREEN, control), Some("Deutsch"));
    h.navigate(control, &[RIGHT]);
    h.frame();
    h.frame();
    assert_eq!(
        h.settings.get(LANGUAGE),
        Some(&SettingValue::Choice("xx".into()))
    );
    assert_eq!(
        h.ui.text(SETTINGS_SCREEN, control),
        Some("localization.language.xx")
    );
}
