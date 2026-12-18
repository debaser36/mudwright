//! The main menu and the pause menu over the save and load screens, with their requests
//! carried out at the end of each frame as the facade does.

use std::path::PathBuf;

use mudwright_ui::{Ui, Viewport};
use mudwright_world::{Listing, ModChanges, SaveEntry, SaveKind};

use super::*;
use crate::save_screen::{
    SAVES_CONFIRM_SCREEN, SaveCheck, SaveScreenSetup, confirm_button, register_save_screens,
};
use crate::settings::Settings;
use crate::stack::{Pause, StateClass, Views};
use crate::texts::tests::{TestTexts, unprefixed};

struct Harness {
    screens: Screens,
    ui: Ui,
    settings: Settings<()>,
    view: SaveView,
    world: Option<World>,
    state: StateClass,
    saves: Vec<SaveRequest>,
    menus: Vec<MenuRequest>,
    pauses: Vec<Pause>,
    /// The messages shown; without them, the keys.
    texts: Option<TestTexts>,
    /// Whether the build has the editor.
    editor: bool,
}

impl Harness {
    fn new(setup: MenuSetup) -> Self {
        let mut screens = Screens::new();
        register_menu_screens(&mut screens, &[], setup);
        register_save_screens(
            &mut screens,
            ScreenDecl::modal(),
            SaveScreenSetup::default(),
        );
        Self {
            screens,
            ui: Ui::new(),
            settings: Settings::new(),
            view: SaveView::default(),
            world: None,
            state: StateClass::Other,
            saves: Vec::new(),
            menus: Vec::new(),
            pauses: Vec::new(),
            texts: None,
            editor: false,
        }
    }

    /// The main menu as the Main menu state's screen, showing from the second frame.
    fn main_menu(entries: Vec<SaveEntry>) -> Self {
        let mut h = Self::new(MenuSetup::default());
        h.view.entries = entries;
        h.screens
            .set_state(&[MAIN_MENU_SCREEN.to_owned()], false, false);
        h.frame();
        h.frame();
        h
    }

    /// The pause menu opened in Play over a loaded world, declared in the second frame.
    fn paused(setup: MenuSetup) -> Self {
        let mut h = Self::new(setup);
        h.world = Some(World::new());
        h.state = StateClass::Play;
        h.screens.open(PAUSE_MENU_SCREEN);
        h.frame();
        h.frame();
        h
    }

    /// Step 4 of one frame, then the requests taken as the facade does; a pause the screens
    /// request enters Paused.
    fn frame(&mut self) {
        self.ui.begin_frame(Viewport::new(1920, 1080));
        let mut views = Views::new(&self.settings)
            .with_saves(&self.view)
            .with_editor(self.editor);
        if let Some(world) = &self.world {
            views = views.with_world(world);
        }
        if let Some(texts) = &self.texts {
            views = views.with_texts(texts);
        }
        self.screens.declare(&mut self.ui, views);
        self.ui.end_frame();
        let changes = self.screens.end_update(self.state, false);
        if let Some(pause) = changes.pause {
            self.state = match pause {
                Pause::Pause => StateClass::Paused,
                Pause::Resume => StateClass::Play,
            };
            self.pauses.push(pause);
        }
        for request in self.screens.take_save_requests() {
            match &request {
                SaveRequest::Check(path) => {
                    self.view.check = Some(SaveCheck {
                        path: path.clone(),
                        outcome: None,
                    });
                }
                SaveRequest::Release | SaveRequest::Load => self.view.check = None,
                _ => {}
            }
            self.saves.push(request);
        }
        self.menus.extend(self.screens.take_menu_requests());
    }

    /// Focuses a widget of the screen holding input focus and confirms it, then a frame.
    fn press(&mut self, id: WidgetId) {
        let holder = self.screens.focus_holder().unwrap().to_owned();
        assert!(self.ui.set_focus(&holder, id), "{id:?} isn't shown");
        self.screens.input(&mut self.ui).confirm();
        self.frame();
    }

    fn back(&mut self) {
        self.screens.input(&mut self.ui).back();
        self.frame();
    }

    /// Whether continue does nothing: it is disabled.
    fn continue_disabled(&mut self) -> bool {
        let before = self.saves.len();
        self.press(MenuWidget::Continue.id(MAIN_MENU_SCREEN));
        let checked = self.saves[before..]
            .iter()
            .any(|r| matches!(r, SaveRequest::Check(_)));
        if checked {
            self.screens.close(LOAD_SCREEN);
            self.view.check = None;
            self.frame();
        }
        !checked
    }
}

