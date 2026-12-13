//! The engine's inventory screen (ENG-UI, Default screens, Inventory): the player's carried
//! stacks in a list sorted by name and filtered by tabs, a container item opening as a nested
//! list, a details panel for the focused stack, and the use, equip or unequip, and drop
//! actions. Every action is a UI command, and a refused one shows the check's reason. While a
//! transfer runs, the screen is the transfer view: the other carrier's list beside the
//! player's, with move, move with a count slider, and move all. A game adds tabs, columns, and
//! detail lines when it registers the screen. The screen reads the world with its streaming
//! state lent, as a tick does, and shows text by its text key in the current language
//! (ENG-LOC-001).

use mudwright_content::{Arg, Number};
use mudwright_ecs::World;
use mudwright_ui::{Decl, FocusGroup, Key, Length, Screen, WidgetId};
use mudwright_world::{
    Streaming, UiCommand, drop_stack, equip_stack, move_stack, unequip_stack, use_available,
    use_stack,
};

use crate::stack::{ScreenCode, ScreenCx, ScreenDecl, Screens};
use crate::texts::ShownTexts;

/// The inventory screen's name.
pub const INVENTORY_SCREEN: &str = "inventory";

/// The text key of the tab every inventory has, which shows every stack.
pub const ALL_TAB: &str = "text.inventory_all";

const TITLE: &str = "text.inventory_title";
const USE_TEXT: &str = "text.inventory_use";
const EQUIP_TEXT: &str = "text.inventory_equip";
const UNEQUIP_TEXT: &str = "text.inventory_unequip";
const DROP_TEXT: &str = "text.inventory_drop";
const UP_TEXT: &str = "text.inventory_up";
const CLOSE_TEXT: &str = "text.inventory_close";
const MOVE_TEXT: &str = "text.inventory_move";
const MOVE_COUNT_TEXT: &str = "text.inventory_move_count";
const MOVE_ALL_TEXT: &str = "text.inventory_move_all";
const CANCEL_TEXT: &str = "text.inventory_cancel";
const COUNT_TEXT: &str = "text.inventory_count";
/// The text key of a row's equipped mark.
pub const EQUIPPED_TEXT: &str = "text.inventory_equipped";

const BODY: Key = Key::Name("body");
const TABS: Key = Key::Name("tabs");
const MAIN: Key = Key::Name("main");
const LIST: Key = Key::Name("list");
const OTHER: Key = Key::Name("other");
const HEADINGS: Key = Key::Name("headings");
const NAME: Key = Key::Name("name");
const COUNT: Key = Key::Name("count");
const MARK: Key = Key::Name("mark");
const DETAILS: Key = Key::Name("details");
const LINES: Key = Key::Name("lines");
const ACTIONS: Key = Key::Name("actions");
const ROWS: Key = Key::Name("rows");
/// A row's height in UI units: a button's text and padding.
const ROW_HEIGHT: f32 = 48.0;
const ROW_GAP: f32 = 4.0;
/// A list's height in UI units: 12 rows.
const LIST_HEIGHT: f32 = 12.0 * (ROW_HEIGHT + ROW_GAP) - ROW_GAP;

/// A function giving the text a game's column or detail line shows for a stack, by its
/// persistent ID, such as its weight or value, which the engine doesn't have (ENG-ENT). It
/// shows its messages through the texts it gets (ENG-LOC-001).
pub type ItemText = Box<dyn Fn(&World, u64, ShownTexts<'_>) -> String>;

/// A tab of the inventory: its text key, and the tags whose stacks it shows.
pub struct InventoryTab {
    /// Its text key.
    pub name: String,
    /// It shows the stacks whose item has one of these tags.
    pub tags: Vec<String>,
}

/// A column a game adds to the rows: its heading's text key, and its text for each stack.
pub struct InventoryColumn {
    /// The text key of its heading.
    pub heading: String,
    /// Its text for a stack.
    pub text: ItemText,
}

/// What a game adds to the inventory screen (ENG-UI, Default screens, Inventory).
#[derive(Default)]
pub struct InventorySetup {
    /// The tabs after the "all" tab, in order.
    pub tabs: Vec<InventoryTab>,
    /// The columns after name, count, and the equipped mark, in order.
    pub columns: Vec<InventoryColumn>,
    /// The lines after the description in the details panel, in order.
    pub details: Vec<ItemText>,
}

/// A running transfer: the carrier whose stacks the transfer view lists beside the player's,
/// such as a chest or a body. A world resource that game code sets through [`open_transfer`],
/// and that closing the transfer view removes; it isn't saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transfer {
    /// The other carrier's persistent ID.
    pub carrier: u64,
}

