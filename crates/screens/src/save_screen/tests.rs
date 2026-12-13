//! The save and load screens on a save store in a temporary directory, with their save
//! requests carried out at the end of each frame as the facade does.

use std::sync::atomic::{AtomicU32, Ordering};

use mudwright_core::serial::FieldType;
use mudwright_ui::{Ui, Viewport};
use mudwright_world::{
    BuildInfo, SaveFile, SaveStore, SchemaCategory, SchemaEntry, encode_save, new_playthrough,
};

use super::*;
use crate::settings::Settings;
use crate::stack::{StateClass, Views};
use crate::texts::tests::in_english;
use crate::texts::tests::{TestTexts, en, unprefixed};

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-save-screen-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn build() -> BuildInfo {
    BuildInfo {
        game_id: "testgame".to_owned(),
        save_version: 1,
        oldest_supported: 1,
    }
}

fn file(p: Playthrough, kind: SaveKind, made_at: u64, place: &str) -> SaveFile {
    SaveFile {
        game_id: "testgame".to_owned(),
        save_version: 1,
        listing: Listing {
            playthrough: p,
            kind,
            sequence: 0,
            made_at,
            played: 3720,
            build: "0.1.0".to_owned(),
            game_value: place.as_bytes().to_vec(),
            thumbnail: None,
        },
        mods: Vec::new(),
        schema: vec![SchemaEntry {
            category: SchemaCategory::Resource,
            name: "clock".to_owned(),
            ty: FieldType::U64,
        }],
        body: b"state".to_vec(),
    }
}

struct Harness {
    screens: Screens,
    ui: Ui,
    settings: Settings<()>,
    store: SaveStore,
    view: SaveView,
    /// Every save request, in order.
    requests: Vec<SaveRequest>,
    _dir: Dir,
    texts: TestTexts,
}

impl Harness {
    /// The screens with one game line: the place the game keeps in its listing value.
    fn new() -> Self {
        let dir = Dir::new();
        let place: ListingText =
            Box::new(|l, t| t.content(&String::from_utf8_lossy(&l.game_value)));
        let mut screens = Screens::new();
        let setup = SaveScreenSetup { lines: vec![place] };
        register_save_screens(&mut screens, ScreenDecl::modal(), setup);
        Self {
            texts: TestTexts::new(),
            screens,
            ui: Ui::new(),
            settings: Settings::new(),
            store: SaveStore::new(&dir.0, build(), 3),
            view: SaveView::default(),
            requests: Vec::new(),
            _dir: dir,
        }
    }

    fn write(&self, p: Playthrough, slot: Slot, kind: SaveKind, made_at: u64) -> PathBuf {
        let mut f = file(p, kind, made_at, &format!("place {made_at}"));
        self.store
            .write(&slot, &mut f, &mut |_| {}, None)
            .unwrap()
            .0
    }

    /// Step 4 of one frame, then the save requests carried out as the facade does; a check
    /// stays running until a test gives it an outcome.
    fn frame(&mut self) {
        self.ui.begin_frame(Viewport::new(1920, 1080));
        let views = Views::new(&self.settings)
            .with_texts(&self.texts)
            .with_saves(&self.view);
        self.screens.declare(&mut self.ui, views);
        self.ui.end_frame();
        self.screens.end_update(StateClass::Paused, false);
        for request in self.screens.take_save_requests() {
            match &request {
                SaveRequest::List => self.view.entries = self.store.list(),
                SaveRequest::Delete(path) => self.store.delete(path).unwrap(),
                SaveRequest::Check(path) => {
                    let path = path.clone();
                    self.view.check = Some(SaveCheck {
                        path,
                        outcome: None,
                    });
                }
                SaveRequest::Release => self.view.check = None,
                SaveRequest::Save(_) | SaveRequest::Load => {}
            }
            self.requests.push(request);
        }
    }

