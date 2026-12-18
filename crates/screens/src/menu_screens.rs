//! The engine's main menu and pause menu (ENG-UI, Default screens, Main menu and pause menu):
//! continue with the newest save of any playthrough, new game, load, settings, mods, and quit;
//! resume, save where the game's function allows it, load, settings, quit to the main menu,
//! and quit the game, which ask for confirmation while progress is unsaved. The menus open
//! the other default screens themselves and leave the state changes to the facade, which
//! carries out their [`MenuRequest`]s. The close confirmation is the screen a game's close
//! handler may open (ENG-PLAT, OS events). The crash notice tells the player that a report
//! from an earlier run exists (ENG-DIAG-005). Text is shown by its text key in the current
//! language (ENG-LOC-001).

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use mudwright_ecs::World;
use mudwright_platform::ActionSetId;
use mudwright_ui::{Decl, Key, Length, Screen, WidgetId};

use crate::mod_list_screen::ModListEdit;
use crate::save_screen::{LOAD_SCREEN, SAVE_SCREEN, SaveRequest, SaveView};
use crate::settings_screen::SETTINGS_SCREEN;
use crate::stack::{ScreenCx, ScreenDecl, Screens};
use crate::texts::ShownTexts;

/// The main menu's name: the Main menu state's screen.
pub const MAIN_MENU_SCREEN: &str = "main_menu";
/// The pause menu's name: a pausing screen opened on top in Play.
pub const PAUSE_MENU_SCREEN: &str = "pause_menu";
/// The name of the screen that asks to confirm quitting with unsaved progress.
pub const QUIT_CONFIRM_SCREEN: &str = "quit_confirm";
/// The name of the screen that asks to confirm a close request: a game's close handler opens
/// it, and it answers with [`MenuRequest::Quit`] or [`MenuRequest::DismissClose`].
pub const CLOSE_CONFIRM_SCREEN: &str = "close_confirm";
/// The name of the mod list screen the main menu's mods button opens (ENG-UI, Mod list).
pub const MOD_LIST_SCREEN: &str = "mods";

/// The name of the notice that a crash or hang report from an earlier run exists, which the
/// facade opens over a run's first main menu (ENG-DIAG-005).
pub const CRASH_NOTICE_SCREEN: &str = "crash_notice";

/// The quit confirmation's question.
pub const UNSAVED_TEXT: &str = "text.menu_unsaved";
/// The close confirmation's question.
pub const CLOSE_TEXT: &str = "text.menu_close";
/// The crash notice's message.
pub const CRASH_NOTICE_TEXT: &str = "text.crash_notice";

const BODY: Key = Key::Name("body");
const BUTTONS: Key = Key::Name("buttons");

/// What a menu asks of the facade, carried out at the end of step 4.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuRequest {
    /// Start a new game: request Loading with no save.
    NewGame,
    /// Unload the world and request Main menu.
    MainMenu,
    /// Request Exit. From the close confirmation, it also answers the close request.
    Quit,
    /// The close confirmation's no: the close request is answered, and the game goes on.
    DismissClose,
    /// Open the editor: request Edit, which only a build with the editor allows.
    Editor,
    /// The boot screen's skip: start without the mods still cooking (ENG-MOD-021).
    SkipMods,
    /// The mod list's change to the stored mod list, for the next start (ENG-UI-040).
    EditModList(ModListEdit),
    /// The crash notice's button: open the folder that holds the crash and hang reports in
    /// the OS's file manager (ENG-DIAG-005).
    OpenCrashReports,
}

/// The game function that decides whether saving is allowed at the moment: `Err` holds the
/// reason's text key, which the pause menu shows beside its disabled save button.
pub type SaveAllowed = Box<dyn Fn(&World) -> Result<(), String>>;

/// What a game adds to the menus.
#[derive(Default)]
pub struct MenuSetup {
    /// Whether saving is allowed; without one, it always is while a world is loaded.
    pub save_allowed: Option<SaveAllowed>,
}