fn entry(name: &str, playthrough: u8, made_at: u64) -> SaveEntry {
    SaveEntry {
        path: PathBuf::from(format!("saves/{name}")),
        listing: Ok(Listing {
            playthrough: [playthrough; 16],
            kind: SaveKind::Manual,
            sequence: made_at,
            made_at,
            played: 60,
            build: "0.1.0".to_owned(),
            game_value: Vec::new(),
            thumbnail: None,
        }),
    }
}

// req: ENG-UI-010
#[test]
fn the_pause_menu_focuses_resume_at_the_end_of_its_first_declaration() {
    let mut h = Harness::new(MenuSetup::default());
    h.world = Some(World::new());
    h.screens.open(PAUSE_MENU_SCREEN);
    h.frame();
    assert_eq!(h.ui.focused(PAUSE_MENU_SCREEN), None, "not declared yet");
    h.frame();
    let resume = MenuWidget::Resume.id(PAUSE_MENU_SCREEN);
    assert_eq!(h.ui.focused(PAUSE_MENU_SCREEN), Some(resume));
    // Again when it is opened again after focus moved.
    assert!(h.ui.set_focus(PAUSE_MENU_SCREEN, MenuWidget::Load.id(PAUSE_MENU_SCREEN)));
    h.press(resume);
    assert!(!h.screens.is_open(PAUSE_MENU_SCREEN));
    h.screens.open(PAUSE_MENU_SCREEN);
    h.frame();
    h.frame();
    assert_eq!(h.ui.focused(PAUSE_MENU_SCREEN), Some(resume));
}

#[test]
fn the_main_menu_shows_its_buttons_and_offers_continue_only_with_a_valid_save() {
    let mut h = Harness::main_menu(Vec::new());
    assert_eq!(h.saves, [SaveRequest::List], "listed when shown");
    for widget in [
        MenuWidget::Continue,
        MenuWidget::NewGame,
        MenuWidget::Load,
        MenuWidget::Settings,
        MenuWidget::Mods,
        MenuWidget::Quit,
    ] {
        let id = widget.id(MAIN_MENU_SCREEN);
        assert_eq!(h.ui.text(MAIN_MENU_SCREEN, id), Some(widget.text()));
    }
    assert!(h.continue_disabled());
    // An invalid file is no save to continue.
    h.view.entries = vec![SaveEntry {
        path: PathBuf::from("saves/manual-1"),
        listing: Err(mudwright_world::SaveError::damaged("damaged")),
    }];
    h.frame();
    assert!(h.continue_disabled());
    h.view.entries.push(entry("manual-2", 1, 5));
    h.frame();
    assert!(!h.continue_disabled());

    // Back leaves the state's screen open; the other buttons open their screens or ask.
    h.back();
    assert!(h.screens.is_open(MAIN_MENU_SCREEN));
    h.press(MenuWidget::NewGame.id(MAIN_MENU_SCREEN));
    h.press(MenuWidget::Quit.id(MAIN_MENU_SCREEN));
    assert_eq!(h.menus, [MenuRequest::NewGame, MenuRequest::Quit]);
    h.press(MenuWidget::Load.id(MAIN_MENU_SCREEN));
    assert_eq!(h.screens.focus_holder(), Some(LOAD_SCREEN));
}

#[test]
fn continue_loads_the_newest_save_of_any_playthrough_through_the_save_check() {
    // The newest is the other playthrough's, though the first has the higher sequence.
    let entries = vec![
        entry("manual-1", 1, 100),
        entry("manual-2", 2, 300),
        entry("manual-3", 1, 200),
    ];
    let mut h = Harness::main_menu(entries);
    h.press(MenuWidget::Continue.id(MAIN_MENU_SCREEN));
    let newest = PathBuf::from("saves/manual-2");
    assert!(h.saves.contains(&SaveRequest::Check(newest.clone())));
    assert_eq!(h.screens.focus_holder(), Some(LOAD_SCREEN));
    // Mods that differ are named on the load screen's confirmation before Loading.
    let changes = ModChanges {
        added: vec!["extra".to_owned()],
        ..ModChanges::default()
    };
    h.view.check = Some(SaveCheck {
        path: newest,
        outcome: Some(Ok(changes)),
    });
    h.frame();
    h.frame();
    assert_eq!(h.screens.focus_holder(), Some(SAVES_CONFIRM_SCREEN));
    h.press(confirm_button(true));
    assert_eq!(h.saves.last(), Some(&SaveRequest::Load));
}

