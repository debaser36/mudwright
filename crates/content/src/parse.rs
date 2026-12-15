//! Stages 1 and 2 of validation for the general format: parse a TOML file into entries,
//! then check each against its kind's schema (ENG-DATA, Validation and invalid content).

use std::fmt;
use std::ops::Range;

use mudwright_core::{Classify, ContentLocation, Position, Severity};
use toml::Spanned;
use toml::de::{DeTable, DeValue};

use crate::lines::LineIndex;
use crate::schema::{FieldType, KindRegistry, Schema};
use crate::value::{Value, ValueKind};

/// The keywords of the condition language, which no ID may be.
pub const KEYWORDS: [&str; 9] = [
    "and", "or", "not", "any", "all", "count", "in", "true", "false",
];

/// Whether a text follows the entry-ID rule: a lower-case ASCII letter, then lower-case
/// ASCII letters, digits, and `_`, and not a keyword.
pub fn is_valid_id(id: &str) -> bool {
    let mut chars = id.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !KEYWORDS.contains(&id)
}

/// Invalid content, at its content location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentError {
    /// Where: file, position, and entry.
    pub location: ContentLocation,
    /// What is wrong.
    pub message: String,
}

impl fmt::Display for ContentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.location, self.message)
    }
}

impl Classify for ContentError {
    fn severity(&self) -> Severity {
        Severity::Recoverable
    }
}

/// A sub-entry's ID and where it is.
#[derive(Debug, Clone, PartialEq)]
pub struct SubEntry {
    /// The field that lists it.
    pub field: String,
    /// Its ID.
    pub id: String,
    /// Where its ID is.
    pub position: Position,
}

/// One entry of a file.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Its content kind.
    pub kind: String,
    /// Its entry ID.
    pub id: String,
    /// The file it is in.
    pub file: String,
    /// Where its ID is.
    pub position: Position,
    /// Its field tree, the reserved keys included.
    pub fields: Value,
    /// Whether it carries the replace marker.
    pub replace: bool,
    /// Whether it carries the patch marker.
    pub patch: bool,
    /// Its sub-entries.
    pub sub_entries: Vec<SubEntry>,
    /// For a patch merged into the entry before it (ADR-0031): what the merge took from where.
    pub merged: Option<Box<Merged>>,
}

/// Where a merged entry's values come from: the patch's own file, or the entry it patched.
#[derive(Debug, Clone, PartialEq)]
pub struct Merged {
    /// The byte ranges, in the patch's file, of the keys and values the patch set.
    pub set: Vec<Range<usize>>,
    /// The entry the patch was merged into, which holds every other value.
    pub base: Entry,
}

impl Entry {
    /// Its content location.
    pub fn location(&self) -> ContentLocation {
        ContentLocation::new(&self.file, self.position.clone(), &self.id)
    }

    /// The entry whose file holds a value at this byte offset: for a merged entry, the patch
    /// when the patch set the value, or else the entry it patched, so an error in a merged
    /// entry points at the origin of the field it concerns.
    pub fn origin(&self, offset: usize) -> &Entry {
        match &self.merged {
            Some(m) if !m.set.iter().any(|r| r.start <= offset && offset <= r.end) => {
                m.base.origin(offset)
            }
            _ => self,
        }
    }
}

/// What parsing one file gave.
#[derive(Debug, Clone, Default)]
pub struct ParsedFile {
    /// The entries that passed stages 1 and 2.
    pub entries: Vec<Entry>,
    /// The errors of stages 1 and 2, in file order.
    pub errors: Vec<ContentError>,
    /// The entries that failed stage 2, by kind and ID, where the ID could be read.
    pub failed: Vec<(String, String)>,
    /// Problems a development build accepts with a warning, and cook mode and the mod cook
    /// reject as invalid content, such as an untagged dialogue line (ENG-DLG, Line tags).
    pub warnings: Vec<ContentError>,
}

/// A table's keys with their spans and values.
type Fields = Vec<(String, Range<usize>, Value)>;

struct Ctx<'a> {
    file: &'a str,
    text: &'a str,
    lines: LineIndex,
    errors: Vec<ContentError>,
    /// Whether the entry being checked is a patch, which lists only the fields it changes
    /// (ADR-0031), so no field of it is required.
    patch: bool,
}