    /// Opens a screen: declared in the second frame, which asks for the list, and showing
    /// it from the third.
    fn open(&mut self, screen: &str) {
        self.screens.open(screen);
        self.frame();
        self.frame();
        self.frame();
    }

    /// Focuses a widget of the screen holding input focus and confirms it, then a frame.
    fn press(&mut self, id: WidgetId) {
        let holder = self.screens.focus_holder().unwrap().to_owned();
        assert!(self.ui.set_focus(&holder, id), "{id:?} isn't shown");
        self.screens.input(&mut self.ui).confirm();
        self.frame();
    }

    /// Answers the confirmation, which opened in the latest frame.
    fn answer(&mut self, yes: bool) {
        self.frame();
        self.press(confirm_button(yes));
        assert!(!self.screens.is_open(SAVES_CONFIRM_SCREEN));
    }

    fn text(&self, screen: &str, id: WidgetId) -> Option<&str> {
        self.ui.text(screen, id)
    }

    fn top(&self, screen: &str, id: WidgetId) -> f32 {
        self.ui.rect(screen, id).unwrap().min.y
    }

    fn count(&self, f: impl Fn(&SaveRequest) -> bool) -> usize {
        self.requests.iter().filter(|r| f(r)).count()
    }

    /// The confirmation's lines: each text key and value.
    fn lines(&self) -> Vec<(String, String)> {
        (0..)
            .map_while(|n| {
                let (what, value) = confirm_line(n);
                let what = self.text(SAVES_CONFIRM_SCREEN, what)?;
                let value = self.text(SAVES_CONFIRM_SCREEN, value)?;
                Some((what.to_owned(), value.to_owned()))
            })
            .collect()
    }
}

/// The ENG-SAVE-063 test files beside one valid save, and a temporary file.
fn invalid_files(h: &Harness) -> Vec<PathBuf> {
    let p = new_playthrough();
    let good = h.write(p, Slot::NewManual, SaveKind::Manual, 1);
    let bytes = std::fs::read(&good).unwrap();
    let folder = good.parent().unwrap();
    let mut header = bytes.clone();
    header[20] ^= 1;
    std::fs::write(folder.join("manual-7"), &header).unwrap();
    let mut listing = bytes;
    listing[60] ^= 1;
    std::fs::write(folder.join("manual-8"), &listing).unwrap();
    let mut newer = file(p, SaveKind::Manual, 1, "");
    newer.save_version = 9;
    std::fs::write(folder.join("manual-9"), encode_save(&newer).0).unwrap();
    let mut other = file(p, SaveKind::Manual, 1, "");
    other.game_id = "othergame".to_owned();
    std::fs::write(folder.join("manual-10"), encode_save(&other).0).unwrap();
    std::fs::write(folder.join("quick.tmp"), b"half a save").unwrap();
    ["manual-7", "manual-8", "manual-9", "manual-10"]
        .map(|n| folder.join(n))
        .to_vec()
}

