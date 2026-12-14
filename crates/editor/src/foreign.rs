//! Edits to entries that another content root declares: patches in the target root, the
//! fields they mark, reverting them, and the replacement an edit that removes something
//! needs (ENG-EDIT, Content roots; ADR-0031).

use mudwright_content::{Entry, KindRegistry, Value, ValueKind, parse_source};

use crate::rename::RootFiles;
use crate::{Commit, EditError, EntryOp};

/// The keys of an entry that are its identity and markers, not its fields.
const MARKERS: [&str; 3] = ["id", "patch", "replace"];

/// What the editor offers for an entry, by where its root stands in load order against the
/// target root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// The target root declares it: it is edited in place.
    Own,
    /// A root before the target declares it: it is edited through a patch, or a copy.
    Patch,
    /// A root after the target declares it, or an inactive one: no edit or copy command.
    ReadOnly,
}

impl Access {
    /// Whether the entry offers edit commands.
    pub fn can_edit(self) -> bool {
        self != Self::ReadOnly
    }

    /// Whether the entry offers a copy command into the target root.
    pub fn can_copy(self) -> bool {
        self == Self::Patch
    }
}

/// The active content roots in load order, and the target root's place among them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roots {
    order: Vec<String>,
    target: usize,
}

impl Roots {
    /// The game's root, then the active mods' roots in load order. The target root keeps
    /// its place in that order, or comes last when the list doesn't hold it.
    pub fn new(game: &str, mods: &[&str], target: &str) -> Self {
        let mut order: Vec<String> = std::iter::once(game)
            .chain(mods.iter().copied())
            .map(str::to_owned)
            .collect();
        let target = match order.iter().position(|r| r == target) {
            Some(i) => i,
            None => {
                order.push(target.to_owned());
                order.len() - 1
            }
        };
        Self { order, target }
    }

    /// The target root.
    pub fn target(&self) -> &str {
        &self.order[self.target]
    }

    /// What the editor offers for an entry that the named root declares.
    pub fn access(&self, root: &str) -> Access {
        match self.order.iter().position(|r| r == root) {
            Some(i) if i == self.target => Access::Own,
            Some(i) if i < self.target => Access::Patch,
            _ => Access::ReadOnly,
        }
    }
}

/// An edit that needs the user's confirmation before it commits.
#[derive(Debug, Clone, PartialEq)]
pub struct Confirm {
    /// What the edit does, for the confirmation.
    pub message: String,
    /// The commit to write once confirmed; cancelling drops it.
    pub commit: Commit,
}

/// What an edit that removes a field, table key, or sub-entry gives.
#[derive(Debug, Clone, PartialEq)]
pub enum Removal {
    /// The target root's replacement holds it: the commit removes it.
    Commit(Commit),
    /// A patch can't remove it: confirming turns the patch into a replacement.
    Confirm(Confirm),
}

/// An entry from a root before the target root, with what the target root holds for it.
/// Field paths are key paths from the entry's table; where a segment names a list of
/// sub-entries, the next one is a sub-entry ID, as for `EntryOp`.
#[derive(Debug, Clone)]
pub struct Foreign {
    kind: String,
    id: String,
    /// The target root's file for the entry.
    file: String,
    /// The merged entry's fields, as the inspector shows them.
    merged: Value,
    /// The target root's patch or replacement of the entry.
    own: Option<Entry>,
}

impl Foreign {
    /// An entry of `kind` and `id`, declared in `origin`, a file path relative to its root,
    /// and merged from every active root as `merged`. Finds the target root's patch or
    /// replacement of it in any file; a new patch goes into the file with `origin`'s path.
    pub fn new(
        kind: &str,
        id: &str,
        origin: &str,
        merged: &Value,
        target: &RootFiles<'_>,
        kinds: &KindRegistry,
    ) -> Self {
        let own = target.files.iter().find_map(|(file, text)| {
            parse_source(file, text, kinds)
                .entries
                .into_iter()
                .find(|e| e.kind == kind && e.id == id && (e.patch || e.replace))
        });
        Self {
            kind: kind.to_owned(),
            id: id.to_owned(),
            file: own
                .as_ref()
                .map_or_else(|| origin.to_owned(), |e| e.file.clone()),
            merged: merged.clone(),
            own,
        }
    }

