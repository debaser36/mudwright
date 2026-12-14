//! Applying a commit's entry edits to a TOML source file, and the check that no text outside
//! the edited entries changes (ENG-EDIT, Rewriting sources).

use std::collections::BTreeSet;
use std::ops::Range;

use mudwright_content::{ValueKind, is_valid_id};
use toml_edit::{
    Array, ArrayOfTables, Document, DocumentMut, InlineTable, Item, RawString, Table, TableLike,
    Value,
};

use crate::EditError;

/// An entry of a file: its content kind and entry ID.
pub type EntryKey = (String, String);

/// A byte range of a TOML text and the entry it belongs to, `None` for text no entry owns.
pub type EntryRange = (Range<usize>, Option<EntryKey>);

/// One edit to the entries of a TOML source file.
#[derive(Debug, Clone, PartialEq)]
pub enum EntryOp {
    /// Sets a field of an entry, given as a key path from the entry's table. Missing tables
    /// on the path are created as dotted keys, so the field stays inside the entry's text.
    /// Where a segment names a list of sub-entries, the next one picks the item with that
    /// `id`, as `["entities", "crate", "position"]` does; in a list whose items have no
    /// `id`, such as a plan's periods, it is an index, as in `["periods", "1", "at"]`.
    Set {
        kind: String,
        id: String,
        path: Vec<String>,
        value: ValueKind,
    },
    /// Appends items to a list field of an entry, as `Set` finds a field, and creates the
    /// list if the entry has none. The items it holds keep their text; a new list holds one
    /// item per line.
    Push {
        kind: String,
        id: String,
        path: Vec<String>,
        items: Vec<ValueKind>,
    },
    /// Removes a field of an entry, or an item of a list, named as `Set` names one.
    Remove {
        kind: String,
        id: String,
        path: Vec<String>,
    },
    /// Deletes an entry, with the comments and blank lines above it. A file left with no
    /// text but whitespace is removed.
    Delete { kind: String, id: String },
    /// Appends a new entry with these fields at the end of the file, after a blank line.
    Append {
        kind: String,
        id: String,
        fields: Vec<(String, ValueKind)>,
    },
}

/// The shortest decimal text that reads back as the same float, written as a TOML float
/// (ENG-EDIT, Edits reach sources on commit).
pub fn float_text(f: f64) -> String {
    let mut s = format!("{f}");
    if !s.contains(['.', 'e', 'i', 'n']) {
        s.push_str(".0");
    }
    s
}