impl Ctx<'_> {
    fn error(&mut self, at: usize, entry: &str, message: String) {
        let position = self.lines.position(self.text, at);
        self.errors.push(ContentError {
            location: ContentLocation::new(self.file, position, entry),
            message,
        });
    }
}

fn convert(value: &Spanned<DeValue<'_>>) -> Result<Value, (Range<usize>, String)> {
    let span = value.span();
    let kind = match value.get_ref() {
        DeValue::String(s) => ValueKind::String(s.to_string()),
        DeValue::Integer(i) => match i64::from_str_radix(i.as_str(), i.radix()) {
            Ok(v) => ValueKind::Int(v),
            Err(_) => {
                return Err((
                    span,
                    "the integer is outside the 64-bit signed range".to_owned(),
                ));
            }
        },
        DeValue::Float(f) => match f.as_str().parse::<f64>() {
            Ok(v) if v.is_finite() => ValueKind::Float(v),
            // Content can't hold a non-finite float (ENG-DATA-036).
            _ => {
                return Err((
                    span,
                    "the float isn't finite; content can't hold `inf` or `nan`".to_owned(),
                ));
            }
        },
        DeValue::Boolean(b) => ValueKind::Bool(*b),
        DeValue::Datetime(d) => ValueKind::Datetime(d.to_string()),
        DeValue::Array(a) => {
            let mut items = Vec::new();
            for v in a.iter() {
                items.push(convert(v)?);
            }
            ValueKind::Array(items)
        }
        DeValue::Table(t) => ValueKind::Table(convert_table(t)?),
    };
    Ok(Value { kind, span })
}

fn convert_table(t: &DeTable<'_>) -> Result<Fields, (Range<usize>, String)> {
    let mut out = Vec::new();
    for (k, v) in t.iter() {
        out.push((k.get_ref().to_string(), k.span(), convert(v)?));
    }
    Ok(out)
}

/// Parses one TOML content file and checks its entries against their kinds' schemas. A
/// syntax error makes the whole file unusable and is its one error (ENG-DATA-034).
pub fn parse_file(file: &str, text: &str, kinds: &KindRegistry) -> ParsedFile {
    let mut cx = Ctx {
        file,
        text,
        lines: LineIndex::new(text),
        errors: Vec::new(),
        patch: false,
    };
    let table = match DeTable::parse(text) {
        Ok(t) => t,
        Err(e) => {
            let at = e.span().map_or(0, |s| s.start);
            cx.error(at, "", format!("syntax error: {}", e.message()));
            return ParsedFile {
                entries: Vec::new(),
                errors: cx.errors,
                failed: Vec::new(),
                warnings: Vec::new(),
            };
        }
    };
    let mut entries = Vec::new();
    let mut failed = Vec::new();
    for (key, value) in table.get_ref().iter() {
        let kind_name = key.get_ref().to_string();
        let Some(kind) = kinds.get(&kind_name) else {
            cx.error(
                key.span().start,
                "",
                format!("unknown content kind `{kind_name}`"),
            );
            continue;
        };
        let DeValue::Array(items) = value.get_ref() else {
            cx.error(
                value.span().start,
                "",
                format!("`{kind_name}` must be an array of tables, as `[[{kind_name}]]`"),
            );
            continue;
        };
        for item in items.iter() {
            let value = match convert(item) {
                Ok(v) => v,
                Err((span, message)) => {
                    cx.error(span.start, "", message);
                    continue;
                }
            };
            match check_entry(&mut cx, &kind_name, &kind.schema, value) {
                Some(entry) => entries.push(entry),
                None => {
                    let id = cx.errors.last().map(|e| e.location.entry().to_owned());
                    if let Some(id) = id.filter(|id| !id.is_empty()) {
                        failed.push((kind_name.clone(), id));
                    }
                }
            }
        }
    }
    ParsedFile {
        entries,
        errors: cx.errors,
        failed,
        warnings: Vec::new(),
    }
}

/// The extensions of source files: the general format's, and the dialogue syntax's, which
/// ENG-DLG sets (ENG-DATA, Source formats).
pub const SOURCE_EXTENSIONS: [&str; 2] = ["toml", "dlg"];

