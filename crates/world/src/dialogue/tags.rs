//! Line tags (ENG-DLG, Line tags and voice): finding untagged and duplicate tags, and the
//! tagging command, which appends a tag to each untagged taggable element and changes
//! nothing else in the file.

use std::collections::{BTreeMap, BTreeSet};

use mudwright_content::{Entry, KindError, TextField, Value, ValueKind};

use super::DIALOGUE_EXTENSION;
use super::syntax::tag_state;

/// Each taggable element of a `dialogue` entry's field tree: what it is (`line`, `choice`,
/// or `menu`), where it starts, and its tag if it has one.
pub(super) fn taggables(fields: &Value) -> Vec<(&'static str, usize, Option<&Value>)> {
    let mut out = Vec::new();
    for list in ["topics", "nodes"] {
        let Some(ValueKind::Array(subs)) = fields.get(list).map(|v| &v.kind) else {
            continue;
        };
        for sub in subs {
            if let Some(menu) = sub.get("menu") {
                out.push(("menu", menu.span.start, menu.get("tag")));
            }
            let Some(ValueKind::Array(body)) = sub.get("body").map(|b| &b.kind) else {
                continue;
            };
            for e in body {
                match e.get("kind").and_then(Value::as_str) {
                    Some("line") => out.push(("line", e.span.start, e.get("tag"))),
                    Some("choice") => out.push(("choice", e.span.start, e.get("tag"))),
                    _ => {}
                }
            }
        }
    }
    out
}

/// The texts of a `dialogue` entry, each keyed by its line tag (ENG-LOC, Text keys). An
/// untagged element has no key; the cook warns about it.
pub(super) fn line_texts(entry: &Entry) -> Vec<TextField> {
    let mut out = Vec::new();
    let mut push = |element: &Value| {
        let tag = element.get("tag").and_then(Value::as_str);
        let text = element.get("text");
        if let (Some(tag), Some(text)) = (tag, text)
            && let Some(message) = text.as_str()
        {
            out.push(TextField {
                key: tag.to_owned(),
                text: message.to_owned(),
                at: text.span.start,
                values: Vec::new(),
                notes: element
                    .get("label")
                    .and_then(Value::as_str)
                    .map(|speaker| format!("speaker: {speaker}"))
                    .into_iter()
                    .collect(),
            });
        }
    };
    for list in ["topics", "nodes"] {
        let Some(ValueKind::Array(subs)) = entry.fields.get(list).map(|v| &v.kind) else {
            continue;
        };
        for sub in subs {
            if let Some(menu) = sub.get("menu") {
                push(menu);
            }
            let Some(ValueKind::Array(body)) = sub.get("body").map(|b| &b.kind) else {
                continue;
            };
            for e in body {
                if matches!(
                    e.get("kind").and_then(Value::as_str),
                    Some("line" | "choice")
                ) {
                    push(e);
                }
            }
        }
    }
    out
}

/// The check across one content root's dialogue entries: a tag is unique within its root,
/// and each use of a duplicate is an error naming the others (ENG-DLG-010).
pub(super) fn check_tags(entries: &[&Entry]) -> Vec<KindError> {
    let mut uses: BTreeMap<&str, Vec<(&Entry, usize)>> = BTreeMap::new();
    for e in entries {
        for (_, _, tag) in taggables(&e.fields) {
            if let Some(tag) = tag.and_then(|t| t.as_str().map(|s| (s, t.span.start))) {
                uses.entry(tag.0).or_default().push((e, tag.1));
            }
        }
    }
    let mut out = Vec::new();
    for (tag, list) in uses.iter().filter(|(_, l)| l.len() > 1) {
        for (i, (e, at)) in list.iter().enumerate() {
            out.push(KindError {
                id: e.id.clone(),
                at: Some(*at),
                message: format!(
                    "the line tag `{tag}` is used more than once in this content root"
                ),
                also: list
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| *j != i)
                    .map(|(_, (o, o_at))| (o.file.clone(), *o_at))
                    .collect(),
                file: None,
            });
        }
    }
    out
}

/// What the tagging command changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tagged {
    /// The changed files, with their new texts.
    pub files: Vec<(String, String)>,
    /// How many tags it added.
    pub added: usize,
}

/// How many draws the tagging command tries for one unused tag.
const MOST_DRAWS: usize = 10_000;

/// The tagging command over one content root's files, given as (name, text): appends one
/// space and a tag to each untagged line, choice, and menu of its dialogue files, before the
/// line's end, and changes nothing else. `draw` gives candidate tags, six lower-case letters
/// and digits; one already used in the root or earlier in the run is drawn again.
///
/// # Errors
///
/// If `draw` gives no unused tag in many tries.
pub fn tag_lines(
    files: &[(String, String)],
    draw: &mut dyn FnMut() -> String,
) -> Result<Tagged, String> {
    let dialogue: Vec<&(String, String)> = files
        .iter()
        .filter(|(n, _)| n.ends_with(&format!(".{DIALOGUE_EXTENSION}")))
        .collect();
    let mut used: BTreeSet<String> = BTreeSet::new();
    for (_, text) in &dialogue {
        for line in text.lines() {
            if let Some(i) = line.rfind("#line:") {
                used.insert(line[i + "#line:".len()..].trim_end().to_owned());
            }
        }
    }
    let mut out = Tagged::default();
    for (name, text) in dialogue {
        let mut new = String::with_capacity(text.len() + 64);
        let mut changed = false;
        for raw in text.split_inclusive('\n') {
            let ending = if raw.ends_with("\r\n") {
                "\r\n"
            } else if raw.ends_with('\n') {
                "\n"
            } else {
                ""
            };
            let body = &raw[..raw.len() - ending.len()];
            let content = body.trim_matches([' ', '\t']);
            if tag_state(content) != Some(false) {
                new.push_str(raw);
                continue;
            }
            let tag = (0..MOST_DRAWS)
                .map(|_| draw())
                .find(|t| !used.contains(t))
                .ok_or_else(|| format!("no unused line tag in {MOST_DRAWS} draws"))?;
            new.push_str(body);
            new.push_str(" #line:");
            new.push_str(&tag);
            new.push_str(ending);
            used.insert(tag);
            out.added += 1;
            changed = true;
        }
        if changed {
            out.files.push((name.clone(), new));
        }
    }
    Ok(out)
}

/// A tag source for the tagging command: six lower-case letters and digits from a simple
/// generator seeded by the caller.
pub fn tag_source(seed: u64) -> impl FnMut() -> String {
    const ALPHABET: &[u8; 36] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut state = seed | 1;
    move || {
        (0..6)
            .map(|_| {
                // xorshift64
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                ALPHABET[(state % 36) as usize] as char
            })
            .collect()
    }
}
