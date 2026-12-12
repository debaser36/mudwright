//! Text keys (ENG-LOC, Text keys): the `text` content kind, the key of each player-visible
//! text field, and which content root each key of the active content shows from, so equal
//! keys in different roots never clash and a replacement with unchanged text keeps the
//! replaced root's translations.

use std::collections::BTreeMap;

use crate::parse::Entry;
use crate::schema::{ContentKind, Field, FieldType, KindRegistry, Schema};
use crate::translation::DefaultMessages;
use crate::value::{Value, ValueKind};

/// The engine's content kind whose entries hold one message each, which code shows by the
/// key `text.<entry ID>`.
pub const TEXT_KIND: &str = "text";
/// The root name of the game's content.
pub const GAME_ROOT: &str = "game";
/// The root name of the engine's own strings, built into the engine in English.
pub const ENGINE_ROOT: &str = "engine";

/// One player-visible text of an entry: its text key, its default-language message, and the
/// byte offset of the message in the entry's file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextField {
    /// The text key.
    pub key: String,
    /// The default-language message, as written.
    pub text: String,
    /// The byte offset of the message in the entry's file.
    pub at: usize,
    /// The values code passes to the message by name, where its kind declares them.
    pub values: Vec<String>,
    /// Context for translators that the export writes, such as a dialogue line's speaker.
    pub notes: Vec<String>,
}

/// The `text` kind: a message, and the names of the values code passes to it (ENG-LOC,
/// Failures).
pub fn text_kind() -> ContentKind {
    ContentKind {
        name: TEXT_KIND.to_owned(),
        schema: Schema::new(vec![
            Field::required("message", FieldType::PlayerText),
            Field::optional("values", FieldType::List(Box::new(FieldType::Text))),
        ]),
        cook_version: 1,
        check: None,
    }
}

/// The text key of a `text` entry: `text.` and its ID.
pub(crate) fn text_entry_keys(entry: &Entry) -> Vec<TextField> {
    let Some(message) = entry.fields.get("message") else {
        return Vec::new();
    };
    let Some(text) = message.as_str() else {
        return Vec::new();
    };
    let values = match entry.fields.get("values").map(|v| &v.kind) {
        Some(ValueKind::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    };
    vec![TextField {
        key: format!("{TEXT_KIND}.{}", entry.id),
        text: text.to_owned(),
        at: message.span.start,
        values,
        notes: Vec::new(),
    }]
}

/// Every player-visible text of an entry with its key: the kind's own keys if it registered
/// them, and otherwise keys derived from kind, entry ID, sub-entry ID, and field, joined
/// with dots, such as `quest.missing_smith.ask_around.journal`. Text in a plain list or a
/// map has no key.
pub fn entry_texts(entry: &Entry, kinds: &KindRegistry) -> Vec<TextField> {
    if let Some(keys) = kinds.text_keys(&entry.kind) {
        return keys(entry);
    }
    let mut out = Vec::new();
    if let Some(kind) = kinds.get(&entry.kind) {
        derive(
            &format!("{}.{}", entry.kind, entry.id),
            &entry.fields,
            &kind.schema,
            &mut out,
        );
    }
    out
}

fn derive(prefix: &str, fields: &Value, schema: &Schema, out: &mut Vec<TextField>) {
    for field in &schema.fields {
        let Some(value) = fields.get(&field.name) else {
            continue;
        };
        match (&field.ty, &value.kind) {
            (FieldType::PlayerText, ValueKind::String(text)) => out.push(TextField {
                key: format!("{prefix}.{}", field.name),
                text: text.clone(),
                at: value.span.start,
                values: Vec::new(),
                notes: Vec::new(),
            }),
            (FieldType::Table(s), _) => derive(&format!("{prefix}.{}", field.name), value, s, out),
            (FieldType::SubEntries(s), ValueKind::Array(items)) => {
                for item in items {
                    if let Some(id) = item.get("id").and_then(Value::as_str) {
                        derive(&format!("{prefix}.{id}"), item, s, out);
                    }
                }
            }
            _ => {}
        }
    }
}

/// The texts of the content stack while it is built: every root's messages, and the roots
/// each key of the active content shows from.
#[derive(Debug, Clone, Default)]
pub(crate) struct StackTexts {
    /// Every accepted layer's messages, as (root, key, text).
    all: Vec<(String, String, String)>,
    /// Each active key's roots, its own first, and its message.
    shown: BTreeMap<String, (Vec<String>, String)>,
    /// The keys each active entry shows, by kind and ID.
    by_entry: BTreeMap<(String, String), Vec<String>>,
}

impl StackTexts {
    /// Adds a new entry's texts, or a replacement's, which drops the replaced entry's keys.
    /// A replacement's text identical to the replaced one keeps that one's roots after its
    /// own, so their translations still apply.
    pub(crate) fn put(&mut self, root: &str, entry: &Entry, kinds: &KindRegistry) {
        let id = (entry.kind.clone(), entry.id.clone());
        let mut replaced = BTreeMap::new();
        for key in self.by_entry.remove(&id).unwrap_or_default() {
            if let Some(old) = self.shown.remove(&key) {
                replaced.insert(key, old);
            }
        }
        let mut keys = Vec::new();
        for t in entry_texts(entry, kinds) {
            let mut roots = vec![root.to_owned()];
            if let Some((old_roots, old_text)) = replaced.get(&t.key)
                && *old_text == t.text
            {
                roots.extend(old_roots.iter().filter(|r| *r != root).cloned());
            }
            self.add(root, roots, &t, &mut keys);
        }
        self.by_entry.insert(id, keys);
    }

    /// Adds a patch's texts: the fields it sets have its root's keys, and the others keep
    /// theirs (ADR-0031).
    pub(crate) fn patch(&mut self, root: &str, patch: &Entry, kinds: &KindRegistry) {
        let id = (patch.kind.clone(), patch.id.clone());
        let mut keys = self.by_entry.remove(&id).unwrap_or_default();
        for t in entry_texts(patch, kinds) {
            self.add(root, vec![root.to_owned()], &t, &mut keys);
        }
        self.by_entry.insert(id, keys);
    }

    fn add(&mut self, root: &str, roots: Vec<String>, t: &TextField, keys: &mut Vec<String>) {
        self.all
            .push((root.to_owned(), t.key.clone(), t.text.clone()));
        self.shown.insert(t.key.clone(), (roots, t.text.clone()));
        if !keys.contains(&t.key) {
            keys.push(t.key.clone());
        }
    }

    /// The default-language messages of every root, with the roots each active key shows
    /// from. A message validation rejected has no entry, so none is skipped here but those.
    pub(crate) fn into_messages(self) -> DefaultMessages {
        let mut messages = DefaultMessages::new();
        for (root, key, text) in &self.all {
            // Validation checked the syntax of every accepted entry's text.
            let _ = messages.insert(root, key, text);
        }
        for (key, (roots, _)) in self.shown {
            messages.show_from(&key, roots);
        }
        messages
    }
}

#[cfg(test)]
mod tests;