/// Parses one content file in the source format its extension selects: a format registered
/// for it, otherwise the general format. An import rules file holds no entries (ENG-DATA,
/// Files and entries).
pub fn parse_source(file: &str, text: &str, kinds: &KindRegistry) -> ParsedFile {
    if file.rsplit(['/', '\\']).next() == Some(mudwright_assets::RULES_FILE) {
        return ParsedFile::default();
    }
    match kinds.format_for(file) {
        Some(parse) => parse(file, text, kinds),
        None => parse_file(file, text, kinds),
    }
}

/// Stage 2 for one entry that another source format produced as a field tree, with spans
/// into `text`, checked as an entry of the general format is; the entry or its errors go
/// into `out`. Its kind must be registered.
pub fn check_parsed(
    file: &str,
    text: &str,
    kinds: &KindRegistry,
    kind: &str,
    value: Value,
    out: &mut ParsedFile,
) {
    let mut cx = Ctx {
        file,
        text,
        lines: LineIndex::new(text),
        errors: Vec::new(),
        patch: false,
    };
    let Some(schema) = kinds.get(kind).map(|k| k.schema.clone()) else {
        cx.error(
            value.span.start,
            "",
            format!("unknown content kind `{kind}`"),
        );
        out.errors.extend(cx.errors);
        return;
    };
    match check_entry(&mut cx, kind, &schema, value) {
        Some(entry) => out.entries.push(entry),
        None => {
            let id = cx.errors.last().map(|e| e.location.entry().to_owned());
            if let Some(id) = id.filter(|id| !id.is_empty()) {
                out.failed.push((kind.to_owned(), id));
            }
        }
    }
    out.errors.extend(cx.errors);
}

/// Stage 2 for one entry: its ID, its reserved keys, and its fields. Returns the entry if
/// it has none of those errors.
fn check_entry(cx: &mut Ctx<'_>, kind: &str, schema: &Schema, value: Value) -> Option<Entry> {
    let ValueKind::Table(fields) = &value.kind else {
        cx.error(
            value.span.start,
            "",
            format!("a `{kind}` entry must be a table"),
        );
        return None;
    };
    let before = cx.errors.len();
    let (id, id_span) = match fields.iter().find(|(k, _, _)| k == "id") {
        Some((_, _, v)) => match v.as_str() {
            Some(id) => (id.to_owned(), v.span.clone()),
            None => {
                cx.error(v.span.start, "", "`id` must be a string".to_owned());
                return None;
            }
        },
        None => {
            cx.error(
                value.span.start,
                "",
                format!("a `{kind}` entry has no `id`"),
            );
            return None;
        }
    };
    if !is_valid_id(&id) {
        cx.error(
            id_span.start,
            &id,
            format!(
                "the entry ID `{id}` breaks the naming rule: a lower-case letter, then lower-case letters, digits, and `_`, and no keyword"
            ),
        );
    }
    let marker = |key: &str, cx: &mut Ctx<'_>| -> bool {
        match fields.iter().find(|(k, _, _)| k == key) {
            None => false,
            Some((_, _, v)) => match v.as_bool() {
                Some(b) => b,
                None => {
                    cx.error(
                        v.span.start,
                        &id,
                        format!("`{key}` must be `true` or `false`"),
                    );
                    false
                }
            },
        }
    };
    let replace = marker("replace", cx);
    let patch = marker("patch", cx);
    let mut sub_entries = Vec::new();
    cx.patch = patch;
    check_table(cx, &id, schema, fields, &value.span, true, &mut sub_entries);
    cx.patch = false;
    (cx.errors.len() == before).then(|| Entry {
        kind: kind.to_owned(),
        id: id.clone(),
        file: cx.file.to_owned(),
        position: cx.lines.position(cx.text, id_span.start),
        fields: value.clone(),
        replace,
        patch,
        sub_entries,
        merged: None,
    })
}