/// Applies one file's edits to its text, `None` for a file that doesn't exist yet: the
/// `Set` and `Remove` edits first, through one `toml_edit` document, then the appends.
/// Refuses the commit if text outside the edited entries would change.
pub fn apply(file: &str, old: Option<&str>, ops: &[EntryOp]) -> Result<String, EditError> {
    let invalid = |message: String| EditError::Invalid {
        file: file.to_owned(),
        message,
    };
    let syntax = |e: toml_edit::TomlError| EditError::Syntax {
        file: file.to_owned(),
        message: e.message().to_owned(),
    };
    let mut text = old.unwrap_or_default().to_owned();
    let mut edited = BTreeSet::new();
    let mut doc: Option<DocumentMut> = None;
    for op in ops {
        let (kind, id, path) = match op {
            EntryOp::Set { kind, id, path, .. }
            | EntryOp::Push { kind, id, path, .. }
            | EntryOp::Remove { kind, id, path } => (kind, id, Some(path)),
            EntryOp::Delete { kind, id } => (kind, id, None),
            EntryOp::Append { .. } => continue,
        };
        if path.is_some_and(|p| p.first().is_none_or(|k| k == "id")) {
            return Err(invalid(format!(
                "entry `{id}`: an entry's ID changes only through a rename"
            )));
        }
        let doc = match &mut doc {
            Some(d) => d,
            None => doc.insert(text.parse::<DocumentMut>().map_err(syntax)?),
        };
        let missing = || invalid(format!("the file holds no {kind} entry `{id}`"));
        let done = match (op, path) {
            (EntryOp::Set { value, .. }, Some(path)) => {
                let entry = find_entry(doc, kind, id).ok_or_else(missing)?;
                to_value(value).and_then(|value| set_field(entry, path, value))
            }
            (EntryOp::Push { items, .. }, Some(path)) => {
                let entry = find_entry(doc, kind, id).ok_or_else(missing)?;
                let items: Result<Vec<Value>, String> = items.iter().map(to_value).collect();
                items.and_then(|items| push_items(entry, path, items))
            }
            (_, Some(path)) => {
                let entry = find_entry(doc, kind, id).ok_or_else(missing)?;
                remove_field(entry, path)
            }
            (_, None) => {
                if !delete_entry(doc, kind, id) {
                    return Err(missing());
                }
                Ok(())
            }
        };
        done.map_err(|m| invalid(format!("{kind} entry `{id}`: {m}")))?;
        edited.insert((kind.clone(), id.clone()));
    }
    if let Some(doc) = doc {
        let new = doc.to_string();
        if !outside_unchanged(&text, &new, &edited) {
            return Err(EditError::Reformat {
                file: file.to_owned(),
            });
        }
        text = new;
    }
    for op in ops {
        let EntryOp::Append { kind, id, fields } = op else {
            continue;
        };
        if !is_valid_id(id) {
            return Err(invalid(format!("`{id}` isn't a valid entry ID")));
        }
        let mut existing = text.parse::<DocumentMut>().map_err(syntax)?;
        if find_entry(&mut existing, kind, id).is_some() {
            return Err(invalid(format!(
                "the file already holds {kind} entry `{id}`"
            )));
        }
        let entry = entry_text(kind, id, fields).map_err(|m| invalid(format!("`{id}`: {m}")))?;
        if !text.is_empty() {
            if !text.ends_with('\n') {
                text.push('\n');
            }
            if !text.ends_with("\n\n") {
                text.push('\n');
            }
        }
        text.push_str(&entry);
    }
    Ok(text)
}

/// The entry of a kind and ID, written as `[[kind]]` or as an inline table of `kind = [...]`.
fn find_entry<'d>(doc: &'d mut DocumentMut, kind: &str, id: &str) -> Option<&'d mut dyn TableLike> {
    match doc.get_mut(kind)? {
        Item::ArrayOfTables(aot) => aot
            .iter_mut()
            .find(|t| t.get("id").and_then(Item::as_str) == Some(id))
            .map(|t| t as &mut dyn TableLike),
        Item::Value(Value::Array(items)) => items
            .iter_mut()
            .filter_map(Value::as_inline_table_mut)
            .find(|t| t.get("id").and_then(Value::as_str) == Some(id))
            .map(|t| t as &mut dyn TableLike),
        _ => None,
    }
}

/// Deletes the entry of a kind and ID, and the kind's array if it is left empty. False if
/// the file holds no such entry.
fn delete_entry(doc: &mut DocumentMut, kind: &str, id: &str) -> bool {
    let emptied = match doc.get_mut(kind) {
        Some(Item::ArrayOfTables(aot)) => {
            let found = aot
                .iter()
                .position(|t| t.get("id").and_then(Item::as_str) == Some(id));
            found.map(|i| {
                aot.remove(i);
                aot.is_empty()
            })
        }
        Some(Item::Value(Value::Array(items))) => {
            let found = items.iter().position(|v| {
                v.as_inline_table()
                    .and_then(|t| t.get("id"))
                    .and_then(Value::as_str)
                    == Some(id)
            });
            found.map(|i| {
                items.remove(i);
                items.is_empty()
            })
        }
        _ => None,
    };
    match emptied {
        None => false,
        Some(empty) => {
            if empty {
                doc.remove(kind);
            }
            true
        }
    }
}

/// Replaces a value, keeping the old one's layout where it can: its surroundings, such as a
/// comment after it; a list's line breaks, its trailing comma, and the elements it keeps; an
/// inline table's key order and spacing.
fn replace_value(old: &mut Value, new: Value) {
    let decor = old.decor().clone();
    match (&mut *old, new) {
        (Value::Array(a), Value::Array(n)) => merge_array(a, n),
        (Value::InlineTable(t), Value::InlineTable(n)) => {
            let gone: Vec<String> = t
                .iter()
                .map(|(k, _)| k.to_owned())
                .filter(|k| !n.contains_key(k))
                .collect();
            for k in gone {
                t.remove(&k);
            }
            for (k, v) in n {
                match t.get_mut(&k) {
                    Some(o) => replace_value(o, v),
                    None => {
                        t.insert(&k, v);
                    }
                }
            }
        }
        (old, new) => *old = new,
    }
    *old.decor_mut() = decor;
}

