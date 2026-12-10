//! Items, stacks, and starting items (ENG-ENT, Items and stacks; Starting items): the
//! `carrier` and `stack` components, `items` rows, and the stacks a row gives, each with
//! its placed ID.

use std::collections::BTreeMap;

use mudwright_content::{Checked, Value as Content, ValueKind};
use mudwright_core::serial_struct;
use mudwright_ecs::World;

use crate::define::ITEM_KIND;
use crate::ids::derived_id;

/// Most stacks one row, or one effect, makes (ENG-ENT-042, ENG-ENT-053).
pub const MAX_STACKS: u32 = 1024;

serial_struct! {
    /// Marks an entity that can carry items (ENG-ENT, Inventories and carrying).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub struct Carrier {}
}

serial_struct! {
    /// An item's stack count, at least 1 (ENG-ENT, Items and stacks).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Stack { pub count: u32 }
}

/// Registers the item components: `carrier` and `stack`.
pub fn register_item_components(world: &mut World) {
    world.register_serial::<Carrier>("carrier");
    world.register_serial::<Stack>("stack");
}

/// One row of an `items` list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The item entry.
    pub item: String,
    /// How many.
    pub count: i64,
    /// The slot it starts equipped in.
    pub equipped: Option<String>,
    /// The row's byte offset, for errors.
    pub at: usize,
}

/// The rows of an entry's or a placed entity's `items` list.
pub fn rows(items: Option<&Content>) -> Vec<Row> {
    let Some(ValueKind::Array(list)) = items.map(|v| &v.kind) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|r| {
            Some(Row {
                item: r.get("item")?.as_str()?.to_owned(),
                count: match r.get("count").map(|c| &c.kind) {
                    Some(ValueKind::Int(n)) => *n,
                    _ => 1,
                },
                equipped: r
                    .get("equipped")
                    .and_then(Content::as_str)
                    .map(str::to_owned),
                at: r.span.start,
            })
        })
        .collect()
}

/// What an item entry gives at run time beyond its components.
#[derive(Debug, Clone, Default)]
pub struct ItemInfo {
    /// Its stack limit, at least 1.
    pub limit: u32,
    /// Its own starting rows, if it is a container item.
    pub rows: Vec<Row>,
    /// Its tags.
    pub tags: Vec<String>,
    /// Whether it has a description.
    pub described: bool,
    /// What it accepts, if it is a container item.
    pub accepts: Vec<String>,
    /// The slots it fits.
    pub slots: Vec<String>,
}

/// What starting items and transfers need of each item entry.
#[derive(Debug, Clone, Default)]
pub struct ItemIndex {
    items: BTreeMap<String, ItemInfo>,
    /// The rows of every other entry that has `items`, by entry ID.
    carriers: BTreeMap<String, Vec<Row>>,
}

/// An item entry's stack limit; 1 if it gives none.
pub fn stack_limit(entry: &Content) -> i64 {
    match entry.get("stack_limit").map(|v| &v.kind) {
        Some(ValueKind::Int(n)) => *n,
        _ => 1,
    }
}

impl ItemIndex {
    /// The index of validated content.
    pub fn of<'a>(entries: impl IntoIterator<Item = &'a Checked>) -> Self {
        let mut out = Self::default();
        for c in entries {
            let e = &c.entry;
            let r = rows(e.fields.get("items"));
            if e.kind == ITEM_KIND {
                let limit = u32::try_from(stack_limit(&e.fields)).unwrap_or(1).max(1);
                out.items.insert(
                    e.id.clone(),
                    ItemInfo {
                        limit,
                        rows: r,
                        tags: tags(e, "tags"),
                        described: e.fields.get("description").is_some(),
                        accepts: tags(e, "accepts"),
                        slots: tags(e, "slots"),
                    },
                );
            } else if !r.is_empty() && e.kind != crate::place::PLACE_KIND {
                out.carriers.insert(e.id.clone(), r);
            }
        }
        out
    }

    /// An item entry's stack limit.
    pub fn limit(&self, item: &str) -> u32 {
        self.items.get(item).map_or(1, |i| i.limit)
    }

    /// An item entry's information.
    pub fn item(&self, item: &str) -> Option<&ItemInfo> {
        self.items.get(item)
    }

    /// Whether a container item entry takes an item entry: one of its tags is in the
    /// container's `accepts`.
    pub fn accepts(&self, container: &str, item: &str) -> bool {
        match (self.items.get(container), self.items.get(item)) {
            (Some(c), Some(i)) => i.tags.iter().any(|t| c.accepts.contains(t)),
            _ => false,
        }
    }

    /// The rows a defining entry gives each of its entities.
    pub fn rows_of(&self, entry: &str) -> &[Row] {
        self.items
            .get(entry)
            .map(|i| i.rows.as_slice())
            .or_else(|| self.carriers.get(entry).map(Vec::as_slice))
            .unwrap_or(&[])
    }

    /// The starting stacks of a carrier whose ID string is `key`, from its rows: each with
    /// its placed ID, and a container item's own starting stacks inside it.
    pub fn stacks(&self, key: &str, rows: &[Row]) -> Vec<StartingStack> {
        self.stacks_at(key, rows, 0)
    }

    fn stacks_at(&self, key: &str, rows: &[Row], depth: usize) -> Vec<StartingStack> {
        let mut out = Vec::new();
        for row in rows {
            let limit = i64::from(self.limit(&row.item));
            let mut left = row.count.clamp(0, limit * i64::from(MAX_STACKS));
            let mut n = 1;
            while left > 0 {
                let count = left.min(limit);
                left -= count;
                let own = if n == 1 {
                    format!("{key}/{}", row.item)
                } else {
                    format!("{key}/{}/{n}", row.item)
                };
                // A container item holds no container item, so this nests once.
                let contents = if depth < 2 {
                    self.stacks_at(&own, self.rows_of(&row.item), depth + 1)
                } else {
                    Vec::new()
                };
                out.push(StartingStack {
                    id: derived_id(&own),
                    item: row.item.clone(),
                    count: u32::try_from(count).unwrap_or(1),
                    equipped: if n == 1 { row.equipped.clone() } else { None },
                    contents,
                    key: own,
                });
                n += 1;
            }
        }
        out
    }
}