/// A widget of the main menu or the pause menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuWidget {
    /// Main menu: loads the newest save of any playthrough, disabled without one.
    Continue,
    /// Main menu: starts a new game.
    NewGame,
    /// Main menu: opens the mod list.
    Mods,
    /// Main menu: opens the editor, shown only in a build with the editor (ENG-GOAL-017).
    Editor,
    /// Main menu: quits the game.
    Quit,
    /// Pause menu: closes it, its default.
    Resume,
    /// Pause menu: opens the save screen, disabled when the game doesn't allow saving.
    Save,
    /// Pause menu: the reason saving isn't allowed.
    SaveReason,
    /// Pause menu: quits to the main menu.
    MainMenu,
    /// Pause menu: quits the game.
    QuitGame,
    /// Both: opens the load screen.
    Load,
    /// Both: opens the settings screen.
    Settings,
}

impl MenuWidget {
    /// Its ID on the main menu or the pause menu.
    pub fn id(self, screen: &str) -> WidgetId {
        WidgetId::root(screen)
            .child(BODY)
            .child(Key::Name(self.name()))
    }

    fn name(self) -> &'static str {
        match self {
            Self::Continue => "continue",
            Self::NewGame => "new_game",
            Self::Mods => "mods",
            Self::Editor => "editor",
            Self::Quit => "quit",
            Self::Resume => "resume",
            Self::Save => "save",
            Self::SaveReason => "save_reason",
            Self::MainMenu => "main_menu",
            Self::QuitGame => "quit_game",
            Self::Load => "load",
            Self::Settings => "settings",
        }
    }

    /// The text key it shows; the save reason shows the game's.
    pub fn text(self) -> &'static str {
        match self {
            Self::Continue => "text.menu_continue",
            Self::NewGame => "text.menu_new_game",
            Self::Mods => "text.menu_mods",
            Self::Editor => "text.menu_editor",
            Self::Quit | Self::QuitGame => "text.menu_quit",
            Self::Resume => "text.menu_resume",
            Self::Save => "text.menu_save",
            Self::SaveReason => "",
            Self::MainMenu => "text.menu_main_menu",
            Self::Load => "text.menu_load",
            Self::Settings => "text.menu_settings",
        }
    }
}

/// The ID of the quit confirmation's yes button, or of its no button, which has focus first.
pub fn quit_button(yes: bool) -> WidgetId {
    yes_no_button(QUIT_CONFIRM_SCREEN, yes)
}

/// The ID of the close confirmation's yes button, or of its no button, which has focus first.
pub fn close_button(yes: bool) -> WidgetId {
    yes_no_button(CLOSE_CONFIRM_SCREEN, yes)
}

/// The ID of the crash notice's open-folder button, or of its close button, which has focus
/// first.
pub fn crash_notice_button(open: bool) -> WidgetId {
    let buttons = WidgetId::root(CRASH_NOTICE_SCREEN)
        .child(BODY)
        .child(BUTTONS);
    buttons.child(Key::Name(if open { "open" } else { "close" }))
}

fn yes_no_button(screen: &str, yes: bool) -> WidgetId {
    let buttons = WidgetId::root(screen).child(BODY).child(BUTTONS);
    buttons.child(Key::Name(if yes { "yes" } else { "no" }))
}

/// Registers the main menu, the pause menu, the quit confirmation, the pausing close
/// confirmation, and the crash notice, enabling `sets`; registering them again replaces them.
pub fn register_menu_screens(screens: &mut Screens, sets: &[ActionSetId], setup: MenuSetup) {
    let decl = ScreenDecl::modal().sets(sets.to_vec());
    let pending = Rc::new(RefCell::new(None));
    screens.register(MAIN_MENU_SCREEN, decl.clone(), MainMenu);
    let pause = PauseMenu {
        save_allowed: setup.save_allowed,
        pending: Rc::clone(&pending),
    };
    screens.register(PAUSE_MENU_SCREEN, decl.clone().pausing(), pause);
    screens.register(QUIT_CONFIRM_SCREEN, decl.clone(), QuitConfirm { pending });
    screens.register(CRASH_NOTICE_SCREEN, decl.clone(), CrashNotice);
    screens.register(CLOSE_CONFIRM_SCREEN, decl.pausing(), CloseConfirm);
}

/// The newest valid save of any playthrough, by the real date it was made.
fn newest(view: &SaveView) -> Option<&Path> {
    view.entries
        .iter()
        .filter_map(|e| Some((e.listing.as_ref().ok()?.made_at, &*e.path)))
        .max_by_key(|&(made_at, _)| made_at)
        .map(|(_, path)| path)
}