/// Starts a transfer with `carrier`, from a tick or a UI command: the next step 4 opens the
/// inventory screen as its transfer view.
pub fn open_transfer(world: &mut World, carrier: u64) {
    world.insert_resource(Transfer { carrier });
}

/// The end of step 4, in Play and Paused: opens the inventory screen when a transfer starts,
/// before the stack applies its requests.
pub fn follow_transfer(screens: &mut Screens, world: Option<&World>) {
    let carrier = world
        .and_then(|w| w.try_resource::<Transfer>())
        .map(|t| t.carrier);
    if carrier.is_some() && carrier != screens.transfer && !screens.is_open(INVENTORY_SCREEN) {
        screens.open(INVENTORY_SCREEN);
    }
    screens.transfer = carrier;
}

/// Registers the inventory screen with what the game adds; registering it again replaces
/// it, so a game passes its own tabs, columns, and detail lines, and decides through `decl`
/// whether it pauses.
pub fn register_inventory_screen(screens: &mut Screens, decl: ScreenDecl, setup: InventorySetup) {
    screens.register(INVENTORY_SCREEN, decl, InventoryScreen::new(setup));
}

/// A widget of the inventory screen that isn't one stack's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InventoryWidget {
    /// The details panel's name of the stack.
    Title,
    /// The description.
    Description,
    /// The use action.
    Use,
    /// The equip or unequip action.
    Equip,
    /// The drop action.
    Drop,
    /// The reason a check refused the latest action.
    Reason,
    /// Leaves the open container item.
    Up,
    /// Closes the screen, and ends a transfer.
    Close,
    /// In the transfer view: moves the whole stack to the other list.
    Move,
    /// In the transfer view: asks for a count to move with a slider.
    MoveCount,
    /// In the transfer view: moves every stack of the stack's list to the other list.
    MoveAll,
    /// The count slider, from 1 to the stack's count. It takes the place of the move-count
    /// action, whose ID and focus it keeps.
    CountSlider,
    /// The count the slider is at.
    Count,
    /// Moves the count the slider is at.
    CountConfirm,
    /// Leaves the count slider, moving nothing.
    CountCancel,
}

fn body() -> WidgetId {
    WidgetId::root(INVENTORY_SCREEN).child(BODY)
}

fn details() -> WidgetId {
    body().child(MAIN).child(DETAILS)
}

impl InventoryWidget {
    fn key(self) -> Key {
        Key::Name(match self {
            Self::Title => "title",
            Self::Description => "description",
            Self::Use => "use",
            Self::Equip => "equip",
            Self::Drop => "drop",
            Self::Reason => "reason",
            Self::Up => "up",
            Self::Close => "close",
            Self::Move => "move",
            Self::MoveCount | Self::CountSlider => "move_count",
            Self::MoveAll => "move_all",
            Self::Count => "count",
            Self::CountConfirm => "count_confirm",
            Self::CountCancel => "count_cancel",
        })
    }

    /// Its ID.
    pub fn id(self) -> WidgetId {
        match self {
            Self::Title | Self::Description | Self::Reason => details().child(self.key()),
            Self::Use
            | Self::Equip
            | Self::Drop
            | Self::Move
            | Self::MoveCount
            | Self::MoveAll
            | Self::CountSlider
            | Self::Count
            | Self::CountConfirm
            | Self::CountCancel => details().child(ACTIONS).child(self.key()),
            Self::Up => body().child(MAIN).child(LIST).child(self.key()),
            Self::Close => body().child(self.key()),
        }
    }
}

