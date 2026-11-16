//! Stage 3 for one content root: all entries collected, with duplicate IDs found
//! (ENG-DATA, Validation and invalid content).

use std::collections::BTreeMap;

use mudwright_core::{ContentLocation, Position};

use crate::lines::LineIndex;
use crate::parse::{ContentError, Entry, parse_source};
use crate::schema::KindRegistry;

/// The checked content of one root.
#[derive(Debug, Default)]
pub struct RootReport {
    /// The entries that passed, by kind and ID.
    pub entries: BTreeMap<(String, String), Entry>,
    /// Every error found, in one run (ENG-DATA-006).
    pub errors: Vec<ContentError>,
    /// What a development build only warns about (see [`crate::ParsedFile::warnings`]).
    pub warnings: Vec<ContentError>,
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
        report.warnings.extend(parsed.warnings);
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
    check_within_root(&mut report, files, kinds);
    report
}

/// The checks across this root's entries: each problem is an error at its place, naming
/// the other places it concerns, and its entry is dropped.
fn check_within_root(report: &mut RootReport, files: &[(String, String)], kinds: &KindRegistry) {
    let lines: BTreeMap<&str, (&str, LineIndex)> = files
        .iter()
        .map(|(n, t)| (n.as_str(), (t.as_str(), LineIndex::new(t))))
        .collect();
    let position = |file: &str, at: usize| match lines.get(file) {
        Some((text, index)) => index.position(text, at),
        None => Position::LineColumn { line: 1, column: 1 },
    };
    let mut invalid = Vec::new();
    for (kind, check) in kinds.checks_root() {
        let entries: Vec<&Entry> = report.entries.values().filter(|e| e.kind == kind).collect();
        for e in check(&entries) {
            let Some(entry) = entries.iter().find(|x| x.id == e.id) else {
                continue;
            };
            let mut message = e.message.clone();
            for (file, at) in &e.also {
                message.push_str(&format!(" (also at {file}, {})", position(file, *at)));
            }
            let at =
                e.at.map_or(entry.position.clone(), |at| position(&entry.file, at));
            report.errors.push(ContentError {
                location: ContentLocation::new(&entry.file, at, &entry.id),
                message,
            });
            invalid.push((kind.to_owned(), entry.id.clone()));
        }
    }
    for key in invalid {
        report.entries.remove(&key);
    }
}
