//! The engine's save and load screens (ENG-UI, Default screens, Save and load): the save list
//! from each file's listing, the current playthrough's saves first and other playthroughs
//! below, an invalid save with its reason that can only be deleted, a new manual save or a
//! replaced one after confirmation, and loading through the save check, which names the mods
//! that differ and asks before Loading is requested. The facade keeps the list and the check
//! in a [`SaveView`] and carries out the screens' [`SaveRequest`]s. Text is shown by its text
//! key in the current language (ENG-LOC-001).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use mudwright_content::{Arg, Number};
use mudwright_ui::{Decl, Key, Length, Screen, WidgetId};
use mudwright_world::{
    Listing, ModChanges, Playthrough, SaveEntry, SaveError, SaveKind, SaveProblem, Slot,
};

use crate::stack::{ScreenCode, ScreenCx, ScreenDecl, Screens};
use crate::texts::ShownTexts;

/// The save screen's name.
pub const SAVE_SCREEN: &str = "save";

/// The load screen's name. Closing it without a [`SaveRequest::Load`] frees the checked save,
/// which the facade does once it finds the screen closed (ENG-SAVE-067).
pub const LOAD_SCREEN: &str = "load";

/// The name of the screen that asks to confirm a deletion, a replacement, or a load with
/// other mods.
pub const SAVES_CONFIRM_SCREEN: &str = "saves_confirm";

/// The text key a row shows beside an invalid save's reason.
pub const INVALID_TEXT: &str = "text.saves_invalid";
/// The confirmation's question for deleting a file.
pub const DELETE_TEXT: &str = "text.saves_delete";
/// The confirmation's question for replacing a manual save.
pub const REPLACE_TEXT: &str = "text.saves_replace";
/// The confirmation's question for loading a save whose mods differ from the active ones.
pub const MODS_TEXT: &str = "text.saves_mods";
/// A confirmation line naming the file deleted or replaced.
pub const FILE_TEXT: &str = "text.saves_file";
/// A confirmation line naming a mod active now that the save didn't have.
pub const MOD_ADDED_TEXT: &str = "text.saves_mod_added";
/// A confirmation line naming a mod the save had that isn't active.
pub const MOD_REMOVED_TEXT: &str = "text.saves_mod_removed";
/// A confirmation line naming a mod elsewhere in the load order.
pub const MOD_MOVED_TEXT: &str = "text.saves_mod_moved";
/// A confirmation line naming a mod at another version, with both versions.
pub const MOD_UPDATED_TEXT: &str = "text.saves_mod_updated";
/// The load screen's line while the save check runs.
pub const CHECKING_TEXT: &str = "text.saves_checking";
/// The load screen's line beside the reason the save check failed.
pub const FAILED_TEXT: &str = "text.saves_check_failed";

/// The text key of the reason a save can't be loaded: an invalid save's, or a failed
/// check's. The error's detail goes to the log only (ENG-LOC-001).
pub fn problem_text(problem: SaveProblem) -> &'static str {
    match problem {
        SaveProblem::Unreadable => "text.saves_unreadable",
        SaveProblem::NotASave => "text.saves_not_a_save",
        SaveProblem::Damaged => "text.saves_damaged",
        SaveProblem::OtherGame => "text.saves_other_game",
        SaveProblem::Newer => "text.saves_newer",
        SaveProblem::TooOld => "text.saves_too_old",
        SaveProblem::RegionGone => "text.saves_region_gone",
        SaveProblem::MigrationFailed => "text.saves_migration_failed",
        SaveProblem::Internal => "text.saves_internal",
    }
}

const SAVE_TITLE: &str = "text.saves_save_title";
const LOAD_TITLE: &str = "text.saves_load_title";
const NEW_TEXT: &str = "text.saves_new";
const OTHERS_TEXT: &str = "text.saves_others";
const BACK_TEXT: &str = "text.saves_back";
const YES_TEXT: &str = "text.saves_yes";
const NO_TEXT: &str = "text.saves_no";
const PLAYED_TEXT: &str = "text.saves_played";
const DATE_TEXT: &str = "text.saves_date";
const VERSIONS_TEXT: &str = "text.saves_mod_versions";

