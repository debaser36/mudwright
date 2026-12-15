//! The validation pipeline over all active content: stages 3 to 6 after each file's parse
//! and schema check (ENG-DATA, Validation and invalid content). Every error names its file,
//! line, column, and entry; a position inside a condition points into the source file.

use std::collections::{BTreeMap, BTreeSet};

use mudwright_core::{ContentLocation, Position};

use crate::condition::{parse_condition, parse_effect};
use crate::index::check_root;
use crate::lines::LineIndex;
use crate::logic::{
    Compiled, CompiledCondition, CompiledEffect, EntityName, LogicError, LogicRegistry, Names,
    PLACE_ENTITY_KIND, Scope, Type, compile_condition, compile_effect,
};
use crate::message::parse_message;
use crate::parse::{ContentError, Entry, is_valid_id};
use crate::schema::{CONDITION_KIND, FieldType, KindRegistry, Schema};
use crate::strings::decode_map;
use crate::text_keys::TEXT_KIND;
use crate::value::{Value, ValueKind};

/// A declared variable.
#[derive(Debug, Clone, PartialEq)]
pub struct Variable {
    /// Its full name, `<kind>.<entry>.<name>`.
    pub full_name: String,
    /// Its type, from its default (ENG-DATA-055).
    pub ty: Type,
    /// Its default value.
    pub default: Value,
}

/// An entry that passed validation, with its compiled logic.
#[derive(Debug, Clone)]
pub struct Checked {
    /// The entry.
    pub entry: Entry,
    /// Its variables.
    pub vars: Vec<Variable>,
    /// Its conditions by field path, compiled.
    pub conditions: Vec<(String, CompiledCondition)>,
    /// Its effect lists by field path, compiled, in written order.
    pub effects: Vec<(String, Vec<CompiledEffect>)>,
}

/// What validation of all active content gave.
#[derive(Debug, Default)]
pub struct Validated {
    /// The entries that passed, by kind and ID.
    pub entries: BTreeMap<(String, String), Checked>,
    /// Every error, one per invalid entry or file problem.
    pub errors: Vec<ContentError>,
    /// What a development build only warns about, and cook mode and the mod cook reject
    /// (see [`crate::ParsedFile::warnings`]).
    pub warnings: Vec<ContentError>,
}

impl Validated {
    /// The entry of a kind and ID that passed.
    pub fn get(&self, kind: &str, id: &str) -> Option<&Checked> {
        self.entries.get(&(kind.to_owned(), id.to_owned()))
    }
}

struct Pipeline<'a> {
    kinds: &'a KindRegistry,
    /// Each file's text, which positions point into; a line index is built only for an error.
    texts: BTreeMap<&'a str, &'a str>,
    errors: BTreeMap<(String, String), Vec<ContentError>>,
    file_errors: Vec<ContentError>,
}