/// One starting stack a row gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartingStack {
    /// Its placed ID.
    pub id: u64,
    /// The string its ID derives from.
    pub key: String,
    /// The item entry.
    pub item: String,
    /// Its count.
    pub count: u32,
    /// The slot it starts equipped in.
    pub equipped: Option<String>,
    /// What it holds, if it is a container item.
    pub contents: Vec<StartingStack>,
}

impl StartingStack {
    /// This stack and everything inside it, each with its carrier's ID.
    pub fn flatten(&self, carrier: u64, out: &mut Vec<(u64, StartingStack)>) {
        out.push((carrier, self.clone()));
        for c in &self.contents {
            c.flatten(self.id, out);
        }
    }
}

fn tags(entry: &mudwright_content::Entry, field: &str) -> Vec<String> {
    match entry.fields.get(field).map(|v| &v.kind) {
        Some(ValueKind::Array(l)) => l
            .iter()
            .filter_map(Content::as_str)
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

fn has_carrier(table: Option<&Content>) -> bool {
    match table.map(|t| &t.kind) {
        Some(ValueKind::Table(items)) => items.iter().any(|(k, _, _)| k == "carrier"),
        _ => false,
    }
}

/// The rules on items and `items` rows that relate entries: rows name non-unique item
/// entries once each and give at most 1,024 stacks, a container item's rows match its
/// `accepts`, an item carries only through `accepts`, and a placed entity with `items`
/// has the carrier component (ENG-ENT, Inventories and carrying).
pub fn check_items(
    entries: &[&mudwright_content::Entry],
    defining: &std::collections::BTreeSet<String>,
) -> Vec<(String, mudwright_content::KindError)> {
    use mudwright_content::KindError;
    let mut out = Vec::new();
    let items: BTreeMap<&str, &mudwright_content::Entry> = entries
        .iter()
        .filter(|e| e.kind == ITEM_KIND)
        .map(|e| (e.id.as_str(), *e))
        .collect();
    let mut defs: BTreeMap<&str, Vec<&mudwright_content::Entry>> = BTreeMap::new();
    for e in entries.iter().filter(|e| defining.contains(&e.kind)) {
        defs.entry(e.id.as_str()).or_default().push(e);
    }
    let unique = |e: &mudwright_content::Entry| {
        e.fields.get("unique").and_then(Content::as_bool) == Some(true)
    };
    // The checks every list of rows gets; `accepts` is a container item's.
    let check_rows =
        |rows: &[Row], accepts: Option<&[String]>, fail: &mut dyn FnMut(usize, String)| {
            let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
            let mut slots_seen: BTreeMap<String, String> = BTreeMap::new();
            for r in rows {
                if let Some(first) = seen.insert(&r.item, r.at) {
                    let _ = first;
                    fail(
                        r.at,
                        format!("the item `{}` is listed twice; use `count`", r.item),
                    );
                }
                if r.count < 1 {
                    fail(r.at, format!("the row of `{}` has a count below 1", r.item));
                }
                let Some(item) = items.get(r.item.as_str()) else {
                    continue;
                };
                if unique(item) {
                    fail(
                        r.at,
                        format!("the unique entry `{}` can't be a starting item", r.item),
                    );
                }
                let limit = stack_limit(&item.fields).max(1);
                if r.count > limit * i64::from(MAX_STACKS) {
                    fail(
                        r.at,
                        format!(
                            "the row of `{}` gives more than {MAX_STACKS} stacks of {limit}",
                            r.item
                        ),
                    );
                }
                if let Some(slot) = &r.equipped {
                    if !tags(item, "slots").contains(slot) {
                        fail(
                            r.at,
                            format!(
                                "`{}` doesn't list the slot `{slot}` it starts equipped in",
                                r.item
                            ),
                        );
                    }
                    if r.count > limit {
                        fail(
                            r.at,
                            format!("the equipped row of `{}` gives more than one stack", r.item),
                        );
                    }
                    if let Some(other) = slots_seen.insert(slot.clone(), r.item.clone()) {
                        fail(
                            r.at,
                            format!("`{}` and `{other}` both start equipped in `{slot}`", r.item),
                        );
                    }
                }
                if let Some(accepts) = accepts
                    && !tags(item, "tags").iter().any(|t| accepts.contains(t))
                {
                    fail(
                        r.at,
                        format!("`{}` has no tag the container's `accepts` lists", r.item),
                    );
                }
            }
        };
    for e in entries.iter().filter(|e| defining.contains(&e.kind)) {
        let mut fail = |at: usize, message: String| {
            out.push((
                e.kind.clone(),
                KindError {
                    id: e.id.clone(),
                    at: Some(at),
                    message,
                    also: Vec::new(),
                    file: None,
                },
            ));
        };
        let accepts = (e.kind == ITEM_KIND).then(|| tags(e, "accepts"));
        check_rows(&rows(e.fields.get("items")), accepts.as_deref(), &mut fail);
        if e.kind == ITEM_KIND && has_carrier(e.fields.get("components")) {
            let at = e.fields.get("components").map_or(0, |c| c.span.start);
            fail(
                at,
                "an item carries only through `accepts`, not the carrier component".to_owned(),
            );
        }
    }
    // A container item can't hold another container item: the later of the two entries
    // in load order is invalid, naming both (ENG-ENT-021).
    let order = |e: &mudwright_content::Entry| {
        let (line, column) = match &e.position {
            mudwright_core::Position::LineColumn { line, column } => (*line, *column),
            _ => (0, 0),
        };
        (e.file.clone(), line, column)
    };
    let containers: Vec<&mudwright_content::Entry> = items
        .values()
        .copied()
        .filter(|e| !tags(e, "accepts").is_empty())
        .collect();
    for a in &containers {
        let accepts = tags(a, "accepts");
        for b in &containers {
            if !tags(b, "tags").iter().any(|t| accepts.contains(t)) {
                continue;
            }
            let later = if order(a) >= order(b) { a } else { b };
            let message = if a.id == b.id {
                format!("the container item `{}` accepts itself", a.id)
            } else {
                format!(
                    "the container item `{}` accepts the container item `{}`; a container item can't hold another",
                    a.id, b.id
                )
            };
            out.push((
                ITEM_KIND.to_owned(),
                KindError {
                    id: later.id.clone(),
                    at: later
                        .fields
                        .get("accepts")
                        .or(later.fields.get("tags"))
                        .map(|v| v.span.start),
                    message,
                    also: Vec::new(),
                    file: None,
                },
            ));
        }
    }
    for place in entries
        .iter()
        .filter(|e| e.kind == crate::place::PLACE_KIND)
    {
        let ValueKind::Array(list) = place
            .fields
            .get("entities")
            .map_or(&ValueKind::Bool(false), |v| &v.kind)
        else {
            continue;
        };
        for item in list {
            let own = rows(item.get("items"));
            if own.is_empty() {
                continue;
            }
            let mut fail = |at: usize, message: String| {
                out.push((
                    crate::place::PLACE_KIND.to_owned(),
                    KindError {
                        id: place.id.clone(),
                        at: Some(at),
                        message,
                        also: Vec::new(),
                        file: None,
                    },
                ));
            };
            let def = item.get("defines").and_then(Content::as_str).and_then(|d| {
                match defs.get(d).map(Vec::as_slice) {
                    Some([one]) => Some(*one),
                    _ => None,
                }
            });
            let name = item.get("id").and_then(Content::as_str).unwrap_or("");
            let carrier = has_carrier(item.get("components"))
                || def.is_some_and(|d| has_carrier(d.fields.get("components")));
            if !carrier {
                fail(
                    item.get("items").map_or(item.span.start, |v| v.span.start),
                    format!("the entity `{name}` has `items` but no carrier component"),
                );
            }
            let accepts = def
                .filter(|d| d.kind == ITEM_KIND)
                .map(|d| tags(d, "accepts"));
            check_rows(&own, accepts.as_deref(), &mut fail);
            if let Some(d) = def {
                let theirs = rows(d.fields.get("items"));
                for r in own
                    .iter()
                    .filter(|r| theirs.iter().any(|t| t.item == r.item))
                {
                    fail(
                        r.at,
                        format!(
                            "the entity `{name}` lists `{}`, which its entry `{}` lists too",
                            r.item, d.id
                        ),
                    );
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
