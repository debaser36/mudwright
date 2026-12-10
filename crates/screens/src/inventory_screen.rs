//! The engine's inventory screen (ENG-UI, Default screens, Inventory): the player's carried
//! stacks in a list sorted by name and filtered by tabs, a container item opening as a nested
//! list, a details panel for the focused stack, and the use, equip or unequip, and drop
//! actions. Every action is a UI command, and a refused one shows the check's reason. A game
//! adds tabs, columns, and detail lines when it registers the screen. The screen reads the
//! world with its streaming state lent, as a tick does, and shows text by its text key until
//! localization looks keys up.

use mudwright_ecs::World;
use mudwright_ui::{Decl, FocusGroup, Key, Length, Screen, WidgetId};
use mudwright_world::{
    Streaming, UiCommand, drop_stack, equip_stack, unequip_stack, use_available, use_stack,
};

use crate::stack::{ScreenCode, ScreenCx, ScreenDecl, Screens};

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
/// The text key of a row's equipped mark.
pub const EQUIPPED_TEXT: &str = "text.inventory_equipped";

const BODY: Key = Key::Name("body");
const TABS: Key = Key::Name("tabs");
const MAIN: Key = Key::Name("main");
const LIST: Key = Key::Name("list");
const HEADINGS: Key = Key::Name("headings");
const NAME: Key = Key::Name("name");
const COUNT: Key = Key::Name("count");
const MARK: Key = Key::Name("mark");
const DETAILS: Key = Key::Name("details");
const LINES: Key = Key::Name("lines");
const ACTIONS: Key = Key::Name("actions");

/// A function giving the text a game's column or detail line shows for a stack, by its
/// persistent ID, such as its weight or value, which the engine doesn't have (ENG-ENT).
pub type ItemText = Box<dyn Fn(&World, u64) -> String>;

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
    /// Closes the screen.
    Close,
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
        })
    }

    /// Its ID.
    pub fn id(self) -> WidgetId {
        match self {
            Self::Title | Self::Description | Self::Reason => details().child(self.key()),
            Self::Use | Self::Equip | Self::Drop => details().child(ACTIONS).child(self.key()),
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
    body().child(MAIN).child(LIST).child(Key::Data(stack))
}

/// The ID of a stack's row: the button showing its name, which takes focus.
pub fn inventory_row(stack: u64) -> WidgetId {
    row(stack).child(NAME)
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
}

impl InventoryScreen {
    fn new(setup: InventorySetup) -> Self {
        Self {
            setup,
            tab: 0,
            inside: Vec::new(),
            selected: None,
            reason: None,
        }
    }

    fn tags(&self) -> Option<&[String]> {
        let tab = self.tab.checked_sub(1)?;
        self.setup.tabs.get(tab).map(|t| t.tags.as_slice())
    }

    /// The rows of the list shown, after dropping the open containers that left the chain.
    fn list(&mut self, world: &World) -> Option<Vec<Row>> {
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
        Some(rows(world, &s, carrier, self.tags()))
    }

    /// The text of each of the game's columns for a stack.
    fn cells(&self, world: Option<&World>, stack: u64) -> Vec<String> {
        let Some(world) = world else {
            return Vec::new();
        };
        let columns = self.setup.columns.iter();
        columns.map(|c| (c.text)(world, stack)).collect()
    }
}

impl ScreenCode for InventoryScreen {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, s: &mut Screen<'_>) {
        if let Some(reason) = cx.refusal() {
            self.reason = Some(reason);
        }
        if cx.back() {
            self.inside.pop();
        }
        let world = cx.world();
        let body = Decl::new()
            .key(BODY)
            .style("box")
            .gap(16.0)
            .width(Length::Units(1400.0));
        s.panel(body, |s| {
            s.label(Decl::new().style("heading"), TITLE);
            self.tabs(s);
            let rows = world.and_then(|w| self.list(w)).unwrap_or_default();
            let nested = !self.inside.is_empty();
            let cells: Vec<Vec<String>> = rows.iter().map(|r| self.cells(world, r.id)).collect();
            // Back leaves an open container before it closes the screen.
            if !self.inside.is_empty() {
                cx.handle_back();
            }
            let main = Decl::new().key(MAIN).row().gap(24.0);
            s.panel(main, |s| {
                let list = Decl::new().key(LIST).gap(4.0).grow(1.0);
                let mut opened = None;
                s.panel(list, |s| {
                    if !self.inside.is_empty()
                        && s.text_button(Decl::new().key(InventoryWidget::Up.key()), UP_TEXT)
                            .activated
                    {
                        self.inside.pop();
                    }
                    self.headings(s);
                    for (i, (r, cells)) in rows.iter().zip(&cells).enumerate() {
                        let response = declare_row(s, r, cells, i == 0);
                        if response.focused {
                            self.selected = Some(r.id);
                        }
                        if response.activated && r.container {
                            opened = Some(r.id);
                        }
                    }
                });
                if let Some(c) = opened {
                    self.inside.push(c);
                }
                // The details show the latest focused stack, else the first.
                let row = self
                    .selected
                    .and_then(|id| rows.iter().find(|r| r.id == id))
                    .or(rows.first());
                let offer = row
                    .zip(world)
                    .and_then(|(r, w)| offer(w, r.clone(), nested));
                self.details(cx, s, world, offer.as_ref());
            });
            let close = Decl::new().key(InventoryWidget::Close.key());
            if s.text_button(close, CLOSE_TEXT).activated {
                cx.close(INVENTORY_SCREEN);
            }
        });
    }
}