/// The ID of a tab, by its text key.
pub fn inventory_tab(name: &str) -> WidgetId {
    body().child(TABS).child(Key::text(name))
}

fn row(stack: u64) -> WidgetId {
    body()
        .child(MAIN)
        .child(LIST)
        .child(ROWS)
        .child(Key::Data(stack))
}

/// The ID of a stack's row: the button showing its name, which takes focus.
pub fn inventory_row(stack: u64) -> WidgetId {
    row(stack).child(NAME)
}

/// The ID of a row of the transfer view's other list: the button showing the stack's name.
pub fn transfer_row(stack: u64) -> WidgetId {
    body()
        .child(MAIN)
        .child(OTHER)
        .child(ROWS)
        .child(Key::Data(stack))
        .child(NAME)
}

/// The ID of a row's count, shown when the stack holds more than one.
pub fn inventory_count(stack: u64) -> WidgetId {
    row(stack).child(COUNT)
}

/// The ID of a row's equipped mark.
pub fn inventory_mark(stack: u64) -> WidgetId {
    row(stack).child(MARK)
}

/// The ID of a game's column `column`, counted from 0, in a stack's row.
pub fn inventory_cell(stack: u64, column: usize) -> WidgetId {
    row(stack).child(Key::Index(column as u32))
}

/// The ID of a game's detail line `line`, counted from 0.
pub fn inventory_line(line: usize) -> WidgetId {
    details().child(LINES).child(Key::Index(line as u32))
}

/// The text key of an item's name: its entry's `name` field (ENG-LOC, Text keys).
pub fn item_name_key(item: &str) -> String {
    format!("item.{item}.name")
}

/// The text key of an item's description.
pub fn item_description_key(item: &str) -> String {
    format!("item.{item}.description")
}

/// One stack as a row shows it.
#[derive(Debug, Clone)]
struct Row {
    id: u64,
    item: String,
    count: u32,
    equipped: bool,
    container: bool,
}

/// The stacks `carrier` carries directly that `tags` lets through, sorted by name, then by
/// persistent ID.
fn rows(world: &World, s: &Streaming, carrier: u64, tags: Option<&[String]>) -> Vec<Row> {
    let index = s.definitions().items();
    let mut out: Vec<Row> = s
        .carried_items(carrier)
        .into_iter()
        .filter_map(|id| {
            let item = s.item_entry(id)?;
            let info = index.item(&item);
            if let Some(tags) = tags
                && !info.is_some_and(|i| i.tags.iter().any(|t| tags.contains(t)))
            {
                return None;
            }
            Some(Row {
                id,
                count: s.count_of(world, id),
                equipped: s.equipped_slot(world, id).is_some(),
                container: info.is_some_and(|i| !i.accepts.is_empty()),
                item,
            })
        })
        .collect();
    out.sort_by_cached_key(|r| (item_name_key(&r.item), r.id));
    out
}

/// What the details panel offers for the selected stack.
struct Offer {
    row: Row,
    described: bool,
    /// Whether its entry has a use block, and if so, whether the use is available.
    usable: Option<bool>,
    /// The slot an equip puts it in, if it can be equipped from here.
    slot: Option<String>,
}

fn offer(world: &World, row: Row, nested: bool) -> Option<Offer> {
    let s = world.try_resource::<Streaming>()?;
    let player = s.player_id()?;
    let info = s.definitions().items().item(&row.item);
    let usable = s
        .definitions()
        .use_of(&row.item)
        .map(|_| use_available(world, player, row.id).is_ok());
    // Only a stack its carrier holds directly can be equipped (ENG-ENT, Equipment): the
    // first slot it fits that is empty, else its first.
    let slots = info.map(|i| i.slots.as_slice()).unwrap_or_default();
    let slot = (!nested)
        .then(|| {
            slots
                .iter()
                .find(|slot| s.in_slot(world, player, slot).is_none())
                .or(slots.first())
                .cloned()
        })
        .flatten();
    Some(Offer {
        described: info.is_some_and(|i| i.described),
        usable,
        slot,
        row,
    })
}

