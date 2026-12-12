//! The export command's work (ENG-LOC, Exchange format): refreshes one content root's PO
//! files and template from its default-language messages, keeping translations, translator
//! comments, and flags, and writes PO files that GNU gettext reads.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use mudwright_core::Position;

use crate::index::check_root;
use crate::language::LANGUAGE_KIND;
use crate::lines::LineIndex;
use crate::message::parse_message;
use crate::po::{PoEntry, PoFile, parse_po};
use crate::schema::KindRegistry;
use crate::text_keys::{ENGINE_ROOT, entry_texts};
use crate::translation::{po_path, same_tag};
use crate::value::Value;

/// The language the engine's own strings are written in.
const ENGINE_LANGUAGE: &str = "en";

/// One default-language message as the export writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportText {
    /// The text key.
    pub key: String,
    /// The default-language message.
    pub text: String,
    /// The context for translators, written as `#.` comments.
    pub notes: Vec<String>,
}

/// A PO header's date for a Unix time: `YYYY-MM-DD HH:MM+0000`.
pub fn po_date(unix_seconds: u64) -> String {
    // Days to a civil date, after Howard Hinnant's `civil_from_days`.
    let days = (unix_seconds / 86_400) as i64;
    let minutes = unix_seconds % 86_400 / 60;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}+0000",
        minutes / 60,
        minutes % 60
    )
}

/// A new file's header: for a language's PO file, or with no language for a template.
fn new_header(root: &str, language: Option<&str>, now: &str) -> PoEntry {
    let mut text = format!("Project-Id-Version: {root}\n");
    if language.is_none() {
        text.push_str(&format!("POT-Creation-Date: {now}\n"));
    }
    text.push_str(&format!(
        "PO-Revision-Date: {now}\nLast-Translator: \nLanguage-Team: \n"
    ));
    if let Some(language) = language {
        text.push_str(&format!("Language: {language}\n"));
    }
    text.push_str(
        "MIME-Version: 1.0\nContent-Type: text/plain; charset=UTF-8\n\
         Content-Transfer-Encoding: 8bit\n",
    );
    PoEntry {
        text,
        ..PoEntry::default()
    }
}

fn fresh(t: &ExportText) -> PoEntry {
    PoEntry {
        extracted: t.notes.clone(),
        context: Some(t.key.clone()),
        id: t.text.clone(),
        ..PoEntry::default()
    }
}

/// A kept entry for a current message: revived if obsolete, and stale-marked if the message
/// changed under a translation (ENG-LOC, Stale translations).
fn update(mut e: PoEntry, t: &ExportText) -> PoEntry {
    e.obsolete = false;
    e.extracted.clone_from(&t.notes);
    if e.id != t.text {
        if e.text.is_empty() {
            // Nothing to review.
            e.flags.retain(|f| f != "fuzzy");
            e.previous_context = None;
            e.previous_id = None;
        } else {
            // A translation already marked keeps the message it was made from.
            if !e.fuzzy() || e.previous_id.is_none() {
                e.previous_id = Some(std::mem::take(&mut e.id));
            }
            if !e.fuzzy() {
                e.flags.push("fuzzy".to_owned());
            }
        }
        e.id.clone_from(&t.text);
    }
    e
}

/// A language's PO file refreshed from a root's messages, in their order: a new key gets
/// an empty translation, a changed message is marked fuzzy with its previous message, and
/// a removed key's entry becomes obsolete, after the others. An obsolete entry whose key
/// returns is revived. A file without a header gets one dated `now`.
pub fn refresh_po(
    existing: Option<&PoFile>,
    root: &str,
    language: &str,
    texts: &[ExportText],
    now: &str,
) -> PoFile {
    let mut old = existing.map(|f| f.entries.clone()).unwrap_or_default();
    let header = match old.iter().position(PoEntry::is_header) {
        Some(i) => old.remove(i),
        None => new_header(root, Some(language), now),
    };
    // Each key's entry: the first active one, or else the first obsolete one.
    let mut by_key: HashMap<&str, usize> = HashMap::new();
    for (i, e) in old.iter().enumerate() {
        if let Some(key) = &e.context {
            match by_key.get(key.as_str()) {
                Some(&j) if !old[j].obsolete || e.obsolete => {}
                _ => {
                    by_key.insert(key, i);
                }
            }
        }
    }
    let mut used = vec![false; old.len()];
    let mut entries = vec![header];
    for t in texts {
        entries.push(match by_key.get(t.key.as_str()) {
            Some(&i) => {
                used[i] = true;
                update(old[i].clone(), t)
            }
            None => fresh(t),
        });
    }
    let live: HashSet<&str> = texts.iter().map(|t| t.key.as_str()).collect();
    let mut removed = Vec::new();
    for (i, mut e) in old.iter().cloned().enumerate() {
        // A second entry for a current key is a duplicate, which gettext rejects.
        if used[i] || e.context.as_deref().is_some_and(|k| live.contains(k)) {
            continue;
        }
        if !e.obsolete {
            e.obsolete = true;
            e.extracted.clear();
        }
        removed.push(e);
    }
    entries.extend(removed);
    PoFile { entries }
}