// req: ENG-UI-034
#[test]
fn an_invalid_save_shows_its_reason_and_offers_only_deleting_it() {
    let mut h = Harness::new();
    let invalid = invalid_files(&h);
    let tmp = invalid[0].with_file_name("quick.tmp");
    h.open(LOAD_SCREEN);
    assert_eq!(h.requests, [SaveRequest::List], "listed when it opened");
    assert!(
        h.ui.rect(LOAD_SCREEN, save_part(LOAD_SCREEN, &tmp, SavePart::Button))
            .is_none()
    );
    for path in &invalid {
        let reason = h.store.list().into_iter().find(|e| &e.path == path);
        let reason = reason.unwrap().listing.unwrap_err();
        let part = |part| save_part(LOAD_SCREEN, path, part);
        assert_eq!(
            h.text(LOAD_SCREEN, part(SavePart::Reason)),
            Some(en(problem_text(reason.problem)))
        );
        assert_eq!(
            h.text(LOAD_SCREEN, part(SavePart::Invalid)),
            Some(en(INVALID_TEXT))
        );
        let name = path.file_name().unwrap().to_str().unwrap();
        assert_eq!(h.text(LOAD_SCREEN, part(SavePart::Button)), Some(name));
        assert!(h.ui.rect(LOAD_SCREEN, part(SavePart::Date)).is_none());
    }
    // Confirm on each offers its deletion, which yes carries out.
    for path in &invalid {
        h.press(save_part(LOAD_SCREEN, path, SavePart::Button));
        h.frame();
        assert!(h.screens.is_open(SAVES_CONFIRM_SCREEN));
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        assert_eq!(h.lines(), [(en(FILE_TEXT).to_owned(), name)]);
        h.answer(true);
        assert!(!path.exists());
        h.frame();
        let row = save_part(LOAD_SCREEN, path, SavePart::Button);
        assert!(h.ui.rect(LOAD_SCREEN, row).is_none(), "gone from the list");
    }
    assert_eq!(h.count(|r| matches!(r, SaveRequest::Check(_))), 0);
    assert_eq!(h.count(|r| matches!(r, SaveRequest::Delete(_))), 4);
    assert_eq!(h.store.list().len(), 1);

    // On the save screen too, an invalid file offers only its deletion, and no keeps it.
    let bad = invalid[0].with_file_name("manual-11");
    std::fs::write(&bad, b"not a save").unwrap();
    h.screens.close(LOAD_SCREEN);
    h.frame();
    h.open(SAVE_SCREEN);
    h.press(save_part(SAVE_SCREEN, &bad, SavePart::Button));
    h.answer(false);
    assert!(bad.exists());
    assert_eq!(h.count(|r| matches!(r, SaveRequest::Save(_))), 0);
}

#[test]
fn the_current_playthroughs_saves_come_first_and_others_below_newest_first() {
    let mut h = Harness::new();
    let (p, q, r) = (new_playthrough(), new_playthrough(), new_playthrough());
    let p_manual = h.write(p, Slot::NewManual, SaveKind::Manual, 10);
    let p_quick = h.write(p, Slot::Quick, SaveKind::Quick, 20);
    let q_auto = h.write(q, Slot::Auto, SaveKind::Auto, 50);
    let r_manual = h.write(r, Slot::NewManual, SaveKind::Manual, 80);
    h.view.playthrough = Some(p);
    h.open(LOAD_SCREEN);
    let button = |path: &PathBuf| save_part(LOAD_SCREEN, path, SavePart::Button);
    let tops: Vec<f32> = [&p_quick, &p_manual]
        .into_iter()
        .map(|path| h.top(LOAD_SCREEN, button(path)))
        .chain([h.top(LOAD_SCREEN, SaveWidget::Others.id(LOAD_SCREEN))])
        .chain([&r_manual, &q_auto].map(|path| h.top(LOAD_SCREEN, button(path))))
        .collect();
    assert!(tops.is_sorted_by(|a, b| a < b), "{tops:?}");
    let part = |path, part| save_part(LOAD_SCREEN, path, part);
    let text = |id| h.text(LOAD_SCREEN, id);
    assert_eq!(
        text(part(&q_auto, SavePart::Button)),
        Some(en(kind_key(SaveKind::Auto)))
    );
    assert_eq!(text(part(&q_auto, SavePart::Line(0))), Some("place 50"));
    assert_eq!(text(part(&q_auto, SavePart::Played)), Some("1:02"));
    assert_eq!(
        text(part(&q_auto, SavePart::Date)),
        Some("1970-01-01 00:00")
    );

    // A save made while the screen is closed shows when it opens again.
    h.screens.close(LOAD_SCREEN);
    h.frame();
    let later = h.write(p, Slot::NewManual, SaveKind::Manual, 90);
    h.open(LOAD_SCREEN);
    assert!(h.top(LOAD_SCREEN, button(&later)) < h.top(LOAD_SCREEN, button(&p_quick)));

    // In the main menu no playthrough is current, so there is no heading.
    h.view.playthrough = None;
    h.frame();
    assert!(
        h.ui.rect(LOAD_SCREEN, SaveWidget::Others.id(LOAD_SCREEN))
            .is_none()
    );
    assert!(h.top(LOAD_SCREEN, button(&later)) < h.top(LOAD_SCREEN, button(&q_auto)));
}