/// The count slider of a move: the stack, and the count it is at, from 1 to the stack's.
#[derive(Debug, Clone, Copy)]
struct Counting {
    stack: u64,
    count: u32,
}

/// Where the selected stack is listed in the transfer view, and the carrier of the list
/// opposite it, where its moves go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    /// The player's list, or the open container item's.
    Own { to: Option<u64> },
    /// The other carrier's list.
    Other { to: u64 },
}

struct InventoryScreen {
    setup: InventorySetup,
    /// The tab shown: 0 for "all", then the game's tabs.
    tab: usize,
    /// The open container items, the outermost first.
    inside: Vec<u64>,
    /// The stack the details panel shows: the latest focused row.
    selected: Option<u64>,
    /// The reason the latest refused action shows, until the next action.
    reason: Option<String>,
    /// The count slider shown in place of the actions.
    counting: Option<Counting>,
}

impl InventoryScreen {
    fn new(setup: InventorySetup) -> Self {
        Self {
            setup,
            tab: 0,
            inside: Vec::new(),
            selected: None,
            reason: None,
            counting: None,
        }
    }

    fn tags(&self) -> Option<&[String]> {
        let tab = self.tab.checked_sub(1)?;
        self.setup.tabs.get(tab).map(|t| t.tags.as_slice())
    }

    /// The carrier of the list shown and its rows, after dropping the open containers that
    /// left the chain.
    fn list(&mut self, world: &World) -> Option<(u64, Vec<Row>)> {
        let s = world.try_resource::<Streaming>()?;
        let player = s.player_id()?;
        let mut carrier = player;
        let mut kept = 0;
        for &c in &self.inside {
            if s.carrier_of(c) != Some(carrier) {
                break;
            }
            carrier = c;
            kept += 1;
        }
        self.inside.truncate(kept);
        Some((carrier, rows(world, &s, carrier, self.tags())))
    }

    /// The rows of the transfer's other carrier.
    fn other_list(&self, world: &World, carrier: u64) -> Vec<Row> {
        let Some(s) = world.try_resource::<Streaming>() else {
            return Vec::new();
        };
        rows(world, &s, carrier, self.tags())
    }

    /// The text of each of the game's columns for a stack.
    fn cells(&self, world: Option<&World>, stack: u64, t: ShownTexts<'_>) -> Vec<String> {
        let Some(world) = world else {
            return Vec::new();
        };
        let columns = self.setup.columns.iter();
        columns.map(|c| (c.text)(world, stack, t)).collect()
    }

    /// Back leaves the count slider, then the open container item, then ends the transfer;
    /// without any of them, it closes the screen.
    fn back(&mut self, cx: &mut ScreenCx<'_>, transfer: bool) {
        if self.counting.take().is_none() && self.inside.pop().is_none() && transfer {
            end_transfer(cx);
        }
    }
}

/// Ends the transfer and closes the screen.
fn end_transfer(cx: &mut ScreenCx<'_>) {
    cx.command(UiCommand::new("end_transfer", |w| {
        w.remove_resource::<Transfer>();
        Ok(())
    }));
    cx.close(INVENTORY_SCREEN);
}