/// A root's template: every message with an empty translation, under the existing
/// template's header or a new one dated `now`.
pub fn template(existing: Option<&PoFile>, root: &str, texts: &[ExportText], now: &str) -> PoFile {
    let header = existing
        .and_then(|f| f.entries.iter().find(|e| e.is_header()).cloned())
        .unwrap_or_else(|| new_header(root, None, now));
    let mut entries = vec![header];
    entries.extend(texts.iter().map(fresh));
    PoFile { entries }
}

/// Writes a PO file as GNU gettext does: entries separated by blank lines, a string with
/// line breaks split after each, and obsolete entries marked `#~`.
pub fn write_po(file: &PoFile) -> String {
    let mut out = String::new();
    for (i, e) in file.entries.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        for c in &e.comments {
            comment(&mut out, "#", c);
        }
        for c in &e.extracted {
            comment(&mut out, "#.", c);
        }
        for c in &e.references {
            comment(&mut out, "#:", c);
        }
        if !e.flags.is_empty() {
            out.push_str("#, ");
            out.push_str(&e.flags.join(", "));
            out.push('\n');
        }
        let (mark, previous) = if e.obsolete {
            ("#~ ", "#~| ")
        } else {
            ("", "#| ")
        };
        if let Some(c) = &e.previous_context {
            field(&mut out, previous, "msgctxt", c);
        }
        if let Some(id) = &e.previous_id {
            field(&mut out, previous, "msgid", id);
        }
        if let Some(c) = &e.context {
            field(&mut out, mark, "msgctxt", c);
        }
        field(&mut out, mark, "msgid", &e.id);
        field(&mut out, mark, "msgstr", &e.text);
    }
    out
}

fn comment(out: &mut String, mark: &str, text: &str) {
    out.push_str(mark);
    // A comment is one line.
    let text = text.replace(['\n', '\r'], " ");
    if !text.is_empty() {
        out.push(' ');
        out.push_str(&text);
    }
    out.push('\n');
}

fn field(out: &mut String, prefix: &str, keyword: &str, value: &str) {
    out.push_str(prefix);
    out.push_str(keyword);
    let inner = value.strip_suffix('\n').unwrap_or(value);
    if inner.contains('\n') {
        out.push_str(" \"\"\n");
        for piece in value.split_inclusive('\n') {
            out.push_str(prefix);
            quote(out, piece);
            out.push('\n');
        }
    } else {
        out.push(' ');
        quote(out, value);
        out.push('\n');
    }
}

fn quote(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{07}' => out.push_str("\\a"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\u{0B}' => out.push_str("\\v"),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// The translation files under a content root's `lang` directory, PO files and templates,
/// as (logical path, text) pairs; none if it has no `lang` directory.
pub fn read_lang_files(root: &Path) -> Result<Vec<(String, String)>, String> {
    let mut files = Vec::new();
    let mut stack = vec![root.join("lang")];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("can't read {}: {e}", dir.display())),
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "po" || e == "pot") {
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| format!("can't read {}: {e}", path.display()))?;
                let name = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                files.push((name, text));
            }
        }
    }
    files.sort();
    Ok(files)
}