#[test]
fn choosing_a_save_starts_its_check_and_loads_it_once_when_the_mods_match() {
    let mut h = Harness::new();
    let p = new_playthrough();
    let a = h.write(p, Slot::NewManual, SaveKind::Manual, 1);
    let b = h.write(p, Slot::NewManual, SaveKind::Manual, 2);
    h.open(LOAD_SCREEN);
    h.press(save_part(LOAD_SCREEN, &a, SavePart::Button));
    assert_eq!(h.requests.last(), Some(&SaveRequest::Check(a.clone())));
    h.frame();
    let status = SaveWidget::Status.id(LOAD_SCREEN);
    assert_eq!(h.text(LOAD_SCREEN, status), Some(en(CHECKING_TEXT)));
    // While it runs, no other save can be chosen.
    h.press(save_part(LOAD_SCREEN, &b, SavePart::Button));
    assert_eq!(h.count(|r| matches!(r, SaveRequest::Check(_))), 1);

    h.view.check.as_mut().unwrap().outcome = Some(Ok(ModChanges::default()));
    h.frame();
    h.frame();
    assert_eq!(h.count(|r| *r == SaveRequest::Load), 1, "loaded once");
    assert!(!h.screens.is_open(SAVES_CONFIRM_SCREEN));
}

// req: ENG-GOAL-022
#[test]
fn a_load_with_other_mods_names_each_difference_and_asks_before_loading() {
    let named = |id: &str| vec![id.to_owned()];
    let cases = [
        (
            ModChanges {
                removed: named("a"),
                ..ModChanges::default()
            },
            vec![(MOD_REMOVED_TEXT, "a")],
        ),
        (
            ModChanges {
                added: named("c"),
                ..ModChanges::default()
            },
            vec![(MOD_ADDED_TEXT, "c")],
        ),
        (
            ModChanges {
                reordered: vec!["a".to_owned(), "b".to_owned()],
                ..ModChanges::default()
            },
            vec![(MOD_MOVED_TEXT, "a"), (MOD_MOVED_TEXT, "b")],
        ),
    ];
    for (n, (mods, lines)) in cases.into_iter().enumerate() {
        let mut h = Harness::new();
        let save = h.write(new_playthrough(), Slot::NewManual, SaveKind::Manual, 1);
        h.open(LOAD_SCREEN);
        h.press(save_part(LOAD_SCREEN, &save, SavePart::Button));
        h.view.check.as_mut().unwrap().outcome = Some(Ok(mods));
        h.frame();
        h.frame();
        assert!(h.screens.is_open(SAVES_CONFIRM_SCREEN));
        assert_eq!(h.count(|r| *r == SaveRequest::Load), 0, "asks first");
        let lines: Vec<(String, String)> = lines
            .into_iter()
            .map(|(what, value)| (en(what).to_owned(), value.to_owned()))
            .collect();
        assert_eq!(h.lines(), lines);
        let yes = n != 1;
        h.press(confirm_button(yes));
        if yes {
            assert_eq!(h.requests.last(), Some(&SaveRequest::Load));
        } else {
            // No frees the checked save, and the save can be chosen again.
            assert_eq!(h.requests.last(), Some(&SaveRequest::Release));
            assert!(h.view.check.is_none());
            h.frame();
            h.press(save_part(LOAD_SCREEN, &save, SavePart::Button));
            assert_eq!(h.count(|r| matches!(r, SaveRequest::Check(_))), 2);
        }
    }
}

