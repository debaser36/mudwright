//! Stage 3 for one content root: all entries collected, with duplicate IDs found
//! (ENG-DATA, Validation and invalid content).

use std::collections::BTreeMap;

use crate::parse::{ContentError, Entry, parse_source};
use crate::schema::KindRegistry;

/// The checked content of one root.
#[derive(Debug, Default)]
pub struct RootReport {
    /// The entries that passed, by kind and ID.
    pub entries: BTreeMap<(String, String), Entry>,
    /// Every error found, in one run (ENG-DATA-006).
    pub errors: Vec<ContentError>,
}

/// Parses and checks every file of a root, given as (file name, text) pairs, and indexes
/// the entries. Two entries of one kind with one ID are both invalid, and the error names
/// both locations (ENG-DATA-002).
pub fn check_root(files: &[(String, String)], kinds: &KindRegistry) -> RootReport {
    let mut report = RootReport::default();
    let mut all: Vec<Entry> = Vec::new();
    for (name, text) in files {
        let parsed = parse_source(name, text, kinds);
        report.errors.extend(parsed.errors);
        all.extend(parsed.entries);
    }
    let mut by_key: BTreeMap<(String, String), Vec<Entry>> = BTreeMap::new();
    for e in all {
        by_key
            .entry((e.kind.clone(), e.id.clone()))
            .or_default()
            .push(e);
    }
    for (key, mut list) in by_key {
        if list.len() == 1 {
            if let Some(e) = list.pop() {
                report.entries.insert(key, e);
            }
            continue;
        }
        let places: Vec<String> = list
            .iter()
            .map(|e| format!("{}, {}", e.file, e.position))
            .collect();
        for e in &list {
            report.errors.push(ContentError {
                location: e.location(),
                message: format!(
                    "two `{}` entries have the ID `{}`: {}",
                    e.kind,
                    e.id,
                    places.join(" and ")
                ),
            });
        }
    }
    report
}
