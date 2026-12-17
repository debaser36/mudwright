//! The Boot state's screen (ENG-UI, Screens of the built-in states): empty, until Boot cooks
//! mods. Then it shows each cooking mod's progress as files cooked out of files to cook
//! (ENG-MOD-020) and a button that starts the game without the mods still cooking
//! (ENG-MOD-021), which the facade carries out. Text is shown by its text key in the current
//! language, except mod names (ENG-LOC-001).

use mudwright_content::{Arg, Number};
use mudwright_platform::ActionSetId;
use mudwright_ui::{Decl, Key, Length, Screen, WidgetId};

use crate::menu_screens::MenuRequest;
use crate::stack::{ScreenCode, ScreenCx, ScreenDecl, Screens};

/// The boot screen's name: the Boot state's screen.
pub const BOOT_SCREEN: &str = "boot";
/// How many mods the boot screen shows at once, the latest to start cooking.
pub const BOOT_MODS_SHOWN: usize = 12;

const TITLE_TEXT: &str = "text.boot_mods";
const PROGRESS_TEXT: &str = "text.boot_progress";
const SKIP_TEXT: &str = "text.boot_skip";
const SKIPPING_TEXT: &str = "text.boot_skipping";

const BODY: Key = Key::Name("body");
const SKIP: Key = Key::Name("skip");
const SKIPPING: Key = Key::Name("skipping");

/// One mod's cook progress at Boot (ENG-MOD-020).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModProgress {
    /// The mod ID.
    pub id: String,
    /// The mod's name.
    pub name: String,
    /// Files cooked so far.
    pub done: usize,
    /// Files to cook.
    pub total: usize,
}

/// What the boot screen reads: Boot's mod cook.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BootView {
    /// Each mod's progress so far, in the order their cooks started.
    pub mods: Vec<ModProgress>,
    /// Whether the player asked to start without the mods still cooking.
    pub skipping: bool,
}

/// A widget of the boot screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootWidget<'a> {
    /// The progress of the mod with this ID.
    Progress(&'a str),
    /// Starts the game without the mods still cooking.
    Skip,
    /// Shown in place of the skip button once the player skipped.
    Skipping,
}

impl BootWidget<'_> {
    /// Its ID.
    pub fn id(self) -> WidgetId {
        let body = WidgetId::root(BOOT_SCREEN).child(BODY);
        body.child(match self {
            Self::Progress(id) => Key::text(id),
            Self::Skip => SKIP,
            Self::Skipping => SKIPPING,
        })
    }
}

/// Registers the boot screen, enabling `sets`; registering it again replaces it.
pub fn register_boot_screen(screens: &mut Screens, sets: &[ActionSetId]) {
    let decl = ScreenDecl::modal().sets(sets.to_vec());
    screens.register(BOOT_SCREEN, decl, BootScreen);
}

struct BootScreen;

impl ScreenCode for BootScreen {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, s: &mut Screen<'_>) {
        // The state's screen: back doesn't close it.
        cx.handle_back();
        let Some(view) = cx.boot() else { return };
        // A mod without assets has no file to cook.
        let cooking: Vec<&ModProgress> = view.mods.iter().filter(|m| m.total > 0).collect();
        if cooking.is_empty() {
            return;
        }
        let t = cx.texts();
        let mut skip = false;
        let body = Decl::new()
            .key(BODY)
            .style("box")
            .gap(16.0)
            .width(Length::Units(1000.0));
        s.panel(body, |s| {
            s.label(Decl::new().style("heading"), &t.engine(TITLE_TEXT));
            let first = cooking.len().saturating_sub(BOOT_MODS_SHOWN);
            for m in &cooking[first..] {
                let args = [
                    ("name", Arg::Text(&m.name)),
                    ("done", Arg::Number(Number::Int(m.done as i64))),
                    ("total", Arg::Number(Number::Int(m.total as i64))),
                ];
                let text = t.engine_with(PROGRESS_TEXT, &args);
                s.label(Decl::new().key(Key::text(&m.id)), &text);
            }
            if view.skipping {
                s.label(Decl::new().key(SKIPPING), &t.engine(SKIPPING_TEXT));
            } else {
                let button = Decl::new().key(SKIP).default_focus();
                skip = s.text_button(button, &t.engine(SKIP_TEXT)).activated;
            }
        });
        if skip {
            cx.request_menu(MenuRequest::SkipMods);
        }
    }
}

#[cfg(test)]
mod tests {
    use mudwright_ui::{Ui, Viewport};

