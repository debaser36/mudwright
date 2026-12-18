//! The engine's mod list screen (ENG-UI, Default screens, Mod list): the installed mods in
//! load order with each one's state for this run, a details panel with the focused mod's
//! errors and, for a disabled mod made for another game version, both versions
//! (ENG-DATA-033, ENG-MOD-007), and the conflicts between running mods grouped by pair of
//! mods with a count, each pair opening its own list of conflicts (ENG-MOD-035). Long lists
//! declare only the rows in view, so 200 mods and 10,000 conflicts stay within the UI budget.
//! The facade keeps the run's mod list in a [`ModListView`]. Text is shown by its text key
//! in the current language, except mod names, versions, and the details of mod errors
//! (ENG-LOC-001).

use std::cell::Cell;
use std::rc::Rc;

use mudwright_content::{Arg, ConflictPair, ModEntry, ModList, ModState, Number, StoredList};
use mudwright_ui::{Decl, Key, Length, Screen, WidgetId};

use crate::menu_screens::{MOD_LIST_SCREEN, MenuRequest};
use crate::stack::{ScreenCode, ScreenCx, ScreenDecl, Screens};
use crate::texts::ShownTexts;

/// The name of the screen listing one pair of mods' conflicts, which the mod list opens.
pub const MOD_CONFLICTS_SCREEN: &str = "mod_conflicts";

const TITLE_TEXT: &str = "text.mods_title";
const CONFLICTS_TEXT: &str = "text.mods_conflicts";
const BACK_TEXT: &str = "text.mods_back";
const VERSIONS_TEXT: &str = "text.mods_versions";
const PAIR_TEXT: &str = "text.mods_pair";
const COUNT_TEXT: &str = "text.mods_count";
const ENTRY_TEXT: &str = "text.mods_conflict_entry";
const WHOLE_TEXT: &str = "text.mods_conflict_whole";
const ASSET_TEXT: &str = "text.mods_conflict_asset";
const ON_TEXT: &str = "text.mods_on";
const OFF_TEXT: &str = "text.mods_off";
const UP_TEXT: &str = "text.mods_up";
const DOWN_TEXT: &str = "text.mods_down";
const NEXT_START_TEXT: &str = "text.mods_next_start";

const BODY: Key = Key::Name("body");
const MAIN: Key = Key::Name("main");
const MODS: Key = Key::Name("mods");
const DETAILS: Key = Key::Name("details");
const ERRORS: Key = Key::Name("errors");
const PAIRS: Key = Key::Name("pairs");
const LIST: Key = Key::Name("list");
const NAME: Key = Key::Name("name");
const COUNT: Key = Key::Name("count");
const ACTIVE: Key = Key::Name("active");
const UP: Key = Key::Name("up");
const DOWN: Key = Key::Name("down");

const ROW_HEIGHT: f32 = 44.0;
const ROW_GAP: f32 = 4.0;
/// The mods in view at once.
const MOD_ROWS: f32 = 10.0;
/// The pairs, and the conflicts of a pair, in view at once.
const PAIR_ROWS: f32 = 8.0;
const CONFLICT_ROWS: f32 = 16.0;
/// The errors in view at once.
const ERROR_ROWS: f32 = 8.0;
const ERROR_HEIGHT: f32 = 36.0;

fn height(rows: f32, row: f32) -> Length {
    Length::Units(rows * (row + ROW_GAP) - ROW_GAP)
}

/// What the mod list screen reads: the run's mod list, with its conflicts grouped once when
/// the view is made, since the list doesn't change during a run, and the player's stored mod
/// list, which the screen edits for the next start (ENG-UI-040).
#[derive(Debug, Clone, Default)]
pub struct ModListView {
    list: ModList,
    pairs: Vec<ConflictPair>,
    game_version: Option<String>,
    /// The stored list as edited, or `None` when this run's list isn't the stored one.
    stored: Option<StoredList>,
    /// Whether the stored list differs from the one this run started with.
    changed: bool,
    /// The rows in the order shown.
    rows: Vec<Row>,
}

/// A row of the mod list: an entry of the run's list, at its place in the stored list.
#[derive(Debug, Clone, Copy)]
struct Row {
    /// Its index in the run's list.
    entry: usize,
    /// Its index in the stored list, if it is there.
    stored: Option<usize>,
}