#[test]
fn the_pause_menu_shows_save_disabled_with_the_games_reason() {
    let allowed: SaveAllowed = Box::new(|world: &World| match world.try_resource::<u32>() {
        Some(_) => Err("text.save_in_combat".to_owned()),
        None => Ok(()),
    });
    let mut h = Harness::paused(MenuSetup {
        save_allowed: Some(allowed),
    });
    assert_eq!(h.pauses, [Pause::Pause]);
    let reason = MenuWidget::SaveReason.id(PAUSE_MENU_SCREEN);
    assert!(h.ui.rect(PAUSE_MENU_SCREEN, reason).is_none());
    h.world.as_mut().unwrap().insert_resource(7_u32);
    h.frame();
    let shown = h.ui.text(PAUSE_MENU_SCREEN, reason);
    assert_eq!(shown, Some("text.save_in_combat"));
    // A disabled save opens nothing; an allowed one opens the save screen.
    h.press(MenuWidget::Save.id(PAUSE_MENU_SCREEN));
    assert!(!h.screens.is_open(SAVE_SCREEN));
    h.world.as_mut().unwrap().remove_resource::<u32>();
    h.frame();
    h.press(MenuWidget::Save.id(PAUSE_MENU_SCREEN));
    assert_eq!(h.screens.focus_holder(), Some(SAVE_SCREEN));
    // Back closes the save screen, then the pause menu, which resumes.
    h.back();
    h.back();
    assert!(!h.screens.is_open(PAUSE_MENU_SCREEN));
    assert_eq!(h.pauses, [Pause::Pause, Pause::Resume]);
}

#[test]
fn quitting_with_unsaved_progress_asks_first() {
    let mut h = Harness::paused(MenuSetup::default());
    // Without unsaved progress, quitting to the main menu asks nothing.
    h.press(MenuWidget::MainMenu.id(PAUSE_MENU_SCREEN));
    assert_eq!(h.menus, [MenuRequest::MainMenu]);
    assert!(!h.screens.is_open(QUIT_CONFIRM_SCREEN));

    h.view.unsaved = true;
    for (quit, request) in [
        (MenuWidget::MainMenu, MenuRequest::MainMenu),
        (MenuWidget::QuitGame, MenuRequest::Quit),
    ] {
        h.menus.clear();
        // No and back keep playing; yes quits.
        h.press(quit.id(PAUSE_MENU_SCREEN));
        h.frame();
        assert_eq!(h.screens.focus_holder(), Some(QUIT_CONFIRM_SCREEN));
        let question = h.ui.text(QUIT_CONFIRM_SCREEN, quit_button(false));
        assert_eq!(question, Some("text.menu_no"));
        assert_eq!(
            h.ui.focused(QUIT_CONFIRM_SCREEN),
            Some(quit_button(false)),
            "no has focus first"
        );
        h.press(quit_button(false));
        assert!(!h.screens.is_open(QUIT_CONFIRM_SCREEN));
        h.press(quit.id(PAUSE_MENU_SCREEN));
        h.frame();
        h.back();
        assert!(!h.screens.is_open(QUIT_CONFIRM_SCREEN));
        assert!(h.menus.is_empty());
        h.press(quit.id(PAUSE_MENU_SCREEN));
        h.frame();
        h.press(quit_button(true));
        assert_eq!(h.menus, [request]);
        assert!(h.screens.is_open(PAUSE_MENU_SCREEN));
    }
}

// req: ENG-PLAT-033
#[test]
fn the_close_confirmation_pauses_and_answers_with_quit_or_a_dismissal() {
    let mut h = Harness::main_menu(Vec::new());
    // Over the main menu, and over Play, where it pauses.
    for play in [false, true] {
        if play {
            h = Harness::paused(MenuSetup::default());
            h.screens.close(PAUSE_MENU_SCREEN);
            h.frame();
            h.pauses.clear();
        }
        for (answer, request) in [
            (Some(false), MenuRequest::DismissClose),
            (None, MenuRequest::DismissClose),
            (Some(true), MenuRequest::Quit),
        ] {
            h.menus.clear();
            h.screens.open(CLOSE_CONFIRM_SCREEN);
            h.frame();
            h.frame();
            assert_eq!(h.screens.focus_holder(), Some(CLOSE_CONFIRM_SCREEN));
            assert!(
                h.ui.rect(CLOSE_CONFIRM_SCREEN, close_button(true))
                    .is_some()
            );
            assert_eq!(
                h.ui.focused(CLOSE_CONFIRM_SCREEN),
                Some(close_button(false)),
                "no has focus first"
            );
            // No, back, and yes.
            match answer {
                Some(yes) => h.press(close_button(yes)),
                None => h.back(),
            }
            h.frame();
            assert_eq!(h.menus, [request]);
            assert!(!h.screens.is_open(CLOSE_CONFIRM_SCREEN));
        }
        if play {
            assert_eq!(h.pauses, [Pause::Pause, Pause::Resume].repeat(3));
        }
    }
}