/// The messages of a root's entries in source order, each with its translator notes: the
/// entry, the kind's notes such as a dialogue line's speaker, the passed values and message
/// globals the message uses, and its file position.
fn root_texts(
    entries: &[&crate::parse::Entry],
    sources: &[(String, String)],
    kinds: &KindRegistry,
) -> Vec<ExportText> {
    let files: HashMap<&str, &str> = sources
        .iter()
        .map(|(n, t)| (n.as_str(), t.as_str()))
        .collect();
    let mut placed = Vec::new();
    for entry in entries {
        let source = files.get(entry.file.as_str()).copied().unwrap_or("");
        let lines = LineIndex::new(source);
        for t in entry_texts(entry, kinds) {
            let mut notes = vec![format!("entry: {} {}", entry.kind, entry.id)];
            notes.extend(t.notes.iter().cloned());
            if !t.values.is_empty() {
                notes.push(format!("values: {}", t.values.join(", ")));
            }
            let mut globals: Vec<&str> = Vec::new();
            let message = parse_message(&t.text);
            for (name, _) in message.as_ref().map(|m| m.names()).unwrap_or_default() {
                if !t.values.iter().any(|v| v == name) && !globals.contains(&name) {
                    globals.push(name);
                }
            }
            if !globals.is_empty() {
                notes.push(format!("globals: {}", globals.join(", ")));
            }
            let line = match lines.position(source, t.at) {
                Position::LineColumn { line, .. } => line,
                Position::KeyPath(_) => 0,
            };
            notes.push(format!("{}:{line}", entry.file));
            placed.push((
                (entry.file.clone(), t.at),
                ExportText {
                    key: t.key,
                    text: t.text,
                    notes,
                },
            ));
        }
    }
    placed.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.key.cmp(&b.1.key)));
    placed.into_iter().map(|(_, t)| t).collect()
}

/// The export command over one content root (ENG-LOC, Exchange format): refreshes the
/// root's PO file for each language the root declares or ships a file for, except
/// `source_language`, and its template; with `engine`, the engine's strings, for a game
/// root, the same way for the `engine` root. Returns the files whose text changes, as
/// (logical path, text) pairs. Invalid content or an existing file that can't be parsed
/// fails the export, which then writes nothing.
pub fn export_root(
    sources: &[(String, String)],
    lang_files: &[(String, String)],
    kinds: &KindRegistry,
    root: &str,
    source_language: &str,
    engine: Option<&[ExportText]>,
    now: &str,
) -> Result<Vec<(String, String)>, String> {
    let report = check_root(sources, kinds);
    if !report.errors.is_empty() {
        let errors: Vec<String> = report.errors.iter().map(ToString::to_string).collect();
        return Err(errors.join("\n"));
    }
    let entries: Vec<_> = report.entries.values().collect();
    let declared: Vec<&str> = entries
        .iter()
        .filter(|e| e.kind == LANGUAGE_KIND)
        .filter_map(|e| e.fields.get("tag").and_then(Value::as_str))
        .collect();
    let texts = root_texts(&entries, sources, kinds);
    let mut out = Vec::new();
    refresh_root(
        root,
        source_language,
        &texts,
        &declared,
        lang_files,
        now,
        &mut out,
    )?;
    if let Some(engine) = engine {
        refresh_root(
            ENGINE_ROOT,
            ENGINE_LANGUAGE,
            engine,
            &declared,
            lang_files,
            now,
            &mut out,
        )?;
    }
    Ok(out)
}

fn refresh_root(
    root: &str,
    source_language: &str,
    texts: &[ExportText],
    declared: &[&str],
    lang_files: &[(String, String)],
    now: &str,
    out: &mut Vec<(String, String)>,
) -> Result<(), String> {
    // A language's existing file keeps its path's spelling of the tag.
    let mut languages: Vec<&str> = Vec::new();
    let shipped = lang_files
        .iter()
        .filter_map(|(path, _)| po_path(path))
        .filter(|(_, r)| *r == root)
        .map(|(tag, _)| tag);
    for tag in shipped.chain(declared.iter().copied()) {
        if !same_tag(tag, source_language) && !languages.iter().any(|l| same_tag(l, tag)) {
            languages.push(tag);
        }
    }
    let existing = |path: &str| -> Result<(Option<&str>, Option<PoFile>), String> {
        let Some((_, text)) = lang_files.iter().find(|(p, _)| p == path) else {
            return Ok((None, None));
        };
        let file = parse_po(text).map_err(|e| format!("{path}:{}: {}", e.line, e.message))?;
        Ok((Some(text.as_str()), Some(file)))
    };
    let mut put = |path: String, old: Option<&str>, file: &PoFile| {
        let text = write_po(file);
        if old != Some(text.as_str()) {
            out.push((path, text));
        }
    };
    for tag in languages {
        let path = format!("lang/{tag}/{root}.po");
        let (old, file) = existing(&path)?;
        put(path, old, &refresh_po(file.as_ref(), root, tag, texts, now));
    }
    let path = format!("lang/{root}.pot");
    let (old, file) = existing(&path)?;
    put(path, old, &template(file.as_ref(), root, texts, now));
    Ok(())
}

#[cfg(test)]
mod tests;