/// The player's change to the stored mod list, by index in it (ENG-UI-040).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModListEdit {
    /// Turns the mod on or off.
    Toggle(usize),
    /// Moves the mod one place earlier in the load order.
    Up(usize),
    /// Moves the mod one place later in the load order.
    Down(usize),
}

impl ModListView {
    /// The view of the run's mod list; `game_version` is the running game's version, shown
    /// beside a disabled mod made for another (ENG-MOD-007).
    pub fn new(list: ModList, game_version: Option<String>) -> Self {
        let pairs = list.conflict_pairs();
        let stored = list.stored.clone();
        let mut view = Self {
            list,
            pairs,
            game_version,
            stored,
            changed: false,
            rows: Vec::new(),
        };
        view.place_rows();
        view
    }

    /// The run's mod list.
    pub fn list(&self) -> &ModList {
        &self.list
    }

    /// The conflicts between running mods, by pair (ENG-MOD-035).
    pub fn pairs(&self) -> &[ConflictPair] {
        &self.pairs
    }

    /// The stored mod list as the player edited it, or `None` when this run's list isn't
    /// the stored one, as with a run list (ENG-MOD-027).
    pub fn stored(&self) -> Option<&StoredList> {
        self.stored.as_ref()
    }

    /// Applies the player's change to the stored list, leaving the run's list as it is, and
    /// returns the stored list to write when it changed.
    pub fn edit(&mut self, edit: ModListEdit) -> Option<&StoredList> {
        let mods = &mut self.stored.as_mut()?.mods;
        match edit {
            ModListEdit::Toggle(i) => {
                let m = mods.get_mut(i)?;
                m.active = !m.active;
            }
            ModListEdit::Up(i) if i > 0 && i < mods.len() => mods.swap(i - 1, i),
            ModListEdit::Down(i) if i + 1 < mods.len() => mods.swap(i, i + 1),
            ModListEdit::Up(_) | ModListEdit::Down(_) => return None,
        }
        self.changed = self.stored != self.list.stored;
        self.place_rows();
        self.stored.as_ref()
    }

    /// Orders the rows as the stored list does, each installed copy of a mod at its place
    /// and broken mods without an ID last; without a stored list, as the run's list does.
    fn place_rows(&mut self) {
        let entries = &self.list.entries;
        let Some(stored) = &self.stored else {
            self.rows = (0..entries.len())
                .map(|entry| Row {
                    entry,
                    stored: None,
                })
                .collect();
            return;
        };
        let mut rows = Vec::with_capacity(entries.len());
        for (i, m) in stored.mods.iter().enumerate() {
            let copies = entries.iter().enumerate();
            rows.extend(
                copies
                    .filter(|(_, e)| e.id.as_deref() == Some(m.id.as_str()))
                    .map(|(entry, _)| Row {
                        entry,
                        stored: Some(i),
                    }),
            );
        }
        let placed = |id: &Option<String>| {
            id.as_ref()
                .is_some_and(|id| stored.mods.iter().any(|m| &m.id == id))
        };
        rows.extend(
            entries
                .iter()
                .enumerate()
                .filter(|(_, e)| !placed(&e.id))
                .map(|(entry, _)| Row {
                    entry,
                    stored: None,
                }),
        );
        self.rows = rows;
    }
}

/// A widget of the mod list screen or the conflicts screen that isn't one mod's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModListWidget {
    /// The details panel's name of the focused mod.
    DetailName,
    /// The details panel's state of the focused mod.
    DetailState,
    /// The details panel's line with both versions of a disabled mod made for another game
    /// version.
    Versions,
    /// The details panel's error `n`, counted from 0.
    Error(usize),
    /// The button of conflicting pair `n`, in the order of [`ModListView::pairs`].
    Pair(usize),
    /// The conflict count of pair `n`.
    PairCount(usize),
    /// The notice that changes take effect at the next start, shown once the stored list
    /// differs from this run's.
    NextStart,
    /// Closes the mod list.
    Back,
    /// The conflicts screen's heading: the pair.
    ConflictsTitle,
    /// The conflicts screen's conflict `n`, counted from 0: content conflicts, then assets.
    Conflict(usize),
    /// Closes the conflicts screen.
    ConflictsBack,
}