    use super::*;
    use crate::settings::Settings;
    use crate::stack::{StateClass, Views};
    use crate::texts::tests::{TestTexts, unprefixed};

    struct Harness {
        screens: Screens,
        ui: Ui,
        settings: Settings<()>,
        texts: TestTexts,
        view: BootView,
    }

    impl Harness {
        fn new(view: BootView) -> Self {
            let mut screens = Screens::new();
            register_boot_screen(&mut screens, &[]);
            screens.set_state(&[BOOT_SCREEN.to_owned()], false, false);
            let mut h = Self {
                screens,
                ui: Ui::new(),
                settings: Settings::new(),
                texts: TestTexts::prefixed(&[]),
                view,
            };
            h.frame();
            h
        }

        fn frame(&mut self) {
            self.ui.begin_frame(Viewport::new(1920, 1080));
            let views = Views::new(&self.settings)
                .with_texts(&self.texts)
                .with_boot(&self.view);
            self.screens.declare(&mut self.ui, views);
            self.ui.end_frame();
            self.screens.end_update(StateClass::Other, false);
        }

        fn text(&self, widget: BootWidget<'_>) -> Option<&str> {
            self.ui.text(BOOT_SCREEN, widget.id())
        }
    }

    fn progress(id: &str, done: usize, total: usize) -> ModProgress {
        ModProgress {
            id: id.to_owned(),
            name: format!("Mod {id}"),
            done,
            total,
        }
    }

    // req: ENG-MOD-020, ENG-LOC-001
    #[test]
    fn a_mod_of_200_textures_shows_a_count_rising_from_0_to_200() {
        let mut h = Harness::new(BootView::default());
        assert!(h.ui.texts(BOOT_SCREEN).is_empty(), "empty until mods cook");
        for done in 0..=200 {
            h.view.mods = vec![progress("empty", 0, 0), progress("a", done, 200)];
            h.frame();
            assert_eq!(
                h.text(BootWidget::Progress("a")),
                Some(format!("@Mod a: {done} of 200 files").as_str())
            );
        }
        // A mod without files to cook has no count, and every text is a message.
        assert_eq!(h.text(BootWidget::Progress("empty")), None);
        assert_eq!(unprefixed(&h.ui, BOOT_SCREEN, &[]), [""; 0]);
        // The next mod joins the finished one.
        h.view.mods.push(progress("b", 3, 7));
        h.frame();
        assert_eq!(
            h.text(BootWidget::Progress("a")),
            Some("@Mod a: 200 of 200 files")
        );
        assert_eq!(
            h.text(BootWidget::Progress("b")),
            Some("@Mod b: 3 of 7 files")
        );
        // Of many mods, the latest are shown.
        h.view.mods = (0..200).map(|i| progress(&i.to_string(), 1, 1)).collect();
        h.frame();
        let shown = |i: usize| h.text(BootWidget::Progress(&i.to_string())).is_some();
        assert!(shown(199) && shown(200 - BOOT_MODS_SHOWN) && !shown(199 - BOOT_MODS_SHOWN));
    }

    // req: ENG-MOD-021, ENG-LOC-001
    #[test]
    fn confirming_the_focused_skip_button_asks_once_to_start_without_the_mods() {
        let mut h = Harness::new(BootView::default());
        // With nothing cooking there is nothing to skip.
        h.screens.input(&mut h.ui).confirm();
        h.frame();
        assert!(h.screens.take_menu_requests().is_empty());
        h.view.mods = vec![progress("a", 1, 200)];
        h.frame();
        h.frame();
        assert_eq!(h.text(BootWidget::Skip), Some("@Start without these mods"));
        assert_eq!(h.ui.focused(BOOT_SCREEN), Some(BootWidget::Skip.id()));
        h.screens.input(&mut h.ui).back();
        h.frame();
        assert!(h.screens.is_open(BOOT_SCREEN), "back leaves it open");
        h.screens.input(&mut h.ui).confirm();
        h.frame();
        assert_eq!(h.screens.take_menu_requests(), [MenuRequest::SkipMods]);
        h.view.skipping = true;
        h.frame();
        assert_eq!(h.text(BootWidget::Skip), None);
        assert!(h.text(BootWidget::Skipping).is_some());
        assert_eq!(unprefixed(&h.ui, BOOT_SCREEN, &[]), [""; 0]);
        h.screens.input(&mut h.ui).confirm();
        h.frame();
        assert!(h.screens.take_menu_requests().is_empty());
    }
}