/// A list's new elements laid out as its old ones: an element it keeps keeps its text, a
/// changed one takes the layout of the old element at its place, or of the last.
fn merge_array(old: &mut Array, new: Array) {
    let olds: Vec<Value> = old.iter().cloned().collect();
    let mut used = vec![false; olds.len()];
    let mut out = Array::new();
    for (i, n) in new.into_iter().enumerate() {
        let key = canon(&n);
        let same = (0..olds.len()).find(|&j| !used[j] && canon(&olds[j]) == key);
        let mut v = match same {
            Some(j) => {
                used[j] = true;
                olds[j].clone()
            }
            None => match olds.get(i).or(olds.last()) {
                Some(t) => {
                    let mut t = t.clone();
                    replace_value(&mut t, n);
                    t
                }
                None => n,
            },
        };
        // The first element and the others are spaced differently in a one-line list.
        let moved = same.is_none_or(|j| (j == 0) != (i == 0));
        if moved && let Some(at) = olds.get(i.min(olds.len().saturating_sub(1))) {
            *v.decor_mut() = at.decor().clone();
        }
        out.push_formatted(v);
    }
    out.set_trailing(old.trailing().clone());
    out.set_trailing_comma(old.trailing_comma());
    *old = out;
}

/// A value's content without its layout, to find the elements a list keeps.
fn canon(v: &Value) -> String {
    match v {
        Value::Array(a) => format!("[{}]", a.iter().map(canon).collect::<Vec<_>>().join(",")),
        Value::InlineTable(t) => {
            let mut kv: Vec<String> = t.iter().map(|(k, v)| format!("{k}={}", canon(v))).collect();
            kv.sort();
            format!("{{{}}}", kv.join(","))
        }
        other => {
            let mut c = other.clone();
            c.decor_mut().clear();
            c.to_string()
        }
    }
}

fn set_field(table: &mut dyn TableLike, path: &[String], value: Value) -> Result<(), String> {
    let Some((key, rest)) = path.split_first() else {
        return Err("the field path is empty".to_owned());
    };
    if rest.is_empty() {
        match table.get_mut(key) {
            Some(Item::Value(old)) => replace_value(old, value),
            Some(item) => *item = Item::Value(value),
            None => {
                table.insert(key, Item::Value(value));
            }
        }
        return Ok(());
    }
    if table.get(key).is_none() {
        let mut child = Table::new();
        child.set_dotted(true);
        table.insert(key, Item::Table(child));
    }
    let (child, rest) = descend(table, key, rest)?;
    set_field(child, rest, value)
}

/// The table under `key` for the rest of a path: a table, or, where `key` holds a list of
/// sub-entries, the item whose `id` is the path's next segment, which the returned path
/// leaves out.
fn descend<'t, 'p>(
    table: &'t mut dyn TableLike,
    key: &str,
    rest: &'p [String],
) -> Result<(&'t mut dyn TableLike, &'p [String]), String> {
    let not_a_table = || format!("`{key}` isn't a table");
    let item = table.get_mut(key).ok_or_else(not_a_table)?;
    let is_list = matches!(item, Item::ArrayOfTables(_) | Item::Value(Value::Array(_)));
    if !is_list {
        let child = item.as_table_like_mut().ok_or_else(not_a_table)?;
        return Ok((child, rest));
    }
    let (id, rest) = rest
        .split_first()
        .ok_or_else(|| format!("`{key}` is a list; the path names no item"))?;
    if rest == ["id"] {
        return Err("a sub-entry's ID changes only through a rename".to_owned());
    }
    // An item without an ID, such as a plan's period, goes by its index.
    let index = |has_id: Option<bool>| id.parse::<usize>().ok().filter(|_| has_id == Some(false));
    let found: Option<&mut dyn TableLike> = match item {
        Item::ArrayOfTables(tables) => {
            let i = tables
                .iter()
                .position(|t| t.get("id").and_then(Item::as_str) == Some(id))
                .or_else(|| {
                    let at = id.parse::<usize>().ok()?;
                    index(tables.get(at).map(|t| t.contains_key("id")))
                });
            i.and_then(|i| tables.get_mut(i))
                .map(|t| t as &mut dyn TableLike)
        }
        Item::Value(Value::Array(items)) => {
            let i = items
                .iter()
                .position(|v| {
                    v.as_inline_table()
                        .and_then(|t| t.get("id"))
                        .and_then(Value::as_str)
                        == Some(id)
                })
                .or_else(|| {
                    let at = id.parse::<usize>().ok()?;
                    let item = items.get(at).and_then(Value::as_inline_table);
                    index(item.map(|t| t.contains_key("id")))
                });
            i.and_then(|i| items.get_mut(i))
                .and_then(Value::as_inline_table_mut)
                .map(|t| t as &mut dyn TableLike)
        }
        _ => None,
    };
    let found = found.ok_or_else(|| format!("`{key}` holds no item `{id}`"))?;
    Ok((found, rest))
}