impl ModListWidget {
    /// Its ID.
    pub fn id(self) -> WidgetId {
        let body = WidgetId::root(MOD_LIST_SCREEN).child(BODY);
        let details = body.child(MAIN).child(DETAILS);
        let pairs = body.child(PAIRS);
        let conflicts = WidgetId::root(MOD_CONFLICTS_SCREEN).child(BODY);
        match self {
            Self::DetailName => details.child(NAME),
            Self::DetailState => details.child(Key::Name("state")),
            Self::Versions => details.child(Key::Name("versions")),
            Self::Error(n) => details.child(ERRORS).child(index(n)),
            Self::Pair(n) => pairs.child(index(n)).child(NAME),
            Self::PairCount(n) => pairs.child(index(n)).child(COUNT),
            Self::NextStart => body.child(Key::Name("next_start")),
            Self::Back => body.child(Key::Name("back")),
            Self::ConflictsTitle => conflicts.child(Key::Name("title")),
            Self::Conflict(n) => conflicts.child(LIST).child(index(n)),
            Self::ConflictsBack => conflicts.child(Key::Name("back")),
        }
    }
}

fn index(n: usize) -> Key {
    Key::Index(u32::try_from(n).unwrap_or(u32::MAX))
}

/// A part of a mod's row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModPart {
    /// The button showing its name, which takes focus.
    Name,
    /// Its version.
    Version,
    /// Its state for this run.
    State,
    /// The button that turns it on or off for the next start, showing the player's flag.
    Active,
    /// The button that moves it up in the load order.
    Up,
    /// The button that moves it down in the load order.
    Down,
}

/// The ID of a part of a mod's row, by its row key: the mod ID, or for a broken mod whose
/// manifest names none, where it is installed.
pub fn mod_part(row: &str, part: ModPart) -> WidgetId {
    let row = WidgetId::root(MOD_LIST_SCREEN)
        .child(BODY)
        .child(MAIN)
        .child(MODS)
        .child(Key::text(row));
    row.child(match part {
        ModPart::Name => NAME,
        ModPart::Version => Key::Name("version"),
        ModPart::State => Key::Name("state"),
        ModPart::Active => ACTIVE,
        ModPart::Up => UP,
        ModPart::Down => DOWN,
    })
}

/// The text key of a mod's state for this run.
pub fn state_key(state: ModState) -> &'static str {
    match state {
        ModState::Ready => "text.mods_running",
        ModState::Inactive => "text.mods_inactive",
        ModState::Missing => "text.mods_missing",
        ModState::Broken => "text.mods_broken",
        ModState::Disabled => "text.mods_disabled",
        ModState::Skipped => "text.mods_skipped",
    }
}

/// A mod's row key: its ID, or where a broken mod without one is installed.
fn row_key(e: &ModEntry) -> String {
    match (&e.id, &e.location) {
        (Some(id), _) => id.clone(),
        (None, Some(path)) => path.to_string_lossy().into_owned(),
        (None, None) => String::new(),
    }
}

/// A mod's name: its manifest's, else its row key.
fn mod_name(e: &ModEntry) -> String {
    e.manifest
        .as_ref()
        .map_or_else(|| row_key(e), |m| m.name.clone())
}

/// The name a pair shows for a mod ID: the mod's name where the list has it.
fn name_of<'v>(view: &'v ModListView, id: &'v str) -> &'v str {
    view.list
        .get(id)
        .and_then(|e| e.manifest.as_ref())
        .map_or(id, |m| m.name.as_str())
}

/// The text of a pair's button: both mods, the earlier first.
fn pair_text(t: ShownTexts<'_>, view: &ModListView, p: &ConflictPair) -> String {
    let earlier = Arg::Text(name_of(view, &p.earlier));
    let later = Arg::Text(name_of(view, &p.later));
    t.engine_with(PAIR_TEXT, &[("earlier", earlier), ("later", later)])
}

/// The text of conflict `n` of a pair: a content conflict's kind, entry, and field path, or
/// an asset's logical path.
fn conflict_text(t: ShownTexts<'_>, p: &ConflictPair, n: usize) -> String {
    if let Some(c) = p.content.get(n) {
        let kind = Arg::Text(&c.kind);
        let entry = Arg::Text(&c.entry);
        if c.path.is_empty() {
            return t.engine_with(WHOLE_TEXT, &[("kind", kind), ("entry", entry)]);
        }
        let path = Arg::Text(&c.path);
        return t.engine_with(
            ENTRY_TEXT,
            &[("kind", kind), ("entry", entry), ("path", path)],
        );
    }
    let path = p.assets.get(n - p.content.len()).map_or("", String::as_str);
    t.engine_with(ASSET_TEXT, &[("path", Arg::Text(path))])
}