/// Declares a stack's row: its name as a button, its count when above one, its equipped
/// mark, and the game's cells. The first row is the default focus.
fn declare_row(
    s: &mut Screen<'_>,
    r: &Row,
    cells: &[String],
    first: bool,
) -> mudwright_ui::Response {
    let mut response = None;
    s.panel(Decl::new().key(Key::Data(r.id)).row().gap(12.0), |s| {
        let mut name = Decl::new().key(NAME).grow(1.0);
        if first {
            name = name.default_focus();
        }
        response = Some(s.text_button(name, &item_name_key(&r.item)));
        let fixed = |key, width| Decl::new().key(key).width(Length::Units(width));
        if r.count > 1 {
            s.label(fixed(COUNT, 80.0), &r.count.to_string());
        }
        if r.equipped {
            s.label(fixed(MARK, 160.0), EQUIPPED_TEXT);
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
    })
}

impl InventoryScreen {
    fn tabs(&mut self, s: &mut Screen<'_>) {
        let group = FocusGroup {
            wrap: false,
            remember: true,
        };
        let tabs = Decl::new().key(TABS).row().gap(8.0).focus_group(group);
        s.panel(tabs, |s| {
            let names =
                std::iter::once(ALL_TAB).chain(self.setup.tabs.iter().map(|t| t.name.as_str()));
            for (i, name) in names.enumerate() {
                if s.text_button(Decl::new().key(Key::text(name)), name)
                    .activated
                {
                    self.tab = i;
                }
            }
        });
    }

    fn headings(&self, s: &mut Screen<'_>) {
        if self.setup.columns.is_empty() {
            return;
        }
        s.panel(Decl::new().key(HEADINGS).row().gap(12.0), |s| {
            s.panel(Decl::new().grow(1.0), |_| {});
            for (c, column) in self.setup.columns.iter().enumerate() {
                let decl = Decl::new()
                    .key(Key::Index(c as u32))
                    .width(Length::Units(140.0));
                s.label(decl, &column.heading);
            }
        });
    }

    /// The details panel: the stack's name, description, and the game's lines, its actions,
    /// and the latest refusal's reason.
    fn details(
        &mut self,
        cx: &mut ScreenCx<'_>,
        s: &mut Screen<'_>,
        world: Option<&World>,
        offer: Option<&Offer>,
    ) {
        let panel = Decl::new()
            .key(DETAILS)
            .gap(12.0)
            .width(Length::Units(520.0));
        s.panel(panel, |s| {
            let (Some(o), Some(world)) = (offer, world) else {
                return;
            };
            let key = |w: InventoryWidget| Decl::new().key(w.key());
            s.label(
                key(InventoryWidget::Title).style("heading"),
                &item_name_key(&o.row.item),
            );
            if o.described {
                s.label(
                    key(InventoryWidget::Description),
                    &item_description_key(&o.row.item),
                );
            }
            s.panel(Decl::new().key(LINES).gap(4.0), |s| {
                for (n, line) in self.setup.details.iter().enumerate() {
                    s.label(
                        Decl::new().key(Key::Index(n as u32)),
                        &line(world, o.row.id),
                    );
                }
            });
            let mut command = None;
            s.panel(Decl::new().key(ACTIONS).row().gap(8.0), |s| {
                let id = o.row.id;
                if let Some(available) = o.usable {
                    let decl = key(InventoryWidget::Use).disabled(!available);
                    if s.text_button(decl, USE_TEXT).activated {
                        command = Some(UiCommand::new("use", move |w| use_stack(w, id)));
                    }
                }
                if o.row.equipped && self.inside.is_empty() {
                    if s.text_button(key(InventoryWidget::Equip), UNEQUIP_TEXT)
                        .activated
                    {
                        command = Some(UiCommand::new("unequip", move |w| unequip_stack(w, id)));
                    }
                } else if let Some(slot) = o.slot.clone()
                    && s.text_button(key(InventoryWidget::Equip), EQUIP_TEXT)
                        .activated
                {
                    command = Some(UiCommand::new("equip", move |w| equip_stack(w, id, &slot)));
                }
                let count = o.row.count;
                if s.text_button(key(InventoryWidget::Drop), DROP_TEXT)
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
                s.label(key(InventoryWidget::Reason), reason);
            }
        });
    }
}

#[cfg(test)]
mod tests;
