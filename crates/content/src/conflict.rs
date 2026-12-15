//! Conflicts between mods' changes to one entry (ENG-MOD, Patches and conflicts; ADR-0031):
//! the field paths a replace or a patch changes, and which earlier change each one overlaps.

use std::collections::BTreeMap;
use std::fmt;

use crate::parse::Entry;
use crate::schema::{FieldType, Schema};
use crate::value::{Value, ValueKind};

/// Two mods' overlapping changes to one entry; the later mod's value wins (ENG-MOD-013).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// The content kind.
    pub kind: String,
    /// The entry ID.
    pub entry: String,
    /// The overlapping field path, such as `components.game_weapon.damage` or `steps#s2.goal`;
    /// empty for the whole entry.
    pub path: String,
    /// The earlier mod, whose value is overridden.
    pub earlier: String,
    /// The later mod, whose value is used.
    pub later: String,
}

impl fmt::Display for Conflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the `{}` entry `{}`, ", self.kind, self.entry)?;
        if self.path.is_empty() {
            write!(f, "the whole entry")?;
        } else {
            write!(f, "`{}`", self.path)?;
        }
        write!(f, ": mod `{}` overrides mod `{}`", self.later, self.earlier)
    }
}

/// Whether two field paths overlap: the same path, or one inside the other.
fn overlaps(a: &str, b: &str) -> bool {
    let inside = |outer: &str, inner: &str| {
        outer.is_empty()
            || inner == outer
            || inner
                .strip_prefix(outer)
                .is_some_and(|rest| rest.starts_with(['.', '#']))
    };
    inside(a, b) || inside(b, a)
}

/// The field paths a patch changes, following the merge rules: tables, maps, and components
/// key by key, sub-entry lists by sub-entry ID, and every other value whole.
pub(crate) fn patch_paths(fields: &Value, schema: &Schema) -> Vec<String> {
    let mut out = Vec::new();
    table_paths(fields, schema, "", &mut out);
    out
}

fn join(prefix: &str, key: &str) -> String {
    if prefix.is_empty() {
        key.to_owned()
    } else {
        format!("{prefix}.{key}")
    }
}

fn table_paths(value: &Value, schema: &Schema, prefix: &str, out: &mut Vec<String>) {
    let ValueKind::Table(t) = &value.kind else {
        out.push(prefix.to_owned());
        return;
    };
    for (key, _, v) in t {
        if prefix.is_empty() && matches!(key.as_str(), "id" | "patch" | "replace") {
            continue;
        }
        let here = join(prefix, key);
        match schema.field(key).map(|f| &f.ty) {
            Some(FieldType::Table(s)) => table_paths(v, s, &here, out),
            Some(FieldType::Map(elem)) => map_paths(v, elem, &here, out),
            Some(FieldType::Components) => {
                map_paths(v, &FieldType::Table(Schema::default()), &here, out);
            }
            Some(FieldType::SubEntries(s)) => sub_paths(v, s, &here, out),
            None if prefix.is_empty() && key == "vars" => {
                table_paths(v, &Schema::default(), &here, out);
            }
            _ => out.push(here),
        }
    }
}

fn map_paths(value: &Value, elem: &FieldType, prefix: &str, out: &mut Vec<String>) {
    let ValueKind::Table(t) = &value.kind else {
        out.push(prefix.to_owned());
        return;
    };
    for (key, _, v) in t {
        let here = join(prefix, key);
        match elem {
            FieldType::Table(s) => table_paths(v, s, &here, out),
            FieldType::Map(e) => map_paths(v, e, &here, out),
            _ => out.push(here),
        }
    }
}

fn sub_paths(value: &Value, schema: &Schema, prefix: &str, out: &mut Vec<String>) {
    let ValueKind::Array(items) = &value.kind else {
        out.push(prefix.to_owned());
        return;
    };
    for sub in items {
        let Some(id) = sub.get("id").and_then(Value::as_str) else {
            out.push(prefix.to_owned());
            continue;
        };
        let here = format!("{prefix}#{id}");
        let ValueKind::Table(t) = &sub.kind else {
            out.push(here);
            continue;
        };
        let before = out.len();
        for (key, _, v) in t.iter().filter(|(k, _, _)| k != "id") {
            let inner = join(&here, key);
            match schema.field(key).map(|f| &f.ty) {
                Some(FieldType::Table(s)) => table_paths(v, s, &inner, out),
                Some(FieldType::Map(elem)) => map_paths(v, elem, &inner, out),
                Some(FieldType::SubEntries(s)) => sub_paths(v, s, &inner, out),
                _ => out.push(inner),
            }
        }
        // A sub-entry that sets nothing but its ID still adds it.
        if out.len() == before {
            out.push(here);
        }
    }
}

/// The changes of running mods so far, by entry, in load order.
#[derive(Debug, Default)]
pub(crate) struct Changes {
    by_entry: BTreeMap<(String, String), Vec<(String, String)>>,
}

impl Changes {
    /// The field paths an entry of a mod changes: the root for a replace, the patch's paths
    /// for a patch, and none for an added entry.
    pub(crate) fn of(entry: &Entry, schema: &Schema) -> Vec<String> {
        if entry.replace {
            vec![String::new()]
        } else if entry.patch {
            patch_paths(&entry.fields, schema)
        } else {
            Vec::new()
        }
    }

    /// Records a running mod's changes to one entry, returning the conflicts they make: each
    /// change with the most recent earlier change whose path overlaps it, naming the shorter
    /// path, once per pair of mods and path.
    pub(crate) fn add(
        &mut self,
        key: &(String, String),
        mod_id: &str,
        paths: Vec<String>,
    ) -> Vec<Conflict> {
        let earlier = self.by_entry.entry(key.clone()).or_default();
        let mut found: Vec<Conflict> = Vec::new();
        for path in &paths {
            let Some((by, theirs)) = earlier
                .iter()
                .rev()
                .find(|(m, p)| m != mod_id && overlaps(p, path))
            else {
                continue;
            };
            let shorter = if theirs.len() <= path.len() {
                theirs
            } else {
                path
            };
            let conflict = Conflict {
                kind: key.0.clone(),
                entry: key.1.clone(),
                path: shorter.clone(),
                earlier: by.clone(),
                later: mod_id.to_owned(),
            };
            if !found.contains(&conflict) {
                found.push(conflict);
            }
        }
        earlier.extend(paths.into_iter().map(|p| (mod_id.to_owned(), p)));
        found
    }
}

#[cfg(test)]
mod tests;