/// The pair the conflicts screen shows, chosen on the mod list.
#[derive(Debug, Clone, Default)]
struct Shared {
    pair: Cell<Option<usize>>,
}

/// Registers the mod list screen and its conflicts screen; registering them again replaces
/// them, and `decl` decides their action sets.
pub fn register_mod_list_screens(screens: &mut Screens, decl: ScreenDecl) {
    let shared = Rc::new(Shared::default());
    let list = ModListScreen {
        shared: Rc::clone(&shared),
        selected: None,
    };
    screens.register(MOD_LIST_SCREEN, decl.clone(), list);
    screens.register(MOD_CONFLICTS_SCREEN, decl, ConflictsScreen { shared });
}

struct ModListScreen {
    shared: Rc<Shared>,
    /// The row of the latest focused mod, which the details panel shows.
    selected: Option<usize>,
}

impl ModListScreen {
    fn details(&self, s: &mut Screen<'_>, t: ShownTexts<'_>, view: &ModListView) {
        let row = self.selected.and_then(|i| view.rows.get(i));
        let Some(e) = row
            .or(view.rows.first())
            .and_then(|r| view.list.entries.get(r.entry))
        else {
            return;
        };
        let decl = Decl::new().key(DETAILS).gap(8.0).grow(1.0);
        s.panel(decl, |s| {
            s.label(Decl::new().key(NAME).style("heading"), &mod_name(e));
            if let Some(m) = &e.manifest {
                for (key, text) in [("author", &m.author), ("description", &m.description)] {
                    if !text.is_empty() {
                        s.label(Decl::new().key(Key::Name(key)), text);
                    }
                }
            }
            let state = t.engine(state_key(e.state));
            s.label(Decl::new().key(Key::Name("state")), &state);
            let shown = view
                .game_version
                .as_deref()
                .and_then(|v| e.versions_shown(v));
            if let Some((made_for, running)) = shown {
                let args = [
                    ("made_for", Arg::Text(made_for)),
                    ("running", Arg::Text(running)),
                ];
                let versions = t.engine_with(VERSIONS_TEXT, &args);
                s.label(Decl::new().key(Key::Name("versions")), &versions);
            }
            let errors = Decl::new()
                .key(ERRORS)
                .gap(ROW_GAP)
                .height(height(ERROR_ROWS, ERROR_HEIGHT));
            // Each error is a button, so focus can move through a long list of them.
            s.list(errors, e.errors.len(), ERROR_HEIGHT, |s, i| {
                let decl = Decl::new()
                    .key(index(i))
                    .height(Length::Units(ERROR_HEIGHT));
                s.text_button(decl, &e.errors[i].to_string());
            });
        });
    }
}

