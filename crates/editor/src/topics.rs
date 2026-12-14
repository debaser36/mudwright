//! The topics the character view lists (ENG-EDIT, Dedicated views; ADR-0015): every topic
//! offered for a character entry, gathered from the dialogue entries of every content root.

use std::collections::BTreeMap;

use mudwright_content::{KindRegistry, SOURCE_EXTENSIONS, Value, ValueKind, parse_source};
use mudwright_core::Position;
use mudwright_world::dialogue::DIALOGUE_KIND;

use crate::RootFiles;

/// A topic offered for a character, where it is declared, and its condition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferedTopic {
    /// The content root that declares it.
    pub root: String,
    /// Its file, relative to the root; the text pane opens it there.
    pub file: String,
    /// Where its ID is.
    pub position: Position,
    /// Its dialogue entry.
    pub entry: String,
    /// Its ID.
    pub id: String,
    /// Its condition's source text, `None` if it has none.
    pub when: Option<String>,
    /// Its menu text, before translation.
    pub menu: String,
    /// Its menu order.
    pub order: i64,
    /// The character entry it is offered for.
    character: String,
}

/// Every topic offered for a character entry, in its menu order: by `order`, then entry ID,
/// then topic ID (ENG-DLG-002). Roots are in load order: a replaced dialogue entry offers only
/// its replacement's topics, and a patch's topics set the fields they give.
pub fn offered_topics(
    roots: &[RootFiles<'_>],
    kinds: &KindRegistry,
    character: &str,
) -> Vec<OfferedTopic> {
    let mut entries: BTreeMap<String, Vec<OfferedTopic>> = BTreeMap::new();
    for root in roots {
        for (file, text) in root.files {
            let source = file
                .rsplit_once('.')
                .is_some_and(|(_, ext)| SOURCE_EXTENSIONS.contains(&ext));
            if !source {
                continue;
            }
            let parsed = parse_source(file, text, kinds);
            for entry in parsed.entries.iter().filter(|e| e.kind == DIALOGUE_KIND) {
                let topics = entries.entry(entry.id.clone()).or_default();
                if !entry.patch {
                    topics.clear();
                }
                let Some(ValueKind::Array(items)) = entry.fields.get("topics").map(|v| &v.kind)
                else {
                    continue;
                };
                for item in items {
                    let Some(id) = item.get("id").and_then(Value::as_str) else {
                        continue;
                    };
                    let position = entry
                        .sub_entries
                        .iter()
                        .find(|s| s.field == "topics" && s.id == id)
                        .map_or_else(|| entry.position.clone(), |s| s.position.clone());
                    let i = match topics.iter().position(|t| t.id == id) {
                        Some(i) => i,
                        None => {
                            topics.push(OfferedTopic {
                                root: String::new(),
                                file: String::new(),
                                position: position.clone(),
                                entry: entry.id.clone(),
                                id: id.to_owned(),
                                when: None,
                                menu: String::new(),
                                order: 0,
                                character: String::new(),
                            });
                            topics.len() - 1
                        }
                    };
                    let t = &mut topics[i];
                    t.root = root.name.to_owned();
                    t.file.clone_from(file);
                    t.position = position;
                    if let Some(c) = item.get("for").and_then(Value::as_str) {
                        c.clone_into(&mut t.character);
                    }
                    if let Some(w) = item.get("when").and_then(Value::as_str) {
                        t.when = Some(w.to_owned());
                    }
                    if let Some(m) = item
                        .get("menu")
                        .and_then(|m| m.get("text"))
                        .and_then(Value::as_str)
                    {
                        m.clone_into(&mut t.menu);
                    }
                    if let Some(ValueKind::Int(o)) = item.get("order").map(|o| &o.kind) {
                        t.order = *o;
                    }
                }
            }
        }
    }
    let mut out: Vec<OfferedTopic> = entries
        .into_values()
        .flatten()
        .filter(|t| t.character == character)
        .collect();
    out.sort_by(|a, b| (a.order, &a.entry, &a.id).cmp(&(b.order, &b.entry, &b.id)));
    out
}
