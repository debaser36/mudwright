//! The engine's settings screen (ENG-UI, Default screens, Settings): built from the settings
//! registry, one page per category, each setting shown by its type as a toggle, a slider, or
//! a cycle; and the confirmation of a risky change with its countdown (ENG-UI, Settings
//! mechanism). Text is shown by its text key in the current language (ENG-LOC-001).

use std::time::Duration;

use mudwright_content::{Arg, Number};
use mudwright_platform::ActionSetId;
use mudwright_ui::{Decl, Dir, FocusGroup, Key, Length, Screen, WidgetId};

use crate::rebinding_screen::REBINDING_SCREEN;
use crate::settings::{SettingDef, SettingRequest, SettingType, SettingValue};
use crate::stack::{ScreenCode, ScreenCx, ScreenDecl, Screens};
use crate::texts::ShownTexts;

/// The settings screen's name.
pub const SETTINGS_SCREEN: &str = "settings";

/// The name of the screen that asks to confirm a risky change.
pub const CONFIRM_SCREEN: &str = "settings_confirm";

/// The page whose tab opens the rebinding screen; its tab shows [`category_key`] of it.
pub const BINDINGS_PAGE: &str = "bindings";

const TITLE: &str = "text.settings_title";
const BACK: &str = "text.settings_back";
const CONFIRM_TITLE: &str = "text.settings_confirm";
const KEEP_TEXT: &str = "text.settings_keep";
const REVERT_TEXT: &str = "text.settings_revert";
const COUNTDOWN: &str = "text.settings_countdown";
const NUMBER: &str = "text.settings_number";

const BODY: Key = Key::Name("body");
const TABS: Key = Key::Name("tabs");
const ROWS: Key = Key::Name("rows");
const CONTROL: Key = Key::Name("control");
const BACK_BUTTON: Key = Key::Name("back");
const BINDINGS_TAB: Key = Key::Name("bindings_tab");
const BUTTONS: Key = Key::Name("buttons");
const KEEP: Key = Key::Name("keep");
const REVERT: Key = Key::Name("revert");

/// Registers the settings screen and the confirmation of a risky change: modal screens that
/// enable `sets` while open.
pub fn register_settings_screens(screens: &mut Screens, sets: &[ActionSetId]) {
    let decl = ScreenDecl::modal().sets(sets.to_vec());
    screens.register(SETTINGS_SCREEN, decl.clone(), SettingsScreen::default());
    screens.register(CONFIRM_SCREEN, decl, ConfirmScreen);
}

/// The ID of the tab that shows a category's page of the settings screen.
pub fn settings_tab(category: &str) -> WidgetId {
    let body = WidgetId::root(SETTINGS_SCREEN).child(BODY);
    body.child(TABS).child(Key::text(category))
}

/// The ID of the tab that opens the rebinding screen, shown when a set is rebindable.
pub fn bindings_tab() -> WidgetId {
    let body = WidgetId::root(SETTINGS_SCREEN).child(BODY);
    body.child(TABS).child(BINDINGS_TAB)
}

/// The ID of the control that shows a setting on its page of the settings screen.
pub fn settings_control(name: &str) -> WidgetId {
    let rows = WidgetId::root(SETTINGS_SCREEN).child(BODY).child(ROWS);
    rows.child(Key::text(name)).child(CONTROL)
}

/// The settings screen's back button.
fn back_button() -> WidgetId {
    WidgetId::root(SETTINGS_SCREEN)
        .child(BODY)
        .child(BACK_BUTTON)
}

/// The text key of a category's page title: `text.settings_` and the category.
pub fn category_key(category: &str) -> String {
    format!("text.settings_{category}")
}

/// The text key a cycle shows for a choice: the setting's label key, a dot, and the choice.
pub fn choice_key(def: &SettingDef, choice: &str) -> String {
    format!("{}.{choice}", def.label)
}

/// What a cycle shows for a choice: the text the setting shows for it, if it isn't a
/// message, else the message of its text key ([`choice_key`]).
pub fn choice_text(t: ShownTexts<'_>, def: &SettingDef, choice: &str) -> String {
    match def.shown.iter().find(|(c, _)| c == choice) {
        Some((_, text)) => text.clone(),
        None => t.either(&choice_key(def, choice)),
    }
}