impl Pipeline<'_> {
    fn position(&self, file: &str, offset: usize) -> Position {
        match self.texts.get(file) {
            Some(text) => LineIndex::new(text).position(text, offset),
            None => Position::LineColumn { line: 1, column: 1 },
        }
    }

    /// A check's message, naming the other places it concerns by file, line, and column.
    fn also(&self, e: &crate::schema::KindError) -> String {
        let mut message = e.message.clone();
        for (file, at) in &e.also {
            message.push_str(&format!(" (also at {file}, {})", self.position(file, *at)));
        }
        message
    }

    /// As [`Self::fail`], with the offset in another file than the entry's own, if given.
    fn fail_in(
        &mut self,
        entry: &Entry,
        file: Option<&str>,
        offset: Option<usize>,
        message: String,
    ) {
        let Some(file) = file.filter(|f| *f != entry.file && self.texts.contains_key(f)) else {
            self.fail(entry, offset, message);
            return;
        };
        let position = self.position(file, offset.unwrap_or(0));
        self.errors
            .entry((entry.kind.clone(), entry.id.clone()))
            .or_default()
            .push(ContentError {
                location: ContentLocation::new(file, position, &entry.id),
                message,
            });
    }

    fn fail(&mut self, entry: &Entry, offset: Option<usize>, message: String) {
        // A merged entry's value is in the patch's file or the patched entry's.
        let origin = offset.map_or(entry, |o| entry.origin(o));
        // An entry read from a package has no source text: its key path stands in.
        let position = match offset {
            Some(o) if self.texts.contains_key(origin.file.as_str()) => {
                self.position(&origin.file, o)
            }
            _ => origin.position.clone(),
        };
        self.errors
            .entry((entry.kind.clone(), entry.id.clone()))
            .or_default()
            .push(ContentError {
                location: ContentLocation::new(&origin.file, position, &entry.id),
                message,
            });
    }

    /// The source offset of a byte offset inside a string value.
    fn in_string(&self, file: &str, value: &Value, at: usize) -> usize {
        match self.texts.get(file) {
            Some(text) => {
                let map = decode_map(text, value.span.clone());
                map.get(at)
                    .or(map.last())
                    .copied()
                    .unwrap_or(value.span.start)
            }
            None => value.span.start,
        }
    }
}

/// The variables an entry declares in its `vars` table.
fn declared_vars(p: &mut Pipeline<'_>, entry: &Entry) -> Vec<Variable> {
    let Some(vars) = entry.fields.get("vars") else {
        return Vec::new();
    };
    let ValueKind::Table(list) = &vars.kind else {
        p.fail(
            entry,
            Some(vars.span.start),
            "`vars` must be a table".to_owned(),
        );
        return Vec::new();
    };
    let mut out = Vec::new();
    for (name, key_span, default) in list {
        if !is_valid_id(name) {
            p.fail(
                entry,
                Some(key_span.start),
                format!("the variable name `{name}` breaks the naming rule"),
            );
            continue;
        }
        let ty = match &default.kind {
            ValueKind::Bool(_) => Type::Bool,
            ValueKind::Int(_) => Type::Int,
            ValueKind::Float(_) => Type::Float,
            ValueKind::Table(_) => match (
                default.get("ref").and_then(Value::as_str),
                default.get("default"),
            ) {
                (Some(kind), Some(d)) if d.as_str().is_some() => Type::Entry(kind.to_owned()),
                _ => {
                    p.fail(
                        entry,
                        Some(default.span.start),
                        format!("the reference variable `{name}` needs `ref` and `default`"),
                    );
                    continue;
                }
            },
            other => {
                p.fail(
                    entry,
                    Some(default.span.start),
                    format!("the variable `{name}` has {}; a default is a boolean, an integer, a float, or a reference", other.type_name()),
                );
                continue;
            }
        };
        out.push(Variable {
            full_name: format!("{}.{}.{name}", entry.kind, entry.id),
            ty,
            default: default.clone(),
        });
    }
    out
}

/// What an entry refers to: entries by kind and ID, and sub-entries.
#[derive(Default)]
struct Refs {
    entries: BTreeSet<(String, String)>,
    /// Field references with the offset of their value and the field's path: (kind, entry,
    /// sub, offset, path).
    fields: Vec<(String, String, Option<String>, usize, String)>,
}