/// Appends `items` to the list at `path`, laid out as the list's last item, or one per line
/// in a list it creates.
fn push_items(table: &mut dyn TableLike, path: &[String], items: Vec<Value>) -> Result<(), String> {
    let Some((key, rest)) = path.split_first() else {
        return Err("the field path is empty".to_owned());
    };
    if !rest.is_empty() {
        let (child, rest) = descend(table, key, rest)?;
        return push_items(child, rest, items);
    }
    let one_per_line = |mut v: Value| {
        v.decor_mut().set_prefix("\n    ");
        v
    };
    match table.get_mut(key) {
        None => {
            let mut list = Array::new();
            for item in items {
                list.push_formatted(one_per_line(item));
            }
            list.set_trailing("\n");
            list.set_trailing_comma(true);
            table.insert(key, Item::Value(Value::Array(list)));
        }
        Some(Item::Value(Value::Array(list))) => {
            let multiline = list
                .iter()
                .last()
                .and_then(|v| v.decor().prefix())
                .and_then(|p| p.as_str())
                .filter(|p| p.contains('\n'))
                .map(str::to_owned);
            let empty = list.is_empty();
            for (i, mut item) in items.into_iter().enumerate() {
                match &multiline {
                    Some(prefix) => item.decor_mut().set_prefix(prefix.as_str()),
                    None if empty && i == 0 => item.decor_mut().set_prefix(""),
                    None => item.decor_mut().set_prefix(" "),
                }
                list.push_formatted(item);
            }
        }
        Some(Item::ArrayOfTables(tables)) => {
            for item in items {
                let Value::InlineTable(t) = item else {
                    return Err(format!("`{key}` holds tables"));
                };
                tables.push(t.into_table());
            }
        }
        Some(_) => return Err(format!("`{key}` isn't a list")),
    }
    Ok(())
}

fn remove_field(table: &mut dyn TableLike, path: &[String]) -> Result<(), String> {
    let Some((key, rest)) = path.split_first() else {
        return Err("the field path is empty".to_owned());
    };
    if rest.is_empty() {
        return match table.remove(key) {
            Some(_) => Ok(()),
            None => Err(format!("there is no field `{key}`")),
        };
    }
    if let [item] = rest
        && remove_item(table, key, item)
    {
        return Ok(());
    }
    let (child, rest) = descend(table, key, rest)?;
    remove_field(child, rest)
}