/// What a confirmation's countdown shows: the whole seconds left, rounded up.
pub fn countdown_text(t: ShownTexts<'_>, left: Duration) -> String {
    let seconds = left.as_millis().div_ceil(1000);
    let seconds = Number::Int(i64::try_from(seconds).unwrap_or(i64::MAX));
    t.engine_with(COUNTDOWN, &[("seconds", Arg::Number(seconds))])
}

#[derive(Debug, Default)]
struct SettingsScreen {
    /// The category whose page shows; the first category until a tab is chosen.
    page: Option<String>,
}

impl ScreenCode for SettingsScreen {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, s: &mut Screen<'_>) {
        let all = cx.settings().all();
        let mut categories: Vec<&str> = Vec::new();
        for (def, _) in &all {
            if !categories.contains(&def.category.as_str()) {
                categories.push(&def.category);
            }
        }
        let mut page = match self.page.as_deref() {
            Some(p) if categories.contains(&p) => p,
            _ => categories.first().copied().unwrap_or_default(),
        };
        // The page's controls sit at the rows' right end, far across from the tabs and the
        // back button, so spatial navigation would skip them: up and down go from the tabs
        // through each control to back, and up again to the page's tab. A tab chosen this
        // frame shows its page now, and its controls are the tabs' neighbors from the next.
        let page_rows =
            |page: &str| -> Vec<_> { all.iter().filter(|(d, _)| d.category == page).collect() };
        let back = back_button();
        let below_tabs = page_rows(page)
            .first()
            .map_or(back, |(d, _)| settings_control(&d.name));
        let body = Decl::new()
            .key(BODY)
            .style("box")
            .gap(16.0)
            .width(Length::Units(1000.0));
        let t = cx.texts();
        s.panel(body, |s| {
            s.label(Decl::new().style("heading"), &t.engine(TITLE));
            let tabs = Decl::new()
                .key(TABS)
                .row()
                .gap(8.0)
                .focus_group(FocusGroup {
                    wrap: false,
                    remember: true,
                });
            s.panel(tabs, |s| {
                for &c in &categories {
                    let tab = Decl::new()
                        .key(Key::text(c))
                        .neighbor(Dir::Down, below_tabs);
                    if s.text_button(tab, &t.either(&category_key(c))).activated {
                        page = c;
                    }
                }
                // The page for bindings opens the rebinding screen (ENG-UI, Settings).
                if cx.rebinding().is_some_and(|r| !r.rebindable().is_empty()) {
                    let tab = Decl::new()
                        .key(BINDINGS_TAB)
                        .neighbor(Dir::Down, below_tabs);
                    if s.text_button(tab, &t.engine(&category_key(BINDINGS_PAGE)))
                        .activated
                    {
                        cx.open(REBINDING_SCREEN);
                    }
                }
            });
            let rows = page_rows(page);
            let controls: Vec<WidgetId> = rows
                .iter()
                .map(|(d, _)| settings_control(&d.name))
                .collect();
            s.panel(Decl::new().key(ROWS).gap(8.0), |s| {
                for (i, &&(def, value)) in rows.iter().enumerate() {
                    let row = Decl::new().key(Key::text(&def.name)).row().gap(20.0);
                    let up = i.checked_sub(1).map_or(settings_tab(page), |j| controls[j]);
                    let down = controls.get(i + 1).copied().unwrap_or(back);
                    let decl = Decl::new()
                        .key(CONTROL)
                        .neighbor(Dir::Up, up)
                        .neighbor(Dir::Down, down);
                    s.panel(row, |s| {
                        s.label(Decl::new().grow(1.0), &t.either(&def.label));
                        let Some(value) = control(s, t, decl, def, value) else {
                            return;
                        };
                        let name = def.name.clone();
                        cx.change_setting(SettingRequest::Set { name, value });
                        if def.risky {
                            cx.open(CONFIRM_SCREEN);
                        }
                    });
                }
            });
            let above_back = controls.last().copied().unwrap_or(settings_tab(page));
            let decl = Decl::new().key(BACK_BUTTON).neighbor(Dir::Up, above_back);
            if s.text_button(decl, &t.engine(BACK)).activated {
                cx.close(SETTINGS_SCREEN);
            }
        });
        self.page = Some(page.to_owned());
    }
}