fn button(s: &mut Screen<'_>, t: ShownTexts<'_>, widget: MenuWidget, disabled: bool) -> bool {
    let decl = Decl::new()
        .key(Key::Name(widget.name()))
        .width(Length::Units(480.0))
        .disabled(disabled);
    let decl = if widget == MenuWidget::Resume {
        decl.default_focus()
    } else {
        decl
    };
    s.text_button(decl, &t.engine(widget.text())).activated
}

fn body(s: &mut Screen<'_>, f: impl FnOnce(&mut Screen<'_>)) {
    s.panel(Decl::new().key(BODY).style("box").gap(16.0), f);
}

/// The main menu. The state's screen: back doesn't close it.
struct MainMenu;

impl crate::stack::ScreenCode for MainMenu {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, s: &mut Screen<'_>) {
        cx.handle_back();
        if cx.opened() {
            cx.request_save(SaveRequest::List);
        }
        let newest = cx.saves().and_then(newest).map(Path::to_owned);
        let mut chosen = None;
        let t = cx.texts();
        let editor = cx.editor();
        body(s, |s| {
            let buttons = [
                (MenuWidget::Continue, newest.is_none()),
                (MenuWidget::NewGame, false),
                (MenuWidget::Load, false),
                (MenuWidget::Settings, false),
                (MenuWidget::Mods, false),
                (MenuWidget::Editor, false),
                (MenuWidget::Quit, false),
            ];
            let shown = buttons
                .into_iter()
                .filter(|&(widget, _)| editor || widget != MenuWidget::Editor);
            for (widget, disabled) in shown {
                if button(s, t, widget, disabled) {
                    chosen = Some(widget);
                }
            }
        });
        match chosen {
            // The load screen follows the save check, loading a save whose mods match and
            // naming those that differ before it loads (ENG-UI, Save and load).
            Some(MenuWidget::Continue) => {
                if let Some(path) = newest {
                    cx.request_save(SaveRequest::Check(path));
                    cx.open(LOAD_SCREEN);
                }
            }
            Some(MenuWidget::NewGame) => cx.request_menu(MenuRequest::NewGame),
            Some(MenuWidget::Load) => cx.open(LOAD_SCREEN),
            Some(MenuWidget::Settings) => cx.open(SETTINGS_SCREEN),
            Some(MenuWidget::Mods) => cx.open(MOD_LIST_SCREEN),
            Some(MenuWidget::Editor) => cx.request_menu(MenuRequest::Editor),
            Some(MenuWidget::Quit) => cx.request_menu(MenuRequest::Quit),
            _ => {}
        }
    }
}

/// The pause menu. Back closes it, as resume does.
struct PauseMenu {
    save_allowed: Option<SaveAllowed>,
    /// The quit waiting for the confirmation's answer.
    pending: Rc<RefCell<Option<MenuRequest>>>,
}

impl crate::stack::ScreenCode for PauseMenu {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, s: &mut Screen<'_>) {
        let allowed = match (cx.world(), &self.save_allowed) {
            (None, _) => Err(None),
            (Some(_), None) => Ok(()),
            (Some(world), Some(f)) => f(world).map_err(Some),
        };
        let mut chosen = None;
        let t = cx.texts();
        body(s, |s| {
            for widget in [MenuWidget::Resume, MenuWidget::Save] {
                if button(s, t, widget, widget == MenuWidget::Save && allowed.is_err()) {
                    chosen = Some(widget);
                }
            }
            if let Err(Some(reason)) = &allowed {
                s.label(
                    Decl::new().key(Key::Name("save_reason")),
                    &t.content(reason),
                );
            }
            for widget in [
                MenuWidget::Load,
                MenuWidget::Settings,
                MenuWidget::MainMenu,
                MenuWidget::QuitGame,
            ] {
                if button(s, t, widget, false) {
                    chosen = Some(widget);
                }
            }
        });
        let quit = match chosen {
            Some(MenuWidget::Resume) => {
                cx.close(PAUSE_MENU_SCREEN);
                return;
            }
            Some(MenuWidget::Save) => {
                cx.open(SAVE_SCREEN);
                return;
            }
            Some(MenuWidget::Load) => {
                cx.open(LOAD_SCREEN);
                return;
            }
            Some(MenuWidget::Settings) => {
                cx.open(SETTINGS_SCREEN);
                return;
            }
            Some(MenuWidget::MainMenu) => MenuRequest::MainMenu,
            Some(MenuWidget::QuitGame) => MenuRequest::Quit,
            _ => return,
        };
        if cx.saves().is_some_and(|v| v.unsaved) {
            *self.pending.borrow_mut() = Some(quit);
            cx.open(QUIT_CONFIRM_SCREEN);
        } else {
            cx.request_menu(quit);
        }
    }
}