impl ScreenCode for InventoryScreen {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, s: &mut Screen<'_>) {
        if cx.opened() {
            self.counting = None;
        }
        if let Some(reason) = cx.refusal() {
            self.reason = Some(reason);
        }
        let world = cx.world();
        let transfer = world
            .and_then(|w| w.try_resource::<Transfer>())
            .map(|t| t.carrier);
        if cx.back() {
            self.back(cx, transfer.is_some());
        }
        let body = Decl::new()
            .key(BODY)
            .style("box")
            .gap(16.0)
            .width(Length::Units(if transfer.is_some() {
                1840.0
            } else {
                1400.0
            }));
        let t = cx.texts();
        s.panel(body, |s| {
            s.label(Decl::new().style("heading"), &t.engine(TITLE));
            self.tabs(s, t);
            let (carrier, rows) = world.and_then(|w| self.list(w)).unwrap_or((0, Vec::new()));
            let other = transfer
                .zip(world)
                .map(|(c, w)| self.other_list(w, c))
                .unwrap_or_default();
            let nested = !self.inside.is_empty();
            if self.counting.is_some() || nested || transfer.is_some() {
                cx.handle_back();
            }
            let main = Decl::new().key(MAIN).row().gap(24.0);
            s.panel(main, |s| {
                let list = Decl::new().key(LIST).gap(4.0).grow(1.0);
                let mut opened = None;
                s.panel(list, |s| {
                    if !self.inside.is_empty()
                        && s.text_button(
                            Decl::new().key(InventoryWidget::Up.key()),
                            &t.engine(UP_TEXT),
                        )
                        .activated
                    {
                        self.inside.pop();
                    }
                    self.headings(s, t);
                    let mut selected = None;
                    s.list(rows_decl(), rows.len(), ROW_HEIGHT, |s, i| {
                        let r = &rows[i];
                        let cells = self.cells(world, r.id, t);
                        let response = declare_row(s, t, r, &cells, i == 0);
                        if response.focused {
                            selected = Some(r.id);
                        }
                        if response.activated && r.container {
                            opened = Some(r.id);
                        }
                    });
                    self.selected = selected.or(self.selected);
                });
                if let Some(c) = opened {
                    self.inside.push(c);
                }
                if transfer.is_some() {
                    s.panel(Decl::new().key(OTHER).gap(4.0).grow(1.0), |s| {
                        self.headings(s, t);
                        let mut selected = None;
                        s.list(rows_decl(), other.len(), ROW_HEIGHT, |s, i| {
                            let r = &other[i];
                            let cells = self.cells(world, r.id, t);
                            if declare_row(s, t, r, &cells, false).focused {
                                selected = Some(r.id);
                            }
                        });
                        self.selected = selected.or(self.selected);
                    });
                }
                // The details show the latest focused stack, else the first of the player's.
                let own = self
                    .selected
                    .and_then(|id| rows.iter().find(|r| r.id == id));
                let theirs = self
                    .selected
                    .and_then(|id| other.iter().find(|r| r.id == id));
                let (row, side, list) = match (own, theirs, transfer) {
                    (None, Some(r), Some(_)) => (Some(r), Side::Other { to: carrier }, &other),
                    _ => (own.or(rows.first()), Side::Own { to: transfer }, &rows),
                };
                if self
                    .counting
                    .is_some_and(|c| Some(c.stack) != row.map(|r| r.id))
                {
                    self.counting = None;
                }
                let offer = row
                    .zip(world)
                    .and_then(|(r, w)| offer(w, r.clone(), nested));
                let all: Vec<(u64, u32)> = list.iter().map(|r| (r.id, r.count)).collect();
                self.details(cx, s, world, offer.as_ref(), side, all);
            });
            let close = Decl::new().key(InventoryWidget::Close.key());
            if s.text_button(close, &t.engine(CLOSE_TEXT)).activated {
                if transfer.is_some() {
                    end_transfer(cx);
                } else {
                    cx.close(INVENTORY_SCREEN);
                }
            }
        });
    }
}

/// A list of stacks: 12 rows in view, the rest scrolled to.
fn rows_decl() -> Decl {
    Decl::new()
        .key(ROWS)
        .gap(ROW_GAP)
        .height(Length::Units(LIST_HEIGHT))
}