#[test]
fn a_failed_check_shows_its_reason_and_is_released() {
    let mut h = Harness::new();
    let save = h.write(new_playthrough(), Slot::NewManual, SaveKind::Manual, 1);
    h.open(LOAD_SCREEN);
    h.press(save_part(LOAD_SCREEN, &save, SavePart::Button));
    let reason = SaveError::new(SaveProblem::MigrationFailed, "the step `v2` failed");
    h.view.check.as_mut().unwrap().outcome = Some(Err(reason));
    h.frame();
    assert_eq!(h.requests.last(), Some(&SaveRequest::Release));
    h.frame();
    let text = |w: SaveWidget| h.text(LOAD_SCREEN, w.id(LOAD_SCREEN));
    assert_eq!(text(SaveWidget::Status), Some(en(FAILED_TEXT)));
    assert_eq!(
        text(SaveWidget::Failure),
        Some(en("text.saves_migration_failed"))
    );
    assert_eq!(h.count(|r| *r == SaveRequest::Load), 0);
}

#[test]
fn the_save_screen_creates_a_new_manual_save_or_replaces_one_of_this_playthrough() {
    let mut h = Harness::new();
    let (p, q) = (new_playthrough(), new_playthrough());
    let mine = h.write(p, Slot::NewManual, SaveKind::Manual, 1);
    let quick = h.write(p, Slot::Quick, SaveKind::Quick, 2);
    let other = h.write(q, Slot::NewManual, SaveKind::Manual, 3);
    h.view.playthrough = Some(p);
    h.open(SAVE_SCREEN);
    // A quicksave and another playthrough's save can't be replaced.
    for path in [&quick, &other] {
        h.press(save_part(SAVE_SCREEN, path, SavePart::Button));
        h.frame();
        assert!(!h.screens.is_open(SAVES_CONFIRM_SCREEN));
    }
    h.press(save_part(SAVE_SCREEN, &mine, SavePart::Button));
    h.frame();
    assert_eq!(
        h.lines(),
        [(en(FILE_TEXT).to_owned(), "manual-1".to_owned())]
    );
    h.answer(true);
    let name = "manual-1".to_owned();
    assert_eq!(
        h.requests.last(),
        Some(&SaveRequest::Save(Slot::Manual(name)))
    );
    assert!(!h.screens.is_open(SAVE_SCREEN));

    h.open(SAVE_SCREEN);
    h.press(SaveWidget::New.id(SAVE_SCREEN));
    assert_eq!(h.requests.last(), Some(&SaveRequest::Save(Slot::NewManual)));
    assert!(!h.screens.is_open(SAVE_SCREEN));
    assert_eq!(h.count(|r| matches!(r, SaveRequest::Save(_))), 2);
}

#[test]
fn back_on_the_confirmation_answers_no() {
    let mut h = Harness::new();
    let save = h.write(new_playthrough(), Slot::NewManual, SaveKind::Manual, 1);
    h.open(LOAD_SCREEN);
    h.press(save_part(LOAD_SCREEN, &save, SavePart::Button));
    let mods = ModChanges {
        updated: vec![("b".to_owned(), "1".to_owned(), "2".to_owned())],
        ..ModChanges::default()
    };
    h.view.check.as_mut().unwrap().outcome = Some(Ok(mods));
    h.frame();
    h.frame();
    assert_eq!(
        h.lines(),
        [(en(MOD_UPDATED_TEXT).to_owned(), "b 1 -> 2".to_owned())]
    );
    assert_eq!(
        h.ui.focused(SAVES_CONFIRM_SCREEN),
        Some(confirm_button(false))
    );
    h.screens.input(&mut h.ui).back();
    h.frame();
    h.frame();
    assert_eq!(h.requests.last(), Some(&SaveRequest::Release));
    assert!(!h.screens.is_open(SAVES_CONFIRM_SCREEN));
    assert!(h.screens.is_open(LOAD_SCREEN));
}