/// The confirmation of quitting with unsaved progress: the question, yes, and no. No has
/// focus first, and back answers no too.
struct QuitConfirm {
    pending: Rc<RefCell<Option<MenuRequest>>>,
}

impl crate::stack::ScreenCode for QuitConfirm {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, s: &mut Screen<'_>) {
        if self.pending.borrow().is_none() {
            cx.close(QUIT_CONFIRM_SCREEN);
            return;
        }
        if let Some(yes) = yes_no(cx, s, UNSAVED_TEXT) {
            let pending = self.pending.borrow_mut().take();
            if let (true, Some(request)) = (yes, pending) {
                cx.request_menu(request);
            }
            cx.close(QUIT_CONFIRM_SCREEN);
        }
    }
}

/// The confirmation of a close request: the question, yes, and no. No has focus first, and
/// back answers no too.
struct CloseConfirm;

impl crate::stack::ScreenCode for CloseConfirm {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, s: &mut Screen<'_>) {
        if let Some(yes) = yes_no(cx, s, CLOSE_TEXT) {
            cx.request_menu(if yes {
                MenuRequest::Quit
            } else {
                MenuRequest::DismissClose
            });
            cx.close(CLOSE_CONFIRM_SCREEN);
        }
    }
}

/// The notice that a report from an earlier run exists: the message, open folder, and close.
/// Close has focus first, so confirming blindly starts no file manager; back closes it too.
struct CrashNotice;

impl crate::stack::ScreenCode for CrashNotice {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, s: &mut Screen<'_>) {
        cx.handle_back();
        if cx.back() {
            cx.close(CRASH_NOTICE_SCREEN);
            return;
        }
        let mut open = None;
        let t = cx.texts();
        body(s, |s| {
            s.label(Decl::new().style("heading"), &t.engine(CRASH_NOTICE_TEXT));
            s.panel(Decl::new().key(BUTTONS).row().gap(16.0), |s| {
                let folder = Decl::new().key(Key::Name("open"));
                if s.text_button(folder, &t.engine("text.crash_open_folder"))
                    .activated
                {
                    open = Some(true);
                }
                let close = Decl::new().key(Key::Name("close")).default_focus();
                if s.text_button(close, &t.engine("text.crash_close"))
                    .activated
                {
                    open = Some(false);
                }
            });
        });
        if let Some(open) = open {
            if open {
                cx.request_menu(MenuRequest::OpenCrashReports);
            }
            cx.close(CRASH_NOTICE_SCREEN);
        }
    }
}

/// A question with yes and no, no focused first, and back answering no: the answer, if given
/// this frame.
fn yes_no(cx: &mut ScreenCx<'_>, s: &mut Screen<'_>, question: &str) -> Option<bool> {
    cx.handle_back();
    if cx.back() {
        return Some(false);
    }
    let mut answer = None;
    let t = cx.texts();
    body(s, |s| {
        s.label(Decl::new().style("heading"), &t.engine(question));
        s.panel(Decl::new().key(BUTTONS).row().gap(16.0), |s| {
            let yes = Decl::new().key(Key::Name("yes"));
            if s.text_button(yes, &t.engine("text.menu_yes")).activated {
                answer = Some(true);
            }
            // No is the default, so confirming blindly loses no progress.
            let no = Decl::new().key(Key::Name("no")).default_focus();
            if s.text_button(no, &t.engine("text.menu_no")).activated {
                answer = Some(false);
            }
        });
    });
    answer
}

#[cfg(test)]
mod tests;