    /// The target root's file for the entry.
    pub fn file(&self) -> &str {
        &self.file
    }

    /// Whether the target root holds a replacement of the entry, so every field is its own.
    pub fn is_replaced(&self) -> bool {
        self.own.as_ref().is_some_and(|e| e.replace)
    }

    /// Whether the target root holds a patch of the entry.
    pub fn is_patched(&self) -> bool {
        self.own.as_ref().is_some_and(|e| e.patch)
    }

    /// The paths of the fields the target root sets, which the inspector marks: each field
    /// of its patch, or each field of its replacement.
    pub fn marks(&self) -> Vec<Vec<String>> {
        let mut out = Vec::new();
        if let Some(own) = &self.own {
            leaves(&own.fields, &mut Vec::new(), &mut out);
        }
        out
    }

    /// Whether the inspector marks the field at `path` or a field inside it.
    pub fn is_marked(&self, path: &[String]) -> bool {
        self.marks().iter().any(|m| m.starts_with(path))
    }

    /// Sets a field: extends the target root's patch with it, or creates the patch, holding
    /// only this field. In a replacement, sets it in place.
    pub fn set(&self, path: &[String], value: ValueKind) -> Result<Commit, EditError> {
        let label = format!("set {} of {} `{}`", path.join("."), self.kind, self.id);
        let commit = Commit::new(&label);
        let Some(own) = &self.own else {
            let mut patch = table(Vec::new());
            set_path(&mut patch, path, value, Some(&self.merged)).map_err(|m| self.invalid(m))?;
            let mut fields = vec![("patch".to_owned(), ValueKind::Bool(true))];
            fields.extend(top_fields(&patch));
            return Ok(commit.op(&self.file, self.append(fields)));
        };
        if own.replace {
            return Ok(commit.op(&self.file, self.set_op(path.to_vec(), value)));
        }
        let mut patch = own.fields.clone();
        set_path(&mut patch, path, value.clone(), Some(&self.merged))
            .map_err(|m| self.invalid(m))?;
        // The shortest prefix of the path the patch doesn't hold yet.
        let missing = (1..=path.len()).find(|&k| get_path(&own.fields, &path[..k]).is_none());
        let op = match missing {
            None => self.set_op(path.to_vec(), value),
            Some(k) => {
                let parent = get_path(&own.fields, &path[..k - 1]);
                let through_list =
                    (k..=path.len()).any(|j| get_path(&patch, &path[..j]).is_some_and(is_sub_list));
                if parent.is_some_and(is_sub_list) {
                    // A sub-entry the patch doesn't list yet: its list is written whole.
                    self.set_from(&patch, &path[..k - 1])?
                } else if through_list {
                    self.set_from(&patch, &path[..k])?
                } else {
                    // Missing tables on the way are created as dotted keys.
                    self.set_op(path.to_vec(), value)
                }
            }
        };
        Ok(commit.op(&self.file, op))
    }

    /// Reverts a marked field to the earlier roots' value by removing it from the patch.
    /// A patch with no fields left is deleted.
    pub fn revert(&self, path: &[String]) -> Result<Commit, EditError> {
        let own = match &self.own {
            Some(own) if own.patch => own,
            _ => return Err(self.invalid("the target root holds no patch of it".to_owned())),
        };
        if get_path(&own.fields, path).is_none() {
            return Err(self.invalid(format!("the patch doesn't set `{}`", path.join("."))));
        }
        let mut patch = own.fields.clone();
        remove_path(&mut patch, path, true);
        let label = format!("revert {} of {} `{}`", path.join("."), self.kind, self.id);
        let commit = Commit::new(&label);
        if top_fields(&patch).is_empty() {
            let op = EntryOp::Delete {
                kind: self.kind.clone(),
                id: self.id.clone(),
            };
            return Ok(commit.op(&self.file, op));
        }
        Ok(commit.op(&self.file, self.removal_op(&patch, path)?))
    }