/// Removes the item of the list under `key` that `item` names, by its `id`, or by its index
/// in a list whose items have none, as `descend` finds it. False if there is no such item.
fn remove_item(table: &mut dyn TableLike, key: &str, item: &str) -> bool {
    let index = item.parse::<usize>().ok();
    let pick = |ids: Vec<Option<String>>| {
        ids.iter()
            .position(|id| id.as_deref() == Some(item))
            .or_else(|| index.filter(|&i| ids.get(i).is_some_and(Option::is_none)))
    };
    match table.get_mut(key) {
        Some(Item::ArrayOfTables(tables)) => {
            let ids = tables
                .iter()
                .map(|t| t.get("id").and_then(Item::as_str).map(str::to_owned))
                .collect();
            let Some(i) = pick(ids) else {
                return false;
            };
            tables.remove(i);
            true
        }
        Some(Item::Value(Value::Array(items))) => {
            let ids = items
                .iter()
                .map(|v| {
                    let t = v.as_inline_table();
                    t.and_then(|t| t.get("id"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .collect();
            let Some(i) = pick(ids) else {
                return false;
            };
            let removed = items.remove(i);
            // The list's new first item takes the old first's spacing.
            if i == 0
                && let Some(first) = items.get_mut(0)
            {
                *first.decor_mut() = removed.decor().clone();
            }
            true
        }
        _ => false,
    }
}

/// A value of the general format as `toml_edit` writes it. Content can't hold a float that
/// isn't finite (ENG-DATA-036), so the field refuses one before it commits.
fn to_value(value: &ValueKind) -> Result<Value, String> {
    Ok(match value {
        ValueKind::Bool(b) => Value::from(*b),
        ValueKind::Int(i) => Value::from(*i),
        ValueKind::Float(f) if !f.is_finite() => {
            return Err("content can't hold a float that isn't finite".to_owned());
        }
        ValueKind::Float(f) => float_text(*f)
            .parse::<Value>()
            .map_err(|e| e.message().to_owned())?,
        ValueKind::String(s) => Value::from(s.as_str()),
        ValueKind::Datetime(d) => match d.parse::<Value>() {
            Ok(v @ Value::Datetime(_)) => v,
            _ => return Err(format!("`{d}` isn't a date")),
        },
        ValueKind::Array(items) => {
            let mut array = Array::new();
            for item in items {
                array.push(to_value(&item.kind)?);
            }
            Value::Array(array)
        }
        ValueKind::Table(fields) => {
            let mut table = InlineTable::new();
            for (key, _, v) in fields {
                table.insert(key, to_value(&v.kind)?);
            }
            Value::InlineTable(table)
        }
    })
}

/// A new entry's text: its `[[kind]]` header, its ID, and its fields.
fn entry_text(kind: &str, id: &str, fields: &[(String, ValueKind)]) -> Result<String, String> {
    let mut table = Table::new();
    table.insert("id", Item::Value(Value::from(id)));
    for (key, value) in fields {
        if key == "id" {
            return Err("the ID is given once, as the entry's ID".to_owned());
        }
        table.insert(key, Item::Value(to_value(value)?));
    }
    let mut entries = ArrayOfTables::new();
    entries.push(table);
    let mut doc = DocumentMut::new();
    doc.insert(kind, Item::ArrayOfTables(entries));
    Ok(doc.to_string())
}

/// The byte ranges of a TOML text and the entry each belongs to, `None` for text no entry
/// owns. A header table's range runs from the comments and blank lines before its header,
/// which `toml_edit` keeps with the header, to the next such range; the text before the first
/// header belongs to no entry, except an inline-table entry's own range inside it.
pub fn entry_ranges(text: &str) -> Result<Vec<EntryRange>, String> {
    let doc = Document::parse(text).map_err(|e| e.message().to_owned())?;
    let mut starts = Vec::new();
    let mut inline = Vec::new();
    for (kind, item) in doc.as_table().iter() {
        match item {
            Item::ArrayOfTables(aot) => {
                for t in aot.iter() {
                    let owner = t
                        .get("id")
                        .and_then(Item::as_str)
                        .map(|id| (kind.to_owned(), id.to_owned()));
                    headers(t, &owner, &mut starts);
                }
            }
            Item::Table(t) => headers(t, &None, &mut starts),
            Item::Value(Value::Array(items)) => {
                for v in items.iter() {
                    if let (Some(t), Some(span)) = (v.as_inline_table(), v.span()) {
                        let owner = t
                            .get("id")
                            .and_then(Value::as_str)
                            .map(|id| (kind.to_owned(), id.to_owned()));
                        inline.push((span, owner));
                    }
                }
            }
            _ => {}
        }
    }
    starts.sort_by_key(|(start, _)| *start);
    let first = starts.first().map_or(text.len(), |(start, _)| *start);
    let mut out = vec![(0..first, None)];
    for (i, (start, owner)) in starts.iter().enumerate() {
        let end = starts.get(i + 1).map_or(text.len(), |(next, _)| *next);
        out.push((*start..end, owner.clone()));
    }
    out.extend(inline);
    Ok(out)
}

fn headers(t: &Table, owner: &Option<EntryKey>, out: &mut Vec<(usize, Option<EntryKey>)>) {
    if !t.is_implicit()
        && !t.is_dotted()
        && let Some(span) = t.span()
    {
        let prefix = t.decor().prefix().and_then(RawString::span);
        out.push((prefix.map_or(span.start, |p| p.start), owner.clone()));
    }
    for (_, item) in t.iter() {
        match item {
            Item::Table(child) => headers(child, owner, out),
            Item::ArrayOfTables(children) => {
                for child in children.iter() {
                    headers(child, owner, out);
                }
            }
            _ => {}
        }
    }
}

/// The text outside the ranges of the given entries, joined.
fn outside(text: &str, edited: &BTreeSet<EntryKey>) -> Option<Vec<u8>> {
    let ranges = entry_ranges(text).ok()?;
    let mut cut: Vec<Range<usize>> = ranges
        .into_iter()
        .filter(|(_, owner)| owner.as_ref().is_some_and(|k| edited.contains(k)))
        .map(|(range, _)| range)
        .collect();
    cut.sort_by_key(|r| r.start);
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    for r in cut {
        if r.start > at {
            out.extend_from_slice(bytes.get(at..r.start)?);
        }
        at = at.max(r.end);
    }
    out.extend_from_slice(bytes.get(at..)?);
    Some(out)
}

/// Whether every byte outside the edited entries is the same in both texts.
fn outside_unchanged(old: &str, new: &str, edited: &BTreeSet<EntryKey>) -> bool {
    match (outside(old, edited), outside(new, edited)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(kind: &str, id: &str, path: &[&str], value: ValueKind) -> EntryOp {
        EntryOp::Set {
            kind: kind.to_owned(),
            id: id.to_owned(),
            path: path.iter().map(|s| (*s).to_owned()).collect(),
            value,
        }
    }

    const FILE: &str = "# Town.\n\n[[npc]]\nid = \"smith\"\nhp = 10 # tough\n\n# A sword.\n\
                        [[item]]\nid = \"sword\"\n[[npc]]\nid = \"baker\"\n[npc.look]\nhat = true\n";

    #[test]
    fn a_push_lays_new_items_out_as_the_list_holds_its_own_and_a_remove_takes_one_out() {
        let rock = |x: i64| {
            let v = |kind| mudwright_content::Value { kind, span: 0..0 };
            ValueKind::Table(vec![("x".to_owned(), 0..0, v(ValueKind::Int(x)))])
        };
        let push = |items: Vec<ValueKind>| EntryOp::Push {
            kind: "place".to_owned(),
            id: "p".to_owned(),
            path: vec!["scenery".to_owned()],
            items,
        };
        let remove = |i: &str| EntryOp::Remove {
            kind: "place".to_owned(),
            id: "p".to_owned(),
            path: vec!["scenery".to_owned(), i.to_owned()],
        };
        let one_line = "[[place]]\nid = \"p\"\nscenery = [{ x = 1 }] # rocks\n";
        assert_eq!(
            apply("f", Some(one_line), &[push(vec![rock(2), rock(3)])]).unwrap(),
            "[[place]]\nid = \"p\"\nscenery = [{ x = 1 }, { x = 2 }, { x = 3 }] # rocks\n"
        );
        let tables = "[[place]]\nid = \"p\"\n\n[[place.scenery]]\nx = 1\n";
        assert_eq!(
            apply("f", Some(tables), &[push(vec![rock(2)])]).unwrap(),
            "[[place]]\nid = \"p\"\n\n[[place.scenery]]\nx = 1\n\n[[place.scenery]]\nx = 2\n"
        );
        let two = "[[place]]\nid = \"p\"\nscenery = [{ x = 1 }, { x = 2 }, { x = 3 }]\n";
        assert_eq!(
            apply("f", Some(two), &[remove("2"), remove("0")]).unwrap(),
            "[[place]]\nid = \"p\"\nscenery = [{ x = 2 }]\n"
        );
        assert!(apply("f", Some(two), &[remove("3")]).is_err());
    }

    #[test]
    fn ranges_follow_headers_and_their_comments() {
        let ranges = entry_ranges(FILE).unwrap();
        let owned: Vec<(&str, Option<&str>)> = ranges
            .iter()
            .map(|(r, o)| (&FILE[r.clone()], o.as_ref().map(|k| k.1.as_str())))
            .collect();
        assert_eq!(
            owned,
            [
                ("", None),
                (
                    "# Town.\n\n[[npc]]\nid = \"smith\"\nhp = 10 # tough\n",
                    Some("smith")
                ),
                ("\n# A sword.\n[[item]]\nid = \"sword\"\n", Some("sword")),
                ("[[npc]]\nid = \"baker\"\n", Some("baker")),
                ("[npc.look]\nhat = true\n", Some("baker")),
            ]
        );
    }

    #[test]
    fn a_set_keeps_the_comment_after_the_value_and_writes_new_tables_as_dotted_keys() {
        let ops = [
            set("npc", "smith", &["hp"], ValueKind::Int(12)),
            set("npc", "smith", &["pos", "x"], ValueKind::Float(1.5)),
        ];
        let out = apply("town.toml", Some(FILE), &ops).unwrap();
        assert!(out.contains("hp = 12 # tough\npos.x = 1.5\n"), "{out}");
    }

    #[test]
    fn floats_are_written_as_the_shortest_text_that_reads_back() {
        for (f, text) in [
            (0.1, "0.1"),
            (3.0, "3.0"),
            (-0.0, "-0.0"),
            (1e21, "1000000000000000000000.0"),
        ] {
            assert_eq!(float_text(f), text);
        }
        let mut x = 0x2545_f491_u64;
        for _ in 0..1000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let f = f64::from_bits(x);
            if f.is_finite() {
                let read: f64 = toml::from_str::<toml::Table>(&format!("v = {}", float_text(f)))
                    .unwrap()["v"]
                    .as_float()
                    .unwrap();
                assert_eq!(read.to_bits(), f.to_bits());
            }
        }
    }

    #[test]
    fn an_append_goes_to_the_end_after_a_blank_line() {
        let op = EntryOp::Append {
            kind: "item".to_owned(),
            id: "axe".to_owned(),
            fields: vec![("weight".to_owned(), ValueKind::Float(2.0))],
        };
        let out = apply("town.toml", Some(FILE), std::slice::from_ref(&op)).unwrap();
        assert_eq!(
            out,
            format!("{FILE}\n[[item]]\nid = \"axe\"\nweight = 2.0\n")
        );
        let again = apply("town.toml", Some(&out), &[op]);
        assert!(matches!(again, Err(EditError::Invalid { .. })), "{again:?}");
    }

    #[test]
    fn an_edit_that_would_change_the_id_or_hold_a_non_finite_float_is_refused() {
        let id = apply(
            "t.toml",
            Some(FILE),
            &[set("npc", "smith", &["id"], ValueKind::String("x".into()))],
        );
        assert!(matches!(id, Err(EditError::Invalid { .. })), "{id:?}");
        let nan = apply(
            "t.toml",
            Some(FILE),
            &[set("npc", "smith", &["hp"], ValueKind::Float(f64::NAN))],
        );
        assert!(matches!(nan, Err(EditError::Invalid { .. })), "{nan:?}");
    }

    #[test]
    fn an_entry_written_as_an_inline_table_is_edited_in_place() {
        let text = "# Loot.\nitem = [{ id = \"coin\", worth = 1 }, { id = \"gem\" }]\n";
        let ranges = entry_ranges(text).unwrap();
        let coin = ranges
            .iter()
            .find(|(_, o)| o.as_ref().is_some_and(|k| k.1 == "coin"));
        assert_eq!(
            &text[coin.unwrap().0.clone()],
            "{ id = \"coin\", worth = 1 }"
        );
        let out = apply(
            "loot.toml",
            Some(text),
            &[set("item", "coin", &["worth"], ValueKind::Int(2))],
        );
        assert_eq!(
            out.unwrap(),
            "# Loot.\nitem = [{ id = \"coin\", worth = 2 }, { id = \"gem\" }]\n"
        );
    }
}