// req: ENG-LOC-001
#[test]
fn in_a_language_that_prefixes_every_message_the_menus_show_only_messages() {
    const REASON: &str = "text.no_saving_here";
    let setup = MenuSetup {
        save_allowed: Some(Box::new(|_| Err(REASON.to_owned()))),
    };
    let mut h = Harness::new(setup);
    h.texts = Some(TestTexts::prefixed(&[(REASON, "Not here")]));
    h.view.entries = vec![entry("a", 1, 10)];
    h.screens
        .set_state(&[MAIN_MENU_SCREEN.to_owned()], false, false);
    h.frame();
    h.frame();
    assert_eq!(unprefixed(&h.ui, MAIN_MENU_SCREEN, &[]), [""; 0]);

    h.screens.set_state(&[], false, false);
    h.world = Some(World::new());
    h.state = StateClass::Play;
    h.screens.open(PAUSE_MENU_SCREEN);
    h.frame();
    h.frame();
    let shown = h.ui.texts(PAUSE_MENU_SCREEN);
    assert!(shown.contains(&"@Not here"), "{shown:?}");
    assert_eq!(unprefixed(&h.ui, PAUSE_MENU_SCREEN, &[]), [""; 0]);

    h.view.unsaved = true;
    h.press(MenuWidget::QuitGame.id(PAUSE_MENU_SCREEN));
    h.frame();
    assert_eq!(unprefixed(&h.ui, QUIT_CONFIRM_SCREEN, &[]), [""; 0]);
    h.back();
    h.screens.open(CLOSE_CONFIRM_SCREEN);
    h.frame();
    h.frame();
    assert_eq!(unprefixed(&h.ui, CLOSE_CONFIRM_SCREEN, &[]), [""; 0]);
}

// req: ENG-GOAL-017
#[test]
fn the_main_menu_offers_the_editor_only_in_a_build_with_it() {
    // Without the editor, the main menu has no editor button, so no input asks for Edit.
    let mut h = Harness::main_menu(Vec::new());
    let editor = MenuWidget::Editor.id(MAIN_MENU_SCREEN);
    assert!(!h.ui.set_focus(MAIN_MENU_SCREEN, editor));
    assert!(h.ui.set_focus(MAIN_MENU_SCREEN, MenuWidget::Mods.id(MAIN_MENU_SCREEN)));

    // With it, the button asks the facade for the editor.
    h.editor = true;
    h.frame();
    h.press(editor);
    assert_eq!(h.menus, [MenuRequest::Editor]);
    assert!(h.screens.is_open(MAIN_MENU_SCREEN));
}

// req: ENG-DIAG-005
#[test]
fn the_crash_notice_over_the_main_menu_holds_focus_and_its_button_asks_for_the_folder() {
    for choice in [Some(true), Some(false), None] {
        let mut h = Harness::main_menu(Vec::new());
        h.screens.open(CRASH_NOTICE_SCREEN);
        h.frame();
        h.frame();
        assert_eq!(h.screens.focus_holder(), Some(CRASH_NOTICE_SCREEN));
        assert!(h.screens.is_open(MAIN_MENU_SCREEN), "the menu waits below");
        let texts = h.ui.texts(CRASH_NOTICE_SCREEN);
        assert_eq!(
            texts,
            [
                CRASH_NOTICE_TEXT,
                "text.crash_open_folder",
                "text.crash_close"
            ]
        );
        assert_eq!(
            h.ui.focused(CRASH_NOTICE_SCREEN),
            Some(crash_notice_button(false)),
            "close has focus first"
        );
        // Open folder, close, and back.
        match choice {
            Some(open) => h.press(crash_notice_button(open)),
            None => h.back(),
        }
        h.frame();
        let expected: &[MenuRequest] = if choice == Some(true) {
            &[MenuRequest::OpenCrashReports]
        } else {
            &[]
        };
        assert_eq!(h.menus, expected);
        assert!(!h.screens.is_open(CRASH_NOTICE_SCREEN));
        assert_eq!(h.screens.focus_holder(), Some(MAIN_MENU_SCREEN));
    }
}

// req: ENG-DIAG-005, ENG-LOC-001
#[test]
fn in_a_language_that_prefixes_every_message_the_crash_notice_shows_only_messages() {
    let mut h = Harness::new(MenuSetup::default());
    h.texts = Some(TestTexts::prefixed(&[]));
    h.screens.open(CRASH_NOTICE_SCREEN);
    h.frame();
    h.frame();
    assert_eq!(unprefixed(&h.ui, CRASH_NOTICE_SCREEN, &[]), [""; 0]);
}