    /// Removes a field, table key, or sub-entry. A patch can't, so unless the target root
    /// holds a replacement, the edit asks first, then replaces the patch with a copy of the
    /// merged entry, with the replace marker, without what was removed.
    pub fn remove(&self, path: &[String]) -> Result<Removal, EditError> {
        let label = format!("remove {} of {} `{}`", path.join("."), self.kind, self.id);
        let commit = Commit::new(&label);
        if let Some(own) = self.own.as_ref().filter(|e| e.replace) {
            let mut copy = own.fields.clone();
            if !remove_path(&mut copy, path, false) {
                return Err(self.invalid(format!("it has no `{}`", path.join("."))));
            }
            let op = self.removal_op(&copy, path)?;
            return Ok(Removal::Commit(commit.op(&self.file, op)));
        }
        let mut copy = self.merged.clone();
        if !remove_path(&mut copy, path, false) {
            return Err(self.invalid(format!("it has no `{}`", path.join("."))));
        }
        let mut commit = commit;
        if self.own.is_some() {
            commit = commit.op(
                &self.file,
                EntryOp::Delete {
                    kind: self.kind.clone(),
                    id: self.id.clone(),
                },
            );
        }
        let mut fields = vec![("replace".to_owned(), ValueKind::Bool(true))];
        fields.extend(top_fields(&copy));
        let message = format!(
            "A patch can't remove `{}`. Replace the patch with a copy of the whole {} `{}`? \
             The copy no longer follows changes to the entry's other fields.",
            path.join("."),
            self.kind,
            self.id
        );
        Ok(Removal::Confirm(Confirm {
            message,
            commit: commit.op(&self.file, self.append(fields)),
        }))
    }

    fn invalid(&self, message: String) -> EditError {
        EditError::Invalid {
            file: self.file.clone(),
            message: format!("{} entry `{}`: {message}", self.kind, self.id),
        }
    }

    fn append(&self, fields: Vec<(String, ValueKind)>) -> EntryOp {
        EntryOp::Append {
            kind: self.kind.clone(),
            id: self.id.clone(),
            fields,
        }
    }

    fn set_op(&self, path: Vec<String>, value: ValueKind) -> EntryOp {
        EntryOp::Set {
            kind: self.kind.clone(),
            id: self.id.clone(),
            path,
            value,
        }
    }

    /// Sets the field at `path` to its value in the tree `from`.
    fn set_from(&self, from: &Value, path: &[String]) -> Result<EntryOp, EditError> {
        let value =
            get_path(from, path).ok_or_else(|| self.invalid(format!("no `{}`", path.join("."))))?;
        Ok(self.set_op(path.to_vec(), value.kind.clone()))
    }

    /// The edit that takes the entry's text from holding `path` to the tree `after`, which
    /// lacks it: removes the outermost field `after` lacks, or, where that is a sub-entry,
    /// writes its list whole.
    fn removal_op(&self, after: &Value, path: &[String]) -> Result<EntryOp, EditError> {
        let mut point = path.len();
        while point > 1 && get_path(after, &path[..point - 1]).is_none() {
            point -= 1;
        }
        let parent = get_path(after, &path[..point - 1]);
        if parent.is_some_and(is_sub_list) {
            return self.set_from(after, &path[..point - 1]);
        }
        Ok(EntryOp::Remove {
            kind: self.kind.clone(),
            id: self.id.clone(),
            path: path[..point].to_vec(),
        })
    }
}

fn table(fields: Vec<(String, std::ops::Range<usize>, Value)>) -> Value {
    Value {
        kind: ValueKind::Table(fields),
        span: 0..0,
    }
}

/// Whether a value is a list of sub-entries: tables that each have a string `id`.
pub(crate) fn is_sub_list(value: &Value) -> bool {
    match &value.kind {
        ValueKind::Array(items) => {
            !items.is_empty()
                && items
                    .iter()
                    .all(|i| i.get("id").and_then(Value::as_str).is_some())
        }
        _ => false,
    }
}

/// The sub-entry with this ID in a list.
/// The item a path segment picks in a list: the sub-entry with that ID, else, in a list
/// whose item there has no ID, such as a plan's periods, the item at that index.
fn sub_index(items: &[Value], seg: &str) -> Option<usize> {
    items
        .iter()
        .position(|i| i.get("id").and_then(Value::as_str) == Some(seg))
        .or_else(|| {
            let i: usize = seg.parse().ok()?;
            items
                .get(i)
                .filter(|item| item.get("id").is_none())
                .map(|_| i)
        })
}