fn tree_refs(c: &Compiled, out: &mut BTreeSet<(String, String)>) {
    match c {
        Compiled::Entry { kind, id } => {
            out.insert((kind.clone(), id.clone()));
        }
        Compiled::SubEntry { kind, entry, .. } => {
            out.insert((kind.clone(), entry.clone()));
        }
        Compiled::Entity(EntityName::Unique { kind, id }) => {
            out.insert((kind.clone(), id.clone()));
        }
        Compiled::Entity(EntityName::Placed { place, .. }) => {
            out.insert((PLACE_ENTITY_KIND.to_owned(), place.clone()));
        }
        Compiled::Named(id) => {
            out.insert((CONDITION_KIND.to_owned(), id.clone()));
        }
        Compiled::Var(full) => {
            let mut parts = full.splitn(3, '.');
            if let (Some(k), Some(e)) = (parts.next(), parts.next()) {
                out.insert((k.to_owned(), e.to_owned()));
            }
        }
        Compiled::ToFloat(a) | Compiled::Not(a) | Compiled::Neg(a) => tree_refs(a, out),
        Compiled::And(a, b)
        | Compiled::Or(a, b)
        | Compiled::Add(a, b)
        | Compiled::Sub(a, b)
        | Compiled::Compare(_, a, b) => {
            tree_refs(a, out);
            tree_refs(b, out);
        }
        Compiled::Call { args, .. } => args.iter().for_each(|a| tree_refs(a, out)),
        Compiled::Quant {
            collection, body, ..
        } => {
            tree_refs(collection, out);
            tree_refs(body, out);
        }
        _ => {}
    }
}