impl ScreenCode for ModListScreen {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, s: &mut Screen<'_>) {
        if cx.opened() {
            self.selected = None;
        }
        let none = ModListView::default();
        let view = cx.mods().unwrap_or(&none);
        let t = cx.texts();
        let mut chosen = None;
        let mut edit = None;
        let body = Decl::new()
            .key(BODY)
            .style("box")
            .gap(16.0)
            .width(Length::Units(1800.0));
        s.panel(body, |s| {
            s.label(Decl::new().style("heading"), &t.engine(TITLE_TEXT));
            s.panel(Decl::new().key(MAIN).row().gap(24.0), |s| {
                let entries = &view.list.entries;
                let mods = Decl::new()
                    .key(MODS)
                    .gap(ROW_GAP)
                    .width(Length::Units(1100.0))
                    .height(height(MOD_ROWS, ROW_HEIGHT));
                let mut selected = None;
                s.list(mods, view.rows.len(), ROW_HEIGHT, |s, i| {
                    let r = view.rows[i];
                    let e = &entries[r.entry];
                    let row = Decl::new()
                        .key(Key::text(&row_key(e)))
                        .row()
                        .gap(12.0)
                        .height(Length::Units(ROW_HEIGHT));
                    s.panel(row, |s| {
                        let mut name = Decl::new().key(NAME).grow(1.0);
                        if i == 0 {
                            name = name.default_focus();
                        }
                        if s.text_button(name, &mod_name(e)).focused {
                            selected = Some(i);
                        }
                        let fixed = |key, width| Decl::new().key(key).width(Length::Units(width));
                        let version = e.manifest.as_ref().map_or("", |m| m.version.as_str());
                        s.label(fixed(Key::Name("version"), 140.0), version);
                        let state = t.engine(state_key(e.state));
                        s.label(fixed(Key::Name("state"), 180.0), &state);
                        // The player's changes, for the next start (ENG-UI-040). A broken mod
                        // is never active, so it has no switch.
                        let stored = r.stored.zip(view.stored.as_ref());
                        let Some((at, list)) = stored else { return };
                        let on = list.mods.get(at).is_some_and(|m| m.active);
                        if e.state != ModState::Broken {
                            let text = t.engine(if on { ON_TEXT } else { OFF_TEXT });
                            if s.text_button(fixed(ACTIVE, 90.0), &text).activated {
                                edit = Some(ModListEdit::Toggle(at));
                            }
                        }
                        if s.text_button(fixed(UP, 150.0), &t.engine(UP_TEXT))
                            .activated
                        {
                            edit = Some(ModListEdit::Up(at));
                        }
                        if s.text_button(fixed(DOWN, 150.0), &t.engine(DOWN_TEXT))
                            .activated
                        {
                            edit = Some(ModListEdit::Down(at));
                        }
                    });
                });
                self.selected = selected.or(self.selected);
                self.details(s, t, view);
            });
            s.label(Decl::new().style("heading"), &t.engine(CONFLICTS_TEXT));
            let pairs = Decl::new()
                .key(PAIRS)
                .gap(ROW_GAP)
                .height(height(PAIR_ROWS, ROW_HEIGHT));
            s.list(pairs, view.pairs.len(), ROW_HEIGHT, |s, i| {
                let p = &view.pairs[i];
                let row = Decl::new()
                    .key(index(i))
                    .row()
                    .gap(12.0)
                    .height(Length::Units(ROW_HEIGHT));
                s.panel(row, |s| {
                    let name = Decl::new().key(NAME).grow(1.0);
                    if s.text_button(name, &pair_text(t, view, p)).activated {
                        chosen = Some(i);
                    }
                    let count = Arg::Number(Number::Int(p.count() as i64));
                    let count = t.engine_with(COUNT_TEXT, &[("count", count)]);
                    let decl = Decl::new().key(COUNT).width(Length::Units(160.0));
                    s.label(decl, &count);
                });
            });
            if view.changed {
                let decl = Decl::new().key(Key::Name("next_start"));
                s.label(decl, &t.engine(NEXT_START_TEXT));
            }
            if s.text_button(Decl::new().key(Key::Name("back")), &t.engine(BACK_TEXT))
                .activated
            {
                cx.close(MOD_LIST_SCREEN);
            }
        });
        if let Some(edit) = edit {
            cx.request_menu(MenuRequest::EditModList(edit));
        }
        if let Some(i) = chosen {
            self.shared.pair.set(Some(i));
            cx.open(MOD_CONFLICTS_SCREEN);
        }
    }
}

/// One pair's conflicts, opened from the mod list; back returns to it.
struct ConflictsScreen {
    shared: Rc<Shared>,
}

impl ScreenCode for ConflictsScreen {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, s: &mut Screen<'_>) {
        let pair = cx
            .mods()
            .zip(self.shared.pair.get())
            .and_then(|(view, i)| Some((view, view.pairs.get(i)?)));
        let Some((view, p)) = pair else {
            cx.close(MOD_CONFLICTS_SCREEN);
            return;
        };
        cx.handle_back();
        if cx.back() {
            cx.close(MOD_CONFLICTS_SCREEN);
            return;
        }
        let t = cx.texts();
        let mut close = false;
        let body = Decl::new()
            .key(BODY)
            .style("box")
            .gap(16.0)
            .width(Length::Units(1400.0));
        s.panel(body, |s| {
            let title = Decl::new().key(Key::Name("title")).style("heading");
            s.label(title, &pair_text(t, view, p));
            let list = Decl::new()
                .key(LIST)
                .gap(ROW_GAP)
                .height(height(CONFLICT_ROWS, ROW_HEIGHT));
            s.list(list, p.count(), ROW_HEIGHT, |s, i| {
                let mut decl = Decl::new().key(index(i)).height(Length::Units(ROW_HEIGHT));
                if i == 0 {
                    decl = decl.default_focus();
                }
                s.text_button(decl, &conflict_text(t, p, i));
            });
            close = s
                .text_button(Decl::new().key(Key::Name("back")), &t.engine(BACK_TEXT))
                .activated;
        });
        if close {
            cx.close(MOD_CONFLICTS_SCREEN);
        }
    }
}

#[cfg(test)]
mod tests;