/// A set through an element of a list that isn't a list of sub-entries, such as a plan's
/// periods, as a set of that whole list: a patch replaces such a list whole.
pub(crate) fn through_plain_list(
    fields: &Value,
    path: &[String],
    value: ValueKind,
) -> (Vec<String>, ValueKind) {
    for k in 1..path.len() {
        let Some(list) = get_path(fields, &path[..k]) else {
            break;
        };
        if matches!(list.kind, ValueKind::Array(_)) && !is_sub_list(list) {
            let mut list = list.clone();
            if set_path(&mut list, &path[k..], value.clone(), None).is_ok() {
                return (path[..k].to_vec(), list.kind);
            }
            break;
        }
    }
    (path.to_vec(), value)
}

/// The value at a field path.
pub(crate) fn get_path<'v>(value: &'v Value, path: &[String]) -> Option<&'v Value> {
    let Some((seg, rest)) = path.split_first() else {
        return Some(value);
    };
    let next = match &value.kind {
        ValueKind::Table(_) => value.get(seg)?,
        ValueKind::Array(items) => &items[sub_index(items, seg)?],
        _ => return None,
    };
    get_path(next, rest)
}

/// Sets the value at a field path, creating what is missing on the way: a sub-entry list
/// where `shape`, the merged entry's tree, has one, a table otherwise.
pub(crate) fn set_path(
    value: &mut Value,
    path: &[String],
    new: ValueKind,
    shape: Option<&Value>,
) -> Result<(), String> {
    let Some((seg, rest)) = path.split_first() else {
        value.kind = new;
        return Ok(());
    };
    let shape = shape.and_then(|s| get_path(s, std::slice::from_ref(seg)));
    match &mut value.kind {
        ValueKind::Table(fields) => {
            let i = match fields.iter().position(|(k, _, _)| k == seg) {
                Some(i) => i,
                None => {
                    let empty = if shape.is_some_and(is_sub_list) {
                        ValueKind::Array(Vec::new())
                    } else {
                        ValueKind::Table(Vec::new())
                    };
                    let empty = Value {
                        kind: empty,
                        span: 0..0,
                    };
                    fields.push((seg.clone(), 0..0, empty));
                    fields.len() - 1
                }
            };
            set_path(&mut fields[i].2, rest, new, shape)
        }
        ValueKind::Array(items) => {
            let i = match sub_index(items, seg) {
                Some(i) => i,
                None => {
                    let id = Value {
                        kind: ValueKind::String(seg.clone()),
                        span: 0..0,
                    };
                    items.push(table(vec![("id".to_owned(), 0..0, id)]));
                    items.len() - 1
                }
            };
            if rest.first().is_some_and(|k| k == "id") {
                return Err("a sub-entry's ID changes only through a rename".to_owned());
            }
            set_path(&mut items[i], rest, new, shape)
        }
        _ => Err(format!("`{seg}` is inside a value that isn't a table")),
    }
}

/// Removes the value at a field path; false if there is none. With `prune`, a table left
/// empty and a sub-entry left with only its ID go too, as does a list left empty.
pub(crate) fn remove_path(value: &mut Value, path: &[String], prune: bool) -> bool {
    let Some((seg, rest)) = path.split_first() else {
        return false;
    };
    match &mut value.kind {
        ValueKind::Table(fields) => {
            let Some(i) = fields.iter().position(|(k, _, _)| k == seg) else {
                return false;
            };
            if rest.is_empty() {
                fields.remove(i);
                return true;
            }
            if !remove_path(&mut fields[i].2, rest, prune) {
                return false;
            }
            if prune && is_empty(&fields[i].2) {
                fields.remove(i);
            }
            true
        }
        ValueKind::Array(items) => {
            let Some(i) = sub_index(items, seg) else {
                return false;
            };
            if rest.is_empty() {
                items.remove(i);
                return true;
            }
            if !remove_path(&mut items[i], rest, prune) {
                return false;
            }
            if prune && top_fields(&items[i]).is_empty() {
                items.remove(i);
            }
            true
        }
        _ => false,
    }
}