const BODY: Key = Key::Name("body");
const LIST: Key = Key::Name("list");
const BUTTON: Key = Key::Name("button");
const WHAT: Key = Key::Name("what");
const VALUE: Key = Key::Name("value");
const BUTTONS: Key = Key::Name("buttons");

/// What the save and load screens read: the save list and the save check, which the facade
/// keeps and changes as it carries out the screens' requests.
#[derive(Debug, Clone, Default)]
pub struct SaveView {
    /// The save list, as of the latest [`SaveRequest::List`].
    pub entries: Vec<SaveEntry>,
    /// The playthrough of the loaded world, whose saves come first; none in the main menu.
    pub playthrough: Option<Playthrough>,
    /// The save check the load screen started, until it is released or loads.
    pub check: Option<SaveCheck>,
    /// Whether the loaded world holds progress that no save holds, so quitting asks first.
    pub unsaved: bool,
}

/// The save check of one file, as the load screen sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveCheck {
    /// The file checked.
    pub path: PathBuf,
    /// `None` while the check runs; then what differs in the mods of a save that passed, or
    /// why it failed.
    pub outcome: Option<Result<ModChanges, SaveError>>,
}

/// What a save or load screen asks of the facade, carried out at the end of step 4.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveRequest {
    /// Read the save list again.
    List,
    /// Save the loaded world to a slot: a new manual save, or a manual save chosen by name.
    Save(Slot),
    /// Delete a file through the engine.
    Delete(PathBuf),
    /// Start the save check of a file.
    Check(PathBuf),
    /// Request Loading with the checked save.
    Load,
    /// Free the checked save, or forget a check that failed.
    Release,
}

/// A function giving the text of a line a row shows for a save, from its listing, such as
/// the name, location, or in-game time a game keeps in its own value of the listing, which
/// the engine doesn't interpret (ENG-SAVE, Save files and slots). It shows its messages
/// through the texts it gets (ENG-LOC-001).
pub type ListingText = Box<dyn Fn(&Listing, ShownTexts<'_>) -> String>;

/// What a game adds to the save and load screens.
#[derive(Default)]
pub struct SaveScreenSetup {
    /// The lines each row of a save shows after its kind, in order.
    pub lines: Vec<ListingText>,
}

/// Registers the save and load screens and their confirmation with what the game adds;
/// registering them again replaces them, and `decl` decides their action sets.
pub fn register_save_screens(screens: &mut Screens, decl: ScreenDecl, setup: SaveScreenSetup) {
    let shared = Rc::new(Shared {
        lines: setup.lines,
        pending: RefCell::new(None),
    });
    for purpose in [Purpose::Save, Purpose::Load] {
        let code = ListScreen {
            purpose,
            shared: Rc::clone(&shared),
            acted: None,
            failed: None,
        };
        screens.register(purpose.screen(), decl.clone(), code);
    }
    screens.register(SAVES_CONFIRM_SCREEN, decl, ConfirmScreen { shared });
}

/// A widget of a save or load screen that isn't one file's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveWidget {
    /// The save screen's button that creates a new manual save.
    New,
    /// The heading above other playthroughs' saves, shown when the current one has saves.
    Others,
    /// The load screen's line on the save check: running, or failed with its reason.
    Status,
    /// The reason the latest save check failed.
    Failure,
    /// Closes the screen.
    Back,
}

impl SaveWidget {
    /// Its ID on the save screen or the load screen.
    pub fn id(self, screen: &str) -> WidgetId {
        let body = WidgetId::root(screen).child(BODY);
        match self {
            Self::New => body.child(Key::Name("new")),
            Self::Others => body.child(LIST).child(Key::Name("others")),
            Self::Status => body.child(Key::Name("status")),
            Self::Failure => body.child(Key::Name("failure")),
            Self::Back => body.child(Key::Name("back")),
        }
    }
}