/// Declares a stack's row: its name as a button, its count when above one, its equipped
/// mark, and the game's cells. The first row is the default focus.
fn declare_row(
    s: &mut Screen<'_>,
    t: ShownTexts<'_>,
    r: &Row,
    cells: &[String],
    first: bool,
) -> mudwright_ui::Response {
    let mut response = None;
    let decl = Decl::new()
        .key(Key::Data(r.id))
        .row()
        .gap(12.0)
        .height(Length::Units(ROW_HEIGHT));
    s.panel(decl, |s| {
        let mut name = Decl::new().key(NAME).grow(1.0);
        if first {
            name = name.default_focus();
        }
        response = Some(s.text_button(name, &t.content(&item_name_key(&r.item))));
        let fixed = |key, width| Decl::new().key(key).width(Length::Units(width));
        if r.count > 1 {
            s.label(fixed(COUNT, 80.0), &count_text(t, r.count));
        }
        if r.equipped {
            s.label(fixed(MARK, 160.0), &t.engine(EQUIPPED_TEXT));
        }
        for (c, text) in cells.iter().enumerate() {
            s.label(fixed(Key::Index(c as u32), 140.0), text);
        }
    });
    response.unwrap_or(mudwright_ui::Response {
        id: inventory_row(r.id),
        focused: false,
        activated: false,
        step: 0,
        edited: false,
    })
}

impl InventoryScreen {
    fn tabs(&mut self, s: &mut Screen<'_>, t: ShownTexts<'_>) {
        let group = FocusGroup {
            wrap: false,
            remember: true,
        };
        let tabs = Decl::new().key(TABS).row().gap(8.0).focus_group(group);
        s.panel(tabs, |s| {
            let names =
                std::iter::once(ALL_TAB).chain(self.setup.tabs.iter().map(|t| t.name.as_str()));
            for (i, name) in names.enumerate() {
                if s.text_button(Decl::new().key(Key::text(name)), &t.either(name))
                    .activated
                {
                    self.tab = i;
                }
            }
        });
    }

    fn headings(&self, s: &mut Screen<'_>, t: ShownTexts<'_>) {
        if self.setup.columns.is_empty() {
            return;
        }
        s.panel(Decl::new().key(HEADINGS).row().gap(12.0), |s| {
            s.panel(Decl::new().grow(1.0), |_| {});
            for (c, column) in self.setup.columns.iter().enumerate() {
                let decl = Decl::new()
                    .key(Key::Index(c as u32))
                    .width(Length::Units(140.0));
                s.label(decl, &t.content(&column.heading));
            }
        });
    }