fn check_table(
    cx: &mut Ctx<'_>,
    entry: &str,
    schema: &Schema,
    fields: &[(String, Range<usize>, Value)],
    span: &Range<usize>,
    top: bool,
    subs: &mut Vec<SubEntry>,
) {
    for (key, key_span, value) in fields {
        let reserved = if top {
            crate::schema::RESERVED_KEYS.contains(&key.as_str())
        } else {
            false
        };
        if reserved {
            continue;
        }
        match schema.field(key) {
            None => cx.error(key_span.start, entry, format!("unknown field `{key}`")),
            Some(f) => check_value(cx, entry, &f.ty, value, subs, key),
        }
    }
    for f in &schema.fields {
        if !cx.patch && f.required && !fields.iter().any(|(k, _, _)| *k == f.name) {
            cx.error(
                span.start,
                entry,
                format!("the required field `{}` is missing", f.name),
            );
        }
    }
}

fn check_value(
    cx: &mut Ctx<'_>,
    entry: &str,
    ty: &FieldType,
    value: &Value,
    subs: &mut Vec<SubEntry>,
    field: &str,
) {
    let wrong = |cx: &mut Ctx<'_>| {
        cx.error(
            value.span.start,
            entry,
            format!(
                "`{field}` must be {}, not {}",
                ty.name(),
                value.kind.type_name()
            ),
        );
    };
    match (ty, &value.kind) {
        (FieldType::Bool, ValueKind::Bool(_))
        | (FieldType::Int, ValueKind::Int(_))
        // An integer converts to float; nothing else does (ENG-DATA-051).
        | (FieldType::Float, ValueKind::Float(_) | ValueKind::Int(_)) => {}
        (
            FieldType::Text
            | FieldType::PlayerText
            | FieldType::EntryRef(_)
            | FieldType::SubEntryRef(_)
            | FieldType::AssetPath
            | FieldType::Condition,
            ValueKind::String(_),
        ) => {}
        (FieldType::Effects, ValueKind::Array(items)) => {
            for item in items {
                if !matches!(item.kind, ValueKind::String(_)) {
                    cx.error(item.span.start, entry, format!("each effect of `{field}` must be a string"));
                }
            }
        }
        (FieldType::List(inner), ValueKind::Array(items)) => {
            for item in items {
                check_value(cx, entry, inner, item, subs, field);
            }
        }
        (FieldType::SubEntries(schema), ValueKind::Array(items)) => {
            let mut seen: Vec<(String, Position)> = Vec::new();
            for item in items {
                let ValueKind::Table(fields) = &item.kind else {
                    cx.error(item.span.start, entry, format!("each sub-entry of `{field}` must be a table"));
                    continue;
                };
                match fields.iter().find(|(k, _, _)| k == "id") {
                    Some((_, _, idv)) => match idv.as_str() {
                        Some(id) => {
                            let position = cx.lines.position(cx.text, idv.span.start);
                            if !is_valid_id(id) {
                                cx.error(
                                    idv.span.start,
                                    entry,
                                    format!("the sub-entry ID `{id}` breaks the naming rule"),
                                );
                            }
                            if let Some((_, first)) = seen.iter().find(|(s, _)| s == id) {
                                cx.error(
                                    idv.span.start,
                                    entry,
                                    format!("two sub-entries of `{field}` have the ID `{id}`: at {first} and at {position}"),
                                );
                            } else {
                                seen.push((id.to_owned(), position.clone()));
                                subs.push(SubEntry {
                                    field: field.to_owned(),
                                    id: id.to_owned(),
                                    position,
                                });
                            }
                        }
                        None => cx.error(idv.span.start, entry, "`id` must be a string".to_owned()),
                    },
                    None => cx.error(item.span.start, entry, format!("a sub-entry of `{field}` has no `id`")),
                }
                let rest: Vec<(String, Range<usize>, Value)> =
                    fields.iter().filter(|(k, _, _)| k != "id").cloned().collect();
                check_table(cx, entry, schema, &rest, &item.span, false, subs);
            }
        }
        (FieldType::Table(schema), ValueKind::Table(fields)) => {
            check_table(cx, entry, schema, fields, &value.span, false, subs);
        }
        (FieldType::Map(inner), ValueKind::Table(fields)) => {
            for (_, _, v) in fields {
                check_value(cx, entry, inner, v, subs, field);
            }
        }
        // The kind's check function knows the components and their forms.
        (FieldType::Components, ValueKind::Table(_)) => {}
        _ => wrong(cx),
    }
}

#[cfg(test)]
mod tests;