/// Stage 4 over one entry's fields: conditions and effects compile.
#[allow(clippy::too_many_arguments)]
fn logic_fields(
    p: &mut Pipeline<'_>,
    entry: &Entry,
    schema: &Schema,
    table: &[(String, std::ops::Range<usize>, Value)],
    path: &str,
    logic: &LogicRegistry,
    names: &Names,
    scope: &Scope,
    checked: &mut Checked,
    refs: &mut Refs,
) {
    for (key, _, value) in table {
        let Some(field) = schema.field(key) else {
            continue;
        };
        let here = if path.is_empty() {
            key.clone()
        } else {
            format!("{path}.{key}")
        };
        logic_value(
            p, entry, &field.ty, value, &here, logic, names, scope, checked, refs,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn logic_value(
    p: &mut Pipeline<'_>,
    entry: &Entry,
    ty: &FieldType,
    value: &Value,
    path: &str,
    logic: &LogicRegistry,
    names: &Names,
    scope: &Scope,
    checked: &mut Checked,
    refs: &mut Refs,
) {
    let located = |p: &Pipeline<'_>, v: &Value, at: usize| {
        p.in_string(&entry.origin(v.span.start).file, v, at)
    };
    match (ty, &value.kind) {
        (FieldType::Condition, ValueKind::String(text)) => match parse_condition(text) {
            Err(e) => {
                let at = located(p, value, e.at);
                p.fail(entry, Some(at), format!("syntax error: {}", e.message));
            }
            Ok(node) => match compile_condition(&node, logic, names, scope) {
                Err(LogicError { at, message }) => {
                    let at = located(p, value, at);
                    p.fail(entry, Some(at), message);
                }
                Ok(mut c) => {
                    tree_refs(&c.tree, &mut refs.entries);
                    // From here on, a use's offset is in the source file, for the errors
                    // of the cycle and quantifier checks.
                    for (_, at) in c.named.iter_mut().chain(c.named_in_quantifier.iter_mut()) {
                        *at = located(p, value, *at);
                    }
                    checked.conditions.push((path.to_owned(), c));
                }
            },
        },
        (FieldType::Effects, ValueKind::Array(items)) => {
            let mut list = Vec::new();
            for item in items {
                let Some(text) = item.as_str() else { continue };
                match parse_effect(text) {
                    Err(e) => {
                        let at = located(p, item, e.at);
                        p.fail(entry, Some(at), format!("syntax error: {}", e.message));
                    }
                    Ok(effect) => match compile_effect(&effect, logic, names, scope) {
                        Err(LogicError { at, message }) => {
                            let at = located(p, item, at);
                            p.fail(entry, Some(at), message);
                        }
                        Ok(c) => {
                            match &c {
                                CompiledEffect::Call { args, .. } => {
                                    args.iter().for_each(|a| tree_refs(a, &mut refs.entries))
                                }
                                CompiledEffect::Assign { var, value } => {
                                    tree_refs(&Compiled::Var(var.clone()), &mut refs.entries);
                                    tree_refs(value, &mut refs.entries);
                                }
                            }
                            list.push(c);
                        }
                    },
                }
            }
            checked.effects.push((path.to_owned(), list));
        }
        // Player-visible text is a message (ENG-LOC, Message syntax).
        (FieldType::PlayerText, ValueKind::String(text)) => match parse_message(text) {
            Err(e) => {
                let at = located(p, value, e.at);
                p.fail(
                    entry,
                    Some(at),
                    format!("message syntax error: {}", e.message),
                );
            }
            // Only `text` entries take passed values; every other text reads message
            // globals only (ENG-LOC, Message syntax).
            Ok(message) if entry.kind != TEXT_KIND => {
                let globals = logic.message_globals();
                for (name, at) in message.names() {
                    if !globals.contains(&name) {
                        let at = located(p, value, at);
                        p.fail(
                            entry,
                            Some(at),
                            format!(
                                "the message reads `{name}`, which isn't a message global; \
                                 only a `text` entry's message takes passed values"
                            ),
                        );
                    }
                }
            }
            Ok(_) => {}
        },
        (FieldType::EntryRef(kind), ValueKind::String(id)) => {
            refs.fields.push((
                kind.clone(),
                id.clone(),
                None,
                value.span.start,
                path.to_owned(),
            ));
        }
        (FieldType::SubEntryRef(kind), ValueKind::String(text)) => {
            let (id, sub) = text
                .split_once('#')
                .map_or((text.as_str(), None), |(a, b)| (a, Some(b.to_owned())));
            refs.fields.push((
                kind.clone(),
                id.to_owned(),
                sub,
                value.span.start,
                path.to_owned(),
            ));
        }
        (FieldType::List(inner) | FieldType::Map(inner), ValueKind::Array(items)) => {
            for (i, item) in items.iter().enumerate() {
                logic_value(
                    p,
                    entry,
                    inner,
                    item,
                    &format!("{path}[{i}]"),
                    logic,
                    names,
                    scope,
                    checked,
                    refs,
                );
            }
        }
        (FieldType::Map(inner), ValueKind::Table(items)) => {
            for (k, _, v) in items {
                logic_value(
                    p,
                    entry,
                    inner,
                    v,
                    &format!("{path}.{k}"),
                    logic,
                    names,
                    scope,
                    checked,
                    refs,
                );
            }
        }
        (FieldType::SubEntries(schema), ValueKind::Array(items)) => {
            for item in items {
                if let ValueKind::Table(t) = &item.kind {
                    let id = item.get("id").and_then(Value::as_str).unwrap_or("");
                    logic_fields(
                        p,
                        entry,
                        schema,
                        t,
                        &format!("{path}#{id}"),
                        logic,
                        names,
                        scope,
                        checked,
                        refs,
                    );
                }
            }
        }
        (FieldType::Table(schema), ValueKind::Table(t)) => {
            logic_fields(
                p, entry, schema, t, path, logic, names, scope, checked, refs,
            );
        }
        // A component whose form holds logic compiles it with the names it binds.
        (FieldType::Components, ValueKind::Table(items)) => {
            let kinds = p.kinds;
            for (name, _, v) in items {
                let (Some(form), ValueKind::Table(t)) = (kinds.component_logic(name), &v.kind)
                else {
                    continue;
                };
                let mut inner = scope.clone();
                inner.kind_names.extend(form.names.iter().cloned());
                logic_fields(
                    p,
                    entry,
                    &form.fields,
                    t,
                    &format!("{path}.{name}"),
                    logic,
                    names,
                    &inner,
                    checked,
                    refs,
                );
            }
        }
        _ => {}
    }
}

/// Validates all active content of one root: files as (name, text) pairs. Entries with an
/// error are dropped, and so is every entry that refers to a dropped one, with one error
/// naming the cause (ENG-DATA-011, ENG-DATA-012).
pub fn validate(
    files: &[(String, String)],
    kinds: &KindRegistry,
    logic: &LogicRegistry,
) -> Validated {
    let mut root = check_root(files, kinds);
    // The game's own content has nothing before it to replace or patch (ENG-DATA-025,
    // ENG-MOD-010).
    root.entries.retain(|_, e| {
        if e.replace || e.patch {
            root.errors.push(ContentError {
                location: e.location(),
                message: "the game's own content can't replace or patch an entry".to_owned(),
            });
        }
        !(e.replace || e.patch)
    });
    let mut validated = validate_entries(&root.entries, root.errors, files, kinds, logic);
    validated.warnings = root.warnings;
    validated
}

/// Stages 3 to 6 over entries already through stages 1 and 2, with the errors those
/// stages found; `files` gives the texts that positions point into.
pub fn validate_entries(
    entries: &BTreeMap<(String, String), Entry>,
    early: Vec<ContentError>,
    files: &[(String, String)],
    kinds: &KindRegistry,
    logic: &LogicRegistry,
) -> Validated {
    let texts: Vec<(&str, &str)> = files
        .iter()
        .map(|(n, t)| (n.as_str(), t.as_str()))
        .collect();
    validate_texts(entries, early, &texts, kinds, logic)
}

/// [`validate_entries`] with the files' names and texts borrowed, so a caller that
/// validates many stacks of one set of files never copies them.
pub(crate) fn validate_texts(
    entries: &BTreeMap<(String, String), Entry>,
    early: Vec<ContentError>,
    files: &[(&str, &str)],
    kinds: &KindRegistry,
    logic: &LogicRegistry,
) -> Validated {
    let mut p = Pipeline {
        kinds,
        texts: files.iter().copied().collect(),
        errors: BTreeMap::new(),
        file_errors: Vec::new(),
    };
    // Stages 1 and 2 errors without an entry belong to their file.
    for e in early {
        if e.location.entry().is_empty() {
            p.file_errors.push(e);
        } else {
            let key = (String::new(), e.location.entry().to_owned());
            p.errors.entry(key).or_default().push(e);
        }
    }
    // Stage 3: the index, with every declared variable.
    let mut names = Names::default();
    let mut checked: BTreeMap<(String, String), Checked> = BTreeMap::new();
    for (key, entry) in entries {
        names
            .entries
            .entry(entry.kind.clone())
            .or_default()
            .push(entry.id.clone());
        for sub in &entry.sub_entries {
            names
                .sub_entries
                .entry((entry.kind.clone(), entry.id.clone()))
                .or_default()
                .push(sub.id.clone());
        }
        for marks in kinds.sub_marks(&entry.kind) {
            for (sub, mark) in marks(entry) {
                names
                    .marks
                    .entry((entry.kind.clone(), entry.id.clone(), sub))
                    .or_default()
                    .push(mark);
            }
        }
        if entry.kind == CONDITION_KIND {
            names.named.push(entry.id.clone());
        }
        // A unique entry's ID names its entity (ENG-ENT, Entity definitions).
        if entry.fields.get("unique").and_then(Value::as_bool) == Some(true) {
            names.unique.insert(entry.id.clone(), entry.kind.clone());
        }
        let vars = declared_vars(&mut p, entry);
        for v in &vars {
            names.vars.insert(v.full_name.clone(), v.ty.clone());
        }
        checked.insert(
            key.clone(),
            Checked {
                entry: entry.clone(),
                vars,
                conditions: Vec::new(),
                effects: Vec::new(),
            },
        );
    }
    // Stage 4: logic, against the index.
    let mut refs: BTreeMap<(String, String), Refs> = BTreeMap::new();
    for (key, c) in checked.iter_mut() {
        // The same entry as `c.entry`, borrowed from the input so `c` stays writable.
        let Some(entry) = entries.get(key) else {
            continue;
        };
        let Some(kind) = kinds.get(&entry.kind) else {
            continue;
        };
        let scope = Scope {
            kind: entry.kind.clone(),
            id: entry.id.clone(),
            kind_names: kinds.bound_names(&entry.kind),
        };
        let mut r = Refs::default();
        if let ValueKind::Table(t) = &entry.fields.kind {
            logic_fields(
                &mut p,
                entry,
                &kind.schema,
                t,
                "",
                logic,
                &names,
                &scope,
                c,
                &mut r,
            );
        }
        // Reference variables' defaults.
        for v in &c.vars {
            if let (Type::Entry(k), Some(d)) = (&v.ty, v.default.get("default")) {
                r.fields.push((
                    k.clone(),
                    d.as_str().unwrap_or("").to_owned(),
                    None,
                    d.span.start,
                    format!(
                        "vars.{}",
                        v.full_name.rsplit('.').next().unwrap_or_default()
                    ),
                ));
            }
        }
        refs.insert(key.clone(), r);
    }
    // Stage 5: each kind's check function.
    for c in checked.values() {
        if let Some(check) = kinds.get(&c.entry.kind).and_then(|k| k.check.clone()) {
            for (at, message) in check(&c.entry) {
                p.fail(&c.entry, Some(at), message);
            }
        }
    }
    // Stage 5 too: checks across the entries of a kind.
    {
        let all: Vec<&Entry> = checked.values().map(|c| &c.entry).collect();
        let mut found = Vec::new();
        for check in kinds.checks_kinds() {
            found.extend(check(&all));
        }
        for (kind, e) in found {
            if let Some(c) = checked.get(&(kind, e.id.clone())) {
                let message = p.also(&e);
                p.fail_in(&c.entry, e.file.as_deref(), e.at, message);
            }
        }
    }
    for (kind, check) in kinds.checks_across() {
        let entries: Vec<&Entry> = checked
            .values()
            .filter(|c| c.entry.kind == kind)
            .map(|c| &c.entry)
            .collect();
        for e in check(&entries) {
            if let Some(c) = checked.get(&(kind.to_owned(), e.id.clone())) {
                let message = p.also(&e);
                p.fail_in(&c.entry, e.file.as_deref(), e.at, message);
            }
        }
    }
    // Named conditions: no cycles, and none with a quantifier used inside a quantifier.
    named_checks(&mut p, &checked);
    // Stage 6: references between entries.
    for (key, r) in &refs {
        let Some(c) = checked.get(key) else { continue };
        let entry = &c.entry;
        for (kind, id, sub, at, path) in &r.fields {
            let exists = match sub {
                // `entries` holds the same keys as the index, with a lookup that isn't a scan.
                None => entries.contains_key(&(kind.clone(), id.clone())),
                Some(s) => names
                    .sub_entries
                    .get(&(kind.clone(), id.clone()))
                    .is_some_and(|l| l.contains(s)),
            };
            if !exists {
                let what = sub
                    .as_ref()
                    .map_or_else(|| format!("`{id}`"), |s| format!("`{id}#{s}`"));
                p.fail(
                    entry,
                    Some(*at),
                    format!("`{path}`: no `{kind}` entry {what} exists"),
                );
            }
        }
    }
    // Dropping: invalid entries, then every entry that refers to a dropped one.
    let mut errors: Vec<ContentError> = std::mem::take(&mut p.file_errors);
    let mut dropped: BTreeMap<(String, String), String> = BTreeMap::new();
    let invalid: Vec<((String, String), Vec<ContentError>)> =
        std::mem::take(&mut p.errors).into_iter().collect();
    for (key, errs) in invalid {
        if key.0.is_empty() {
            errors.extend(errs);
            continue;
        }
        dropped.insert(
            key.clone(),
            errs.first().map(|e| e.message.clone()).unwrap_or_default(),
        );
        errors.extend(errs);
    }
    // With nothing dropped, nothing refers to a dropped entry.
    while !dropped.is_empty() {
        let mut more = Vec::new();
        for (key, c) in &checked {
            if dropped.contains_key(key) {
                continue;
            }
            let Some(r) = refs.get(key) else { continue };
            let mine: BTreeSet<(String, String)> = r
                .entries
                .iter()
                .cloned()
                .chain(r.fields.iter().map(|(k, id, ..)| (k.clone(), id.clone())))
                .filter(|k| k != key)
                .collect();
            if let Some(bad) = mine.iter().find(|k| dropped.contains_key(*k)) {
                more.push((key.clone(), c.entry.location(), bad.clone()));
            }
        }
        if more.is_empty() {
            break;
        }
        for (key, location, bad) in more {
            errors.push(ContentError {
                location,
                message: format!(
                    "refers to the `{}` entry `{}`, which is invalid: {}",
                    bad.0,
                    bad.1,
                    dropped.get(&bad).cloned().unwrap_or_default()
                ),
            });
            dropped.insert(
                key,
                format!("it refers to the invalid `{}` entry `{}`", bad.0, bad.1),
            );
        }
    }
    for key in dropped.keys() {
        checked.remove(key);
    }
    Validated {
        entries: checked,
        errors,
        warnings: Vec::new(),
    }
}

fn named_checks(p: &mut Pipeline<'_>, checked: &BTreeMap<(String, String), Checked>) {
    let named: BTreeMap<&str, &Checked> = checked
        .iter()
        .filter(|((k, _), _)| k == CONDITION_KIND)
        .map(|((_, id), c)| (id.as_str(), c))
        .collect();
    let uses = |c: &Checked| -> Vec<String> {
        c.conditions
            .iter()
            .flat_map(|(_, cc)| cc.named.iter().map(|(n, _)| n.clone()))
            .collect()
    };
    // Cycles: a depth-first search from each named condition.
    let mut reported: BTreeSet<Vec<String>> = BTreeSet::new();
    for start in named.keys() {
        let mut stack: Vec<(String, Vec<String>)> =
            vec![((*start).to_owned(), vec![(*start).to_owned()])];
        while let Some((at, path)) = stack.pop() {
            let Some(c) = named.get(at.as_str()) else {
                continue;
            };
            for next in uses(c) {
                if next == *start {
                    let mut cycle = path.clone();
                    cycle.sort();
                    if reported.insert(cycle)
                        && let Some(first) = named.get(*start)
                    {
                        let entry = first.entry.clone();
                        p.fail(
                            &entry,
                            None,
                            format!(
                                "named conditions use each other in a cycle: {} -> {}",
                                path.join(" -> "),
                                start
                            ),
                        );
                    }
                } else if !path.contains(&next) && path.len() < named.len() {
                    let mut longer = path.clone();
                    longer.push(next.clone());
                    stack.push((next, longer));
                }
            }
        }
    }
    // Which named conditions contain a quantifier, through other named conditions too.
    let mut quantified: BTreeSet<String> = named
        .iter()
        .filter(|(_, c)| c.conditions.iter().any(|(_, cc)| cc.has_quantifier))
        .map(|(id, _)| (*id).to_owned())
        .collect();
    loop {
        let before = quantified.len();
        for (id, c) in &named {
            if uses(c).iter().any(|u| quantified.contains(u)) {
                quantified.insert((*id).to_owned());
            }
        }
        if quantified.len() == before {
            break;
        }
    }
    for c in checked.values() {
        for (_, cc) in &c.conditions {
            for (name, at) in &cc.named_in_quantifier {
                if quantified.contains(name) {
                    let entry = c.entry.clone();
                    p.fail(&entry, Some(*at), format!("the named condition `{name}` contains a quantifier and is used inside another"));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