/// A part of a file's row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavePart {
    /// The button that takes focus: the save's kind, or an invalid file's name.
    Button,
    /// A game's line, counted from 0.
    Line(usize),
    /// The time played.
    Played,
    /// The real date it was made.
    Date,
    /// An invalid file's mark.
    Invalid,
    /// An invalid file's reason.
    Reason,
}

/// The ID of a part of a file's row on the save screen or the load screen.
pub fn save_part(screen: &str, path: &Path, part: SavePart) -> WidgetId {
    let list = WidgetId::root(screen).child(BODY).child(LIST);
    let row = list.child(Key::text(&path.to_string_lossy()));
    row.child(match part {
        SavePart::Button => BUTTON,
        SavePart::Line(n) => Key::Index(n as u32),
        SavePart::Played => Key::Name("played"),
        SavePart::Date => Key::Name("date"),
        SavePart::Invalid => Key::Name("invalid"),
        SavePart::Reason => Key::Name("reason"),
    })
}

/// The ID of the confirmation's yes button, or of its no button, which has focus first.
pub fn confirm_button(yes: bool) -> WidgetId {
    let buttons = WidgetId::root(SAVES_CONFIRM_SCREEN)
        .child(BODY)
        .child(BUTTONS);
    buttons.child(Key::Name(if yes { "yes" } else { "no" }))
}

/// The IDs of a confirmation line `n`, counted from 0: its text key and its value, such as a
/// mod's ID.
pub fn confirm_line(n: usize) -> (WidgetId, WidgetId) {
    let line = WidgetId::root(SAVES_CONFIRM_SCREEN)
        .child(BODY)
        .child(Key::Index(n as u32));
    (line.child(WHAT), line.child(VALUE))
}

/// The text key of a save's kind, which its row's button shows.
pub fn kind_key(kind: SaveKind) -> &'static str {
    match kind {
        SaveKind::Manual => "text.saves_manual",
        SaveKind::Quick => "text.saves_quick",
        SaveKind::Auto => "text.saves_auto",
    }
}

/// The lines a load's confirmation shows for the mods that differ: each added, removed,
/// moved, and updated mod with its text key, an updated one with both versions.
pub fn mod_lines(t: ShownTexts<'_>, changes: &ModChanges) -> Vec<(&'static str, String)> {
    let mut lines = Vec::new();
    lines.extend(changes.added.iter().map(|m| (MOD_ADDED_TEXT, m.clone())));
    lines.extend(
        changes
            .removed
            .iter()
            .map(|m| (MOD_REMOVED_TEXT, m.clone())),
    );
    lines.extend(
        changes
            .reordered
            .iter()
            .map(|m| (MOD_MOVED_TEXT, m.clone())),
    );
    for (id, saved, active) in &changes.updated {
        let passed = [
            ("id", Arg::Text(id)),
            ("saved", Arg::Text(saved)),
            ("active", Arg::Text(active)),
        ];
        lines.push((MOD_UPDATED_TEXT, t.engine_with(VERSIONS_TEXT, &passed)));
    }
    lines
}

/// The time played as a row shows it: hours and minutes, the minutes with two digits.
pub fn played_text(t: ShownTexts<'_>, seconds: u64) -> String {
    let hours = Number::Int(i64::try_from(seconds / 3600).unwrap_or(i64::MAX));
    let minutes = format!("{:02}", seconds % 3600 / 60);
    let passed = [
        ("hours", Arg::Number(hours)),
        ("minutes", Arg::Text(&minutes)),
    ];
    t.engine_with(PLAYED_TEXT, &passed)
}