#[test]
fn dates_and_play_times_read_as_rows_show_them() {
    in_english(|t| {
        assert_eq!(date_text(t, 0), "1970-01-01 00:00");
        // 2000-03-01 is day 11017, after a century's leap day.
        assert_eq!(
            date_text(t, 11_017 * 86_400 + 13 * 3600 + 5 * 60),
            "2000-03-01 13:05"
        );
        assert_eq!(date_text(t, 11_016 * 86_400), "2000-02-29 00:00");
        assert_eq!(played_text(t, 0), "0:00");
        assert_eq!(played_text(t, 36 * 3600 + 59 * 60 + 59), "36:59");
    });
}

// req: ENG-LOC-001
#[test]
fn in_a_language_that_prefixes_every_message_the_save_screens_show_only_messages() {
    let mut h = Harness::new();
    // The game's line shows its own message for the place its value names.
    let places = [
        ("place 1", "Mill"),
        ("place 2", "Ford"),
        ("place 3", "Keep"),
    ];
    h.texts = TestTexts::prefixed(&places);
    let (p, q) = (new_playthrough(), new_playthrough());
    let mine = h.write(p, Slot::NewManual, SaveKind::Manual, 1);
    h.write(p, Slot::Quick, SaveKind::Quick, 2);
    h.write(q, Slot::Auto, SaveKind::Auto, 3);
    h.view.playthrough = Some(p);
    h.open(SAVE_SCREEN);
    assert_eq!(unprefixed(&h.ui, SAVE_SCREEN, &[]), [""; 0]);
    // A save's name isn't a message (ENG-LOC-001).
    h.press(save_part(SAVE_SCREEN, &mine, SavePart::Button));
    h.frame();
    assert_eq!(
        unprefixed(&h.ui, SAVES_CONFIRM_SCREEN, &["manual-1"]),
        [""; 0]
    );
    h.answer(false);

    // Invalid files show their reasons as messages beside their file names.
    let invalid = invalid_files(&h);
    let names: Vec<&str> = invalid
        .iter()
        .map(|p| p.file_name().unwrap().to_str().unwrap())
        .collect();
    h.open(LOAD_SCREEN);
    assert_eq!(unprefixed(&h.ui, LOAD_SCREEN, &names), [""; 0]);
    let reason = save_part(LOAD_SCREEN, &invalid[2], SavePart::Reason);
    assert_eq!(
        h.text(LOAD_SCREEN, reason),
        Some("@This save comes from a newer version of the game.")
    );
    h.press(save_part(LOAD_SCREEN, &mine, SavePart::Button));
    assert_eq!(unprefixed(&h.ui, LOAD_SCREEN, &names), [""; 0]);
    // Mod names aren't messages; versions shown beside them are inside one.
    let mods = ModChanges {
        added: vec!["c".to_owned()],
        updated: vec![("b".to_owned(), "1".to_owned(), "2".to_owned())],
        ..ModChanges::default()
    };
    h.view.check.as_mut().unwrap().outcome = Some(Ok(mods));
    h.frame();
    h.frame();
    assert_eq!(unprefixed(&h.ui, SAVES_CONFIRM_SCREEN, &["c"]), [""; 0]);
    // A failed check's reason is a message too.
    h.answer(false);
    h.frame();
    h.press(save_part(LOAD_SCREEN, &mine, SavePart::Button));
    let reason = SaveError::damaged("file block 2 of the save fails its checksum");
    h.view.check.as_mut().unwrap().outcome = Some(Err(reason));
    h.frame();
    h.frame();
    assert_eq!(
        h.text(LOAD_SCREEN, SaveWidget::Failure.id(LOAD_SCREEN)),
        Some("@The save is damaged.")
    );
    assert_eq!(unprefixed(&h.ui, LOAD_SCREEN, &names), [""; 0]);
}