fn is_empty(value: &Value) -> bool {
    match &value.kind {
        ValueKind::Table(fields) => fields.is_empty(),
        ValueKind::Array(items) => items.is_empty(),
        _ => false,
    }
}

/// A table's fields without the identity and markers.
fn top_fields(value: &Value) -> Vec<(String, ValueKind)> {
    match &value.kind {
        ValueKind::Table(fields) => fields
            .iter()
            .filter(|(k, _, _)| !MARKERS.contains(&k.as_str()))
            .map(|(k, _, v)| (k.clone(), v.kind.clone()))
            .collect(),
        _ => Vec::new(),
    }
}

/// The paths of the fields a tree sets: each value that is neither a table nor a list of
/// sub-entries, and each sub-entry that sets nothing but its ID.
fn leaves(value: &Value, path: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    match &value.kind {
        ValueKind::Table(fields) => {
            let mut any = false;
            for (key, _, v) in fields {
                if MARKERS.contains(&key.as_str()) {
                    continue;
                }
                any = true;
                path.push(key.clone());
                leaves(v, path, out);
                path.pop();
            }
            if !any && !path.is_empty() {
                out.push(path.clone());
            }
        }
        ValueKind::Array(items) if is_sub_list(value) => {
            for item in items {
                let id = item.get("id").and_then(Value::as_str).unwrap_or_default();
                path.push(id.to_owned());
                leaves(item, path, out);
                path.pop();
            }
        }
        _ => out.push(path.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(path: &str) -> Vec<String> {
        path.split('.').map(str::to_owned).collect()
    }

    fn tree(text: &str) -> Value {
        let t: toml::Table = text.parse().unwrap();
        convert(&toml::Value::Table(t))
    }

    fn convert(v: &toml::Value) -> Value {
        let kind = match v {
            toml::Value::Integer(i) => ValueKind::Int(*i),
            toml::Value::String(s) => ValueKind::String(s.clone()),
            toml::Value::Array(a) => ValueKind::Array(a.iter().map(convert).collect()),
            toml::Value::Table(t) => ValueKind::Table(
                t.iter()
                    .map(|(k, v)| (k.clone(), 0..0, convert(v)))
                    .collect(),
            ),
            other => panic!("unused in these tests: {other:?}"),
        };
        Value { kind, span: 0..0 }
    }

    #[test]
    fn the_target_root_keeps_its_place_in_load_order() {
        let roots = Roots::new("game", &["a", "b"], "a");
        assert_eq!(roots.access("game"), Access::Patch);
        assert_eq!(roots.access("a"), Access::Own);
        assert_eq!(roots.access("b"), Access::ReadOnly);
        let last = Roots::new("game", &["a"], "new");
        assert_eq!(last.target(), "new");
        assert_eq!(last.access("a"), Access::Patch);
        assert!(!Access::ReadOnly.can_edit() && !Access::ReadOnly.can_copy());
        assert!(!Access::Own.can_copy());
    }

    #[test]
    fn paths_reach_into_sub_entries_and_pruning_drops_what_is_left_empty() {
        let merged = tree("damage = 1\n[[parts]]\nid = \"blade\"\nsharp = 2\n");
        let mut patch = table(Vec::new());
        set_path(
            &mut patch,
            &p("parts.blade.sharp"),
            ValueKind::Int(5),
            Some(&merged),
        )
        .unwrap();
        set_path(
            &mut patch,
            &p("stats.speed"),
            ValueKind::Int(3),
            Some(&merged),
        )
        .unwrap();
        assert!(is_sub_list(get_path(&patch, &p("parts")).unwrap()));
        let mut marks = Vec::new();
        leaves(&patch, &mut Vec::new(), &mut marks);
        assert_eq!(marks, vec![p("parts.blade.sharp"), p("stats.speed")]);
        assert!(remove_path(&mut patch, &p("parts.blade.sharp"), true));
        assert!(get_path(&patch, &p("parts")).is_none());
        assert!(remove_path(&mut patch, &p("stats.speed"), true));
        assert!(top_fields(&patch).is_empty());
        assert!(
            set_path(
                &mut patch,
                &p("parts.blade.id"),
                ValueKind::Int(0),
                Some(&merged)
            )
            .is_err()
        );
    }
}