/// The real date as a row shows it, in UTC, from seconds since the Unix epoch: the message
/// gets the year, month, day, hour, and minute as digits, all but the year with two.
pub fn date_text(t: ShownTexts<'_>, seconds: u64) -> String {
    let rest = seconds % 86_400;
    // Days since the epoch to a civil date (Howard Hinnant's `civil_from_days`).
    let z = (seconds / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let (hour, minute) = (rest / 3600, rest % 3600 / 60);
    let parts = [
        format!("{year:04}"),
        format!("{month:02}"),
        format!("{day:02}"),
        format!("{hour:02}"),
        format!("{minute:02}"),
    ];
    let names = ["year", "month", "day", "hour", "minute"];
    let passed: Vec<(&str, Arg<'_>)> = names
        .into_iter()
        .zip(&parts)
        .map(|(n, p)| (n, Arg::Text(p)))
        .collect();
    t.engine_with(DATE_TEXT, &passed)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// What waits for the player's answer on the confirmation screen.
#[derive(Debug, Clone)]
enum Pending {
    Delete(PathBuf),
    /// A manual save of the current playthrough, by file name.
    Replace(String),
    Load(ModChanges),
}

/// What the save, load, and confirmation screens share.
struct Shared {
    lines: Vec<ListingText>,
    pending: RefCell<Option<Pending>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Save,
    Load,
}

impl Purpose {
    fn screen(self) -> &'static str {
        match self {
            Self::Save => SAVE_SCREEN,
            Self::Load => LOAD_SCREEN,
        }
    }
}

/// The list's groups: the current playthrough's saves, newest first; each other
/// playthrough's, the playthrough with the newest save first and its saves newest first; and
/// the files that can't be loaded, by path, since their playthrough can't be read.
fn groups(view: &SaveView) -> [Vec<(&Path, Result<&Listing, SaveProblem>)>; 3] {
    let mut current = Vec::new();
    let mut others: Vec<(&Path, &Listing)> = Vec::new();
    let mut invalid = Vec::new();
    for e in &view.entries {
        match &e.listing {
            Ok(l) if Some(l.playthrough) == view.playthrough => current.push((&*e.path, l)),
            Ok(l) => others.push((&*e.path, l)),
            Err(reason) => invalid.push((&*e.path, Err(reason.problem))),
        }
    }
    current.sort_by_key(|(_, l)| std::cmp::Reverse(l.sequence));
    let newest = |p: &Playthrough| {
        others
            .iter()
            .filter(|(_, l)| &l.playthrough == p)
            .map(|(_, l)| l.made_at)
            .max()
    };
    let mut keyed: Vec<_> = others
        .iter()
        .map(|&(path, l)| ((newest(&l.playthrough), l.playthrough), (path, l)))
        .collect();
    keyed.sort_by(|(ka, a), (kb, b)| {
        kb.0.cmp(&ka.0)
            .then(ka.1.cmp(&kb.1))
            .then(b.1.sequence.cmp(&a.1.sequence))
    });
    invalid.sort_by(|a, b| a.0.cmp(b.0));
    [
        valid(current),
        valid(keyed.into_iter().map(|(_, e)| e).collect()),
        invalid,
    ]
}

fn valid<'v>(
    rows: Vec<(&'v Path, &'v Listing)>,
) -> Vec<(&'v Path, Result<&'v Listing, SaveProblem>)> {
    rows.into_iter().map(|(p, l)| (p, Ok(l))).collect()
}

/// The save screen or the load screen.
struct ListScreen {
    purpose: Purpose,
    shared: Rc<Shared>,
    /// The file whose check's outcome this screen acted on, so it acts once per check.
    acted: Option<PathBuf>,
    /// The reason the latest save check failed.
    failed: Option<SaveProblem>,
}

impl ListScreen {
    /// Acts on the save check's outcome once: loads a save whose mods match, asks about one
    /// whose mods differ, and shows why one failed.
    fn follow_check(&mut self, cx: &mut ScreenCx<'_>, view: &SaveView) {
        let Some(check) = &view.check else {
            self.acted = None;
            return;
        };
        let Some(outcome) = &check.outcome else {
            return;
        };
        if self.acted.as_ref() == Some(&check.path) {
            return;
        }
        self.acted = Some(check.path.clone());
        match outcome {
            Ok(mods) if mods.is_empty() => cx.request_save(SaveRequest::Load),
            Ok(mods) => {
                *self.shared.pending.borrow_mut() = Some(Pending::Load(mods.clone()));
                cx.open(SAVES_CONFIRM_SCREEN);
            }
            Err(reason) => {
                log::warn!(
                    "the save {} can't be loaded: {}",
                    check.path.display(),
                    reason.detail
                );
                self.failed = Some(reason.problem);
                cx.request_save(SaveRequest::Release);
            }
        }
    }

    /// Declares a file's row; returns whether its button was activated.
    fn row(
        &self,
        s: &mut Screen<'_>,
        t: ShownTexts<'_>,
        path: &Path,
        listing: Result<&Listing, SaveProblem>,
        on: bool,
    ) -> bool {
        let decl = Decl::new()
            .key(Key::text(&path.to_string_lossy()))
            .row()
            .gap(20.0);
        let mut activated = false;
        s.panel(decl, |s| {
            let button = Decl::new()
                .key(BUTTON)
                .width(Length::Units(260.0))
                .disabled(!on);
            match listing {
                Ok(l) => {
                    activated = s.text_button(button, &t.engine(kind_key(l.kind))).activated;
                    for (n, line) in self.shared.lines.iter().enumerate() {
                        s.label(Decl::new().key(Key::Index(n as u32)), &line(l, t));
                    }
                    s.label(
                        Decl::new().key(Key::Name("played")),
                        &played_text(t, l.played),
                    );
                    s.label(Decl::new().key(Key::Name("date")), &date_text(t, l.made_at));
                }
                Err(reason) => {
                    activated = s.text_button(button, &file_name(path)).activated;
                    s.label(
                        Decl::new().key(Key::Name("invalid")),
                        &t.engine(INVALID_TEXT),
                    );
                    let reason = t.engine(problem_text(reason));
                    s.label(Decl::new().key(Key::Name("reason")), &reason);
                }
            }
        });
        activated
    }

    /// What a row's button does: an invalid file offers only its deletion; a valid save
    /// starts its check on the load screen, and offers its replacement on the save screen.
    fn choose(&self, cx: &mut ScreenCx<'_>, path: &Path, listing: Result<&Listing, SaveProblem>) {
        let pending = match (listing, self.purpose) {
            (Err(_), _) => Pending::Delete(path.to_owned()),
            (Ok(_), Purpose::Load) => {
                cx.request_save(SaveRequest::Check(path.to_owned()));
                return;
            }
            (Ok(_), Purpose::Save) => Pending::Replace(file_name(path)),
        };
        *self.shared.pending.borrow_mut() = Some(pending);
        cx.open(SAVES_CONFIRM_SCREEN);
    }
}

impl ScreenCode for ListScreen {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, s: &mut Screen<'_>) {
        let screen = self.purpose.screen();
        if cx.opened() {
            self.acted = None;
            self.failed = None;
            cx.request_save(SaveRequest::List);
        }
        let none = SaveView::default();
        let view = cx.saves().unwrap_or(&none);
        if self.purpose == Purpose::Load {
            self.follow_check(cx, view);
        }
        // While a check runs or waits for an answer, no other file can be chosen.
        let idle = view.check.is_none();
        let [current, others, invalid] = groups(view);
        let mut chosen = None;
        let body = Decl::new()
            .key(BODY)
            .style("box")
            .gap(16.0)
            .width(Length::Units(1400.0));
        let t = cx.texts();
        s.panel(body, |s| {
            let title = match self.purpose {
                Purpose::Save => SAVE_TITLE,
                Purpose::Load => LOAD_TITLE,
            };
            s.label(Decl::new().style("heading"), &t.engine(title));
            let new = Decl::new().key(Key::Name("new"));
            if self.purpose == Purpose::Save && s.text_button(new, &t.engine(NEW_TEXT)).activated {
                cx.request_save(SaveRequest::Save(Slot::NewManual));
                cx.close(SAVE_SCREEN);
            }
            if view.check.as_ref().is_some_and(|c| c.outcome.is_none()) {
                s.label(
                    Decl::new().key(Key::Name("status")),
                    &t.engine(CHECKING_TEXT),
                );
            } else if let Some(reason) = self.failed {
                s.label(Decl::new().key(Key::Name("status")), &t.engine(FAILED_TEXT));
                let reason = t.engine(problem_text(reason));
                s.label(Decl::new().key(Key::Name("failure")), &reason);
            }
            s.panel(Decl::new().key(LIST).gap(8.0), |s| {
                for (n, group) in [&current, &others, &invalid].into_iter().enumerate() {
                    if n == 1 && !current.is_empty() && !others.is_empty() {
                        let heading = Decl::new().key(Key::Name("others")).style("heading");
                        s.label(heading, &t.engine(OTHERS_TEXT));
                    }
                    for &(path, listing) in group {
                        // Only a manual save of the current playthrough can be replaced.
                        let on = idle
                            && (self.purpose == Purpose::Load
                                || listing.is_err()
                                || listing.is_ok_and(|l| {
                                    l.kind == SaveKind::Manual
                                        && Some(l.playthrough) == view.playthrough
                                }));
                        if self.row(s, t, path, listing, on) {
                            chosen = Some((path, listing));
                        }
                    }
                }
            });
            if s.text_button(Decl::new().key(Key::Name("back")), &t.engine(BACK_TEXT))
                .activated
            {
                cx.close(screen);
            }
        });
        if let Some((path, listing)) = chosen {
            self.failed = None;
            self.choose(cx, path, listing);
        }
    }
}