/// Declares a setting's control as `decl`, and a number's value beside it; returns the value
/// the player asked for, if they changed it.
fn control(
    s: &mut Screen<'_>,
    t: ShownTexts<'_>,
    decl: Decl,
    def: &SettingDef,
    value: &SettingValue,
) -> Option<SettingValue> {
    let response = match (&def.ty, value) {
        (SettingType::Toggle, &SettingValue::Toggle(on)) => {
            let r = s.toggle(decl.size(48.0, 48.0), on);
            return r.activated.then_some(SettingValue::Toggle(!on));
        }
        (SettingType::Choice(_), SettingValue::Choice(choice)) => s.cycle(
            decl.width(Length::Units(360.0)),
            &choice_text(t, def, choice),
        ),
        (ty, value) => {
            let (at, steps) = ty.position(value).unwrap_or_default();
            let r = s.slider(decl.size(360.0, 48.0), at, steps);
            let text = Decl::new().width(Length::Units(100.0));
            s.label(text, &number_text(t, ty, value));
            r
        }
    };
    if response.step == 0 {
        return None;
    }
    def.ty
        .stepped(value, response.step)
        .filter(|stepped| stepped != value)
}

/// A number as a slider shows it: a decimal rounded to as many digits as its step has, in
/// the language's separators.
fn number_text(t: ShownTexts<'_>, ty: &SettingType, value: &SettingValue) -> String {
    let number = match (ty, value) {
        (&SettingType::Decimal { step, .. }, &SettingValue::Decimal(v)) => {
            let digits = (0..6)
                .find(|&d| {
                    let x = step * 10f64.powi(d);
                    (x - x.round()).abs() < 1e-6
                })
                .unwrap_or(6);
            let scale = 10f64.powi(digits);
            Number::Float((v * scale).round() / scale)
        }
        (_, &SettingValue::Whole(v)) => Number::Int(v),
        _ => return value.to_string(),
    };
    t.engine_with(NUMBER, &[("value", Arg::Number(number))])
}

/// The confirmation of a risky change: its setting, the seconds left, and keep and revert. It
/// closes itself once no change waits, as after the countdown reverted it.
struct ConfirmScreen;

impl ScreenCode for ConfirmScreen {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, s: &mut Screen<'_>) {
        let settings = cx.settings();
        let Some(pending) = settings.pending() else {
            cx.close(CONFIRM_SCREEN);
            return;
        };
        let label = settings
            .all()
            .into_iter()
            .find(|(d, _)| d.name == pending.name)
            .map_or(pending.name, |(d, _)| d.label.as_str());
        let body = Decl::new().key(BODY).style("box").gap(16.0);
        let t = cx.texts();
        s.panel(body, |s| {
            s.label(Decl::new().style("heading"), &t.engine(CONFIRM_TITLE));
            s.label(Decl::new(), &t.either(label));
            s.label(Decl::new(), &countdown_text(t, pending.left));
            s.panel(Decl::new().key(BUTTONS).row().gap(16.0), |s| {
                if s.text_button(Decl::new().key(KEEP), &t.engine(KEEP_TEXT))
                    .activated
                {
                    cx.change_setting(SettingRequest::Confirm);
                    cx.close(CONFIRM_SCREEN);
                }
                // Revert is the default, so a player who can't see the screen keeps nothing
                // by confirming blindly.
                let revert = Decl::new().key(REVERT).default_focus();
                if s.text_button(revert, &t.engine(REVERT_TEXT)).activated {
                    cx.change_setting(SettingRequest::Revert);
                    cx.close(CONFIRM_SCREEN);
                }
            });
        });
    }
}

#[cfg(test)]
mod tests;