    /// The details panel: the stack's name, description, and the game's lines, its actions,
    /// and the latest refusal's reason. `all` is every stack of the selected stack's list,
    /// for move all.
    fn details(
        &mut self,
        cx: &mut ScreenCx<'_>,
        s: &mut Screen<'_>,
        world: Option<&World>,
        offer: Option<&Offer>,
        side: Side,
        all: Vec<(u64, u32)>,
    ) {
        let panel = Decl::new()
            .key(DETAILS)
            .gap(12.0)
            .width(Length::Units(520.0));
        let t = cx.texts();
        s.panel(panel, |s| {
            let (Some(o), Some(world)) = (offer, world) else {
                return;
            };
            let key = |w: InventoryWidget| Decl::new().key(w.key());
            s.label(
                key(InventoryWidget::Title).style("heading"),
                &t.content(&item_name_key(&o.row.item)),
            );
            if o.described {
                s.label(
                    key(InventoryWidget::Description),
                    &t.content(&item_description_key(&o.row.item)),
                );
            }
            s.panel(Decl::new().key(LINES).gap(4.0), |s| {
                for (n, line) in self.setup.details.iter().enumerate() {
                    s.label(
                        Decl::new().key(Key::Index(n as u32)),
                        &line(world, o.row.id, t),
                    );
                }
            });
            let mut command = None;
            // The count slider stacks its widgets, so left and right stay with the slider.
            let mut actions = Decl::new().key(ACTIONS).gap(8.0);
            if self.counting.is_none() {
                actions = actions.row();
            }
            s.panel(actions, |s| {
                let id = o.row.id;
                let to = match side {
                    Side::Own { to } => to,
                    Side::Other { to } => Some(to),
                };
                if let (Some(to), Some(counting)) = (to, &mut self.counting) {
                    match count_slider(s, t, counting, o.row.count, to) {
                        Slid::Stay => {}
                        Slid::Move(c) => {
                            command = Some(c);
                            self.counting = None;
                        }
                        Slid::Cancel => self.counting = None,
                    }
                    return;
                }
                if let Some(to) = to {
                    let count = o.row.count;
                    if s.text_button(key(InventoryWidget::Move), &t.engine(MOVE_TEXT))
                        .activated
                    {
                        command = Some(UiCommand::new("move", move |w| {
                            move_stack(w, id, to, count)
                        }));
                    }
                    if count > 1
                        && s.text_button(
                            key(InventoryWidget::MoveCount),
                            &t.engine(MOVE_COUNT_TEXT),
                        )
                        .activated
                    {
                        self.counting = Some(Counting {
                            stack: id,
                            count: 1,
                        });
                    }
                    if s.text_button(key(InventoryWidget::MoveAll), &t.engine(MOVE_ALL_TEXT))
                        .activated
                    {
                        command = Some(UiCommand::new("move_all", move |w| {
                            all.iter()
                                .try_for_each(|&(stack, count)| move_stack(w, stack, to, count))
                        }));
                    }
                }
                if matches!(side, Side::Other { .. }) {
                    return;
                }
                if let Some(available) = o.usable {
                    let decl = key(InventoryWidget::Use).disabled(!available);
                    if s.text_button(decl, &t.engine(USE_TEXT)).activated {
                        command = Some(UiCommand::new("use", move |w| use_stack(w, id)));
                    }
                }
                if o.row.equipped && self.inside.is_empty() {
                    if s.text_button(key(InventoryWidget::Equip), &t.engine(UNEQUIP_TEXT))
                        .activated
                    {
                        command = Some(UiCommand::new("unequip", move |w| unequip_stack(w, id)));
                    }
                } else if let Some(slot) = o.slot.clone()
                    && s.text_button(key(InventoryWidget::Equip), &t.engine(EQUIP_TEXT))
                        .activated
                {
                    command = Some(UiCommand::new("equip", move |w| equip_stack(w, id, &slot)));
                }
                let count = o.row.count;
                if s.text_button(key(InventoryWidget::Drop), &t.engine(DROP_TEXT))
                    .activated
                {
                    command = Some(UiCommand::new("drop", move |w| drop_stack(w, id, count)));
                }
            });
            if let Some(command) = command {
                self.reason = None;
                cx.command(command);
            }
            if let Some(reason) = &self.reason {
                s.label(key(InventoryWidget::Reason), &t.content(reason));
            }
        });
    }
}

/// A count as a row or the count slider shows it, in the language's separators.
fn count_text(t: ShownTexts<'_>, count: u32) -> String {
    let count = Arg::Number(Number::Int(count.into()));
    t.engine_with(COUNT_TEXT, &[("count", count)])
}

/// What the player did with the count slider in a frame.
enum Slid {
    Stay,
    Move(UiCommand),
    Cancel,
}

/// The count slider in place of the actions: left and right step the count between 1 and
/// the stack's `max`, confirm moves it to `to`, and cancel leaves the slider.
fn count_slider(
    s: &mut Screen<'_>,
    t: ShownTexts<'_>,
    counting: &mut Counting,
    max: u32,
    to: u64,
) -> Slid {
    let key = |w: InventoryWidget| Decl::new().key(w.key());
    counting.count = counting.count.clamp(1, max.max(1));
    let slider = key(InventoryWidget::CountSlider).width(Length::Units(240.0));
    let step = s.slider(slider, counting.count, max).step;
    let stepped = i64::from(counting.count) + i64::from(step);
    counting.count = u32::try_from(stepped.clamp(1, i64::from(max.max(1)))).unwrap_or(1);
    s.label(key(InventoryWidget::Count), &count_text(t, counting.count));
    let mut slid = Slid::Stay;
    if s.text_button(key(InventoryWidget::CountConfirm), &t.engine(MOVE_TEXT))
        .activated
    {
        let (stack, count) = (counting.stack, counting.count);
        slid = Slid::Move(UiCommand::new("move", move |w| {
            move_stack(w, stack, to, count)
        }));
    }
    if s.text_button(key(InventoryWidget::CountCancel), &t.engine(CANCEL_TEXT))
        .activated
    {
        slid = Slid::Cancel;
    }
    slid
}

#[cfg(test)]
mod tests;