/// The confirmation of a deletion, a replacement, or a load with other mods: the question,
/// its lines, and yes and no. No has focus first, and back answers no too.
struct ConfirmScreen {
    shared: Rc<Shared>,
}

impl ConfirmScreen {
    fn answer(&self, cx: &mut ScreenCx<'_>, yes: bool) {
        let pending = self.shared.pending.borrow_mut().take();
        match (pending, yes) {
            (Some(Pending::Delete(path)), true) => {
                cx.request_save(SaveRequest::Delete(path));
                cx.request_save(SaveRequest::List);
            }
            (Some(Pending::Replace(name)), true) => {
                cx.request_save(SaveRequest::Save(Slot::Manual(name)));
                cx.close(SAVE_SCREEN);
            }
            (Some(Pending::Load(_)), true) => cx.request_save(SaveRequest::Load),
            (Some(Pending::Load(_)), false) => cx.request_save(SaveRequest::Release),
            _ => {}
        }
        cx.close(SAVES_CONFIRM_SCREEN);
    }
}

impl ScreenCode for ConfirmScreen {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, s: &mut Screen<'_>) {
        let Some(pending) = self.shared.pending.borrow().clone() else {
            cx.close(SAVES_CONFIRM_SCREEN);
            return;
        };
        cx.handle_back();
        if cx.back() {
            self.answer(cx, false);
            return;
        }
        let (question, lines) = match &pending {
            Pending::Delete(path) => (DELETE_TEXT, vec![(FILE_TEXT, file_name(path))]),
            Pending::Replace(name) => (REPLACE_TEXT, vec![(FILE_TEXT, name.clone())]),
            Pending::Load(mods) => (MODS_TEXT, mod_lines(cx.texts(), mods)),
        };
        let mut answer = None;
        let t = cx.texts();
        s.panel(Decl::new().key(BODY).style("box").gap(16.0), |s| {
            s.label(Decl::new().style("heading"), &t.engine(question));
            for (n, (what, value)) in lines.iter().enumerate() {
                let line = Decl::new().key(Key::Index(n as u32)).row().gap(12.0);
                s.panel(line, |s| {
                    s.label(Decl::new().key(WHAT), &t.engine(what));
                    s.label(Decl::new().key(VALUE), value);
                });
            }
            s.panel(Decl::new().key(BUTTONS).row().gap(16.0), |s| {
                if s.text_button(Decl::new().key(Key::Name("yes")), &t.engine(YES_TEXT))
                    .activated
                {
                    answer = Some(true);
                }
                // No is the default, so confirming blindly deletes, replaces, or loads nothing.
                let no = Decl::new().key(Key::Name("no")).default_focus();
                if s.text_button(no, &t.engine(NO_TEXT)).activated {
                    answer = Some(false);
                }
            });
        });
        if let Some(yes) = answer {
            self.answer(cx, yes);
        }
    }
}

#[cfg(test)]
mod tests;
