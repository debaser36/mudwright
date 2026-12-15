//! The content stack: the game's content, then each mod in load order (ENG-DATA, Files and
//! entries; Validation and invalid content; ADR-0031). A mod with any invalid content is
//! disabled as a whole, so what remains is always consistent.

use std::collections::BTreeMap;
use std::ops::Range;

use crate::conflict::{Changes, Conflict};
use crate::index::{RootReport, check_root};
use crate::logic::LogicRegistry;
use crate::parse::{ContentError, Entry, Merged};
use crate::schema::{FieldType, KindRegistry, Schema};
use crate::text_keys::{GAME_ROOT, StackTexts};
use crate::translation::DefaultMessages;
use crate::validate::{Checked, Validated, validate_entries};
use crate::value::{Value, ValueKind};

/// One layer of content: the game's, or a mod's.
#[derive(Debug, Clone)]
pub struct Layer {
    /// The mod ID, or `None` for the game.
    pub mod_id: Option<String>,
    /// Its files as (name, text) pairs; names are unique across layers.
    pub files: Vec<(String, String)>,
}

/// A mod's state in the mod list (ENG-DATA-033).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModStatus {
    /// The mod ID.
    pub mod_id: String,
    /// Whether it is active.
    pub active: bool,
    /// Why it is disabled: its errors.
    pub errors: Vec<ContentError>,
}

/// The validated stack.
#[derive(Debug, Default)]
pub struct StackReport {
    /// The active content after every active mod.
    pub content: Validated,
    /// Each mod in load order, active or disabled with its errors.
    pub mods: Vec<ModStatus>,
    /// The default-language messages of the game's root and each active mod's, and the
    /// roots each key of the active content shows from (ENG-LOC, Text keys).
    pub texts: DefaultMessages,
    /// The running mods' overlapping changes to one entry, in load order (ENG-MOD-013).
    pub conflicts: Vec<Conflict>,
}

/// The byte ranges of the keys and the non-table values a patch sets, so errors in the
/// merged entry find the patch's file for them (ENG-MOD-011).
fn set_spans(value: &Value, out: &mut Vec<Range<usize>>) {
    match &value.kind {
        ValueKind::Table(t) => {
            for (_, key, v) in t {
                out.push(key.clone());
                set_spans(v, out);
            }
        }
        ValueKind::Array(items) => {
            out.push(value.span.clone());
            for v in items {
                set_spans(v, out);
            }
        }
        _ => out.push(value.span.clone()),
    }
}

/// Merges a patch into the entry it patches (ADR-0031): tables merge key by key, lists of
/// sub-entries by sub-entry ID, and every other value replaces the earlier one whole.
fn merge(base: &Value, patch: &Value, schema: &Schema) -> Value {
    let (ValueKind::Table(b), ValueKind::Table(p)) = (&base.kind, &patch.kind) else {
        return patch.clone();
    };
    let mut out = b.clone();
    for (key, span, value) in p {
        if matches!(key.as_str(), "patch" | "replace") {
            continue;
        }
        let ty = schema.field(key).map(|f| &f.ty);
        match out.iter_mut().find(|(k, _, _)| k == key) {
            None => out.push((key.clone(), span.clone(), value.clone())),
            Some((_, _, old)) => {
                *old = match ty {
                    Some(FieldType::Table(s)) => merge(old, value, s),
                    Some(FieldType::Map(elem)) => merge_map(old, value, elem),
                    // Component by component, and each component's fields by key.
                    Some(FieldType::Components) => {
                        merge_map(old, value, &FieldType::Table(Schema::default()))
                    }
                    Some(FieldType::SubEntries(s)) => merge_subs(old, value, s),
                    // The reserved `vars` table merges key by key too.
                    None if key == "vars" => merge(old, value, &Schema::default()),
                    _ => value.clone(),
                };
            }
        }
    }
    Value {
        kind: ValueKind::Table(out),
        span: base.span.clone(),
    }
}

/// Merges a patch into a map: key by key, each value by the map's element type, so a patch
/// to `actions.jump.gamepad` of a `bindings` entry replaces only that list.
fn merge_map(base: &Value, patch: &Value, elem: &FieldType) -> Value {
    let (ValueKind::Table(b), ValueKind::Table(p)) = (&base.kind, &patch.kind) else {
        return patch.clone();
    };
    let mut out = b.clone();
    for (key, span, value) in p {
        match out.iter_mut().find(|(k, _, _)| k == key) {
            None => out.push((key.clone(), span.clone(), value.clone())),
            Some((_, _, old)) => {
                *old = match elem {
                    FieldType::Table(s) => merge(old, value, s),
                    FieldType::Map(e) => merge_map(old, value, e),
                    _ => value.clone(),
                };
            }
        }
    }
    Value {
        kind: ValueKind::Table(out),
        span: base.span.clone(),
    }
}

fn merge_subs(base: &Value, patch: &Value, schema: &Schema) -> Value {
    let (ValueKind::Array(b), ValueKind::Array(p)) = (&base.kind, &patch.kind) else {
        return patch.clone();
    };
    let mut out = b.clone();
    for sub in p {
        let id = sub.get("id").and_then(Value::as_str);
        match out
            .iter_mut()
            .find(|s| s.get("id").and_then(Value::as_str) == id && id.is_some())
        {
            Some(old) => *old = merge(old, sub, schema),
            None => out.push(sub.clone()),
        }
    }
    Value {
        kind: ValueKind::Array(out),
        span: base.span.clone(),
    }
}

/// A patch merged into the entry before it, which remembers where each value came from.
fn merge_entry(old: &Entry, patch: &Entry, schema: &Schema) -> Entry {
    let mut merged = patch.clone();
    merged.fields = merge(&old.fields, &patch.fields, schema);
    let mut set = Vec::new();
    set_spans(&patch.fields, &mut set);
    merged.merged = Some(Box::new(Merged {
        set,
        base: old.clone(),
    }));
    merged.sub_entries = old.sub_entries.clone();
    for s in &patch.sub_entries {
        if !merged.sub_entries.iter().any(|m| m.id == s.id) {
            merged.sub_entries.push(s.clone());
        }
    }
    merged
}

fn error(entry: &Entry, message: String) -> ContentError {
    ContentError {
        location: entry.location(),
        message,
    }
}

/// Validates the game's content, then each mod over the content before it.
pub fn validate_stack(
    layers: &[Layer],
    kinds: &KindRegistry,
    logic: &LogicRegistry,
) -> StackReport {
    stack(None, layers, kinds, logic)
}

/// Validates mods over the game's cooked entries, as a release build's mod cooker does with
/// no game sources: patches merge into the decoded field trees (ADR-0031), and the game's
/// entries are checked again against the mods (ENG-DATA, Cooked form).
pub fn validate_mods_over(
    shipped: &[Checked],
    mods: &[Layer],
    kinds: &KindRegistry,
    logic: &LogicRegistry,
) -> StackReport {
    stack(Some(shipped), mods, kinds, logic)
}

fn stack(
    shipped: Option<&[Checked]>,
    layers: &[Layer],
    kinds: &KindRegistry,
    logic: &LogicRegistry,
) -> StackReport {
    let shipped = shipped.map(|entries| {
        let root = RootReport {
            entries: entries
                .iter()
                .map(|c| ((c.entry.kind.clone(), c.entry.id.clone()), c.entry.clone()))
                .collect(),
            errors: Vec::new(),
            warnings: Vec::new(),
        };
        (None, root, Vec::new())
    });
    let prepared = shipped.into_iter().chain(layers.iter().map(|l| {
        (
            l.mod_id.clone(),
            check_root(&l.files, kinds),
            l.files.clone(),
        )
    }));
    let mut report = StackReport::default();
    let mut files: Vec<(String, String)> = Vec::new();
    let mut active: BTreeMap<(String, String), Entry> = BTreeMap::new();
    let mut base_errors: Vec<ContentError> = Vec::new();
    // Entries of disabled mods, to name the cause when a later mod refers to them.
    let mut disabled_entries: BTreeMap<(String, String), String> = BTreeMap::new();
    let mut texts = StackTexts::default();
    let mut changes = Changes::default();
    for (mod_id, root, layer_files) in prepared {
        let mut errors = root.errors;
        // What the game's sources only warn about in a development build disables a mod,
        // as the mod cook rejects it.
        if mod_id.is_some() {
            errors.extend(root.warnings.iter().cloned());
        }
        let mut candidate = active.clone();
        // The field paths this mod changes in earlier entries, for conflicts.
        let mut changed: Vec<((String, String), Vec<String>)> = Vec::new();
        for (key, entry) in &root.entries {
            let earlier = active.get(key);
            match (mod_id.is_some(), earlier, entry.replace, entry.patch) {
                (false, _, true, _) | (false, _, _, true) => errors.push(error(
                    entry,
                    "the game's own content can't replace or patch an entry".to_owned(),
                )),
                (true, _, true, true) => errors.push(error(entry, "an entry can't both replace and patch".to_owned())),
                (true, Some(old), false, false) => errors.push(error(
                    entry,
                    format!(
                        "the `{}` entry `{}` already exists at {}, {}; replace it with `replace = true` or patch it with `patch = true`",
                        entry.kind, entry.id, old.file, old.position
                    ),
                )),
                (true, None, true, _) | (true, None, _, true) => {
                    let what = if entry.replace { "replace" } else { "patch" };
                    errors.push(error(
                        entry,
                        format!("there is no earlier `{}` entry `{}` to {what}", entry.kind, entry.id),
                    ));
                }
                (true, Some(old), false, true) => {
                    let schema = kinds.get(&entry.kind).map(|k| k.schema.clone()).unwrap_or_default();
                    changed.push((key.clone(), Changes::of(entry, &schema)));
                    candidate.insert(key.clone(), merge_entry(old, entry, &schema));
                }
                _ => {
                    if earlier.is_some() && entry.replace {
                        changed.push((key.clone(), vec![String::new()]));
                    }
                    candidate.insert(key.clone(), entry.clone());
                }
            }
        }
        let mut with = files.clone();
        with.extend(layer_files.iter().cloned());
        let validated = validate_entries(&candidate, errors.clone(), &with, kinds, logic);
        match &mod_id {
            None => {
                // The game's content: invalid entries are dropped, the rest stay.
                for (key, entry) in &root.entries {
                    if validated.entries.contains_key(key) {
                        texts.put(GAME_ROOT, entry, kinds);
                    }
                }
                base_errors = validated.errors.clone();
                active = validated
                    .entries
                    .iter()
                    .map(|(k, c)| (k.clone(), c.entry.clone()))
                    .collect();
                files = with;
                report.content = validated;
                report.content.warnings = root.warnings;
            }
            Some(mod_id) => {
                // Errors the game's content had already don't count against the mod.
                let mut new: Vec<ContentError> = validated
                    .errors
                    .iter()
                    .filter(|e| !base_errors.contains(e))
                    .cloned()
                    .collect();
                for e in &mut new {
                    // A missing entry that a disabled mod holds names that mod as the cause.
                    if let Some(owner) = disabled_entries.iter().find_map(|((_, id), m)| {
                        e.message.contains(&format!("`{id}`")).then_some(m.clone())
                    }) {
                        e.message
                            .push_str(&format!(" (it is in the disabled mod `{owner}`)"));
                    }
                }
                if new.is_empty() {
                    for (key, paths) in changed {
                        for c in changes.add(&key, mod_id, paths) {
                            log::warn!("mod conflict: {c}");
                            report.conflicts.push(c);
                        }
                    }
                    for entry in root.entries.values() {
                        if entry.patch {
                            texts.patch(mod_id, entry, kinds);
                        } else {
                            texts.put(mod_id, entry, kinds);
                        }
                    }
                    active = validated
                        .entries
                        .iter()
                        .map(|(k, c)| (k.clone(), c.entry.clone()))
                        .collect();
                    files = with;
                    report.content = validated;
                    report.mods.push(ModStatus {
                        mod_id: mod_id.clone(),
                        active: true,
                        errors: Vec::new(),
                    });
                } else {
                    for key in root.entries.keys() {
                        disabled_entries.insert(key.clone(), mod_id.clone());
                    }
                    // Entries that failed their own checks belong to the mod too.
                    for e in new
                        .iter()
                        .filter(|e| layer_files.iter().any(|(f, _)| f == e.location.file()))
                    {
                        if !e.location.entry().is_empty() {
                            disabled_entries.insert(
                                (String::new(), e.location.entry().to_owned()),
                                mod_id.clone(),
                            );
                        }
                    }
                    log::error!("the mod `{mod_id}` is disabled: {} errors", new.len());
                    report.mods.push(ModStatus {
                        mod_id: mod_id.clone(),
                        active: false,
                        errors: new
                            .into_iter()
                            .map(|e| ContentError {
                                location: e.location.in_mod(mod_id),
                                ..e
                            })
                            .collect(),
                    });
                }
            }
        }
    }
    report.texts = texts.into_messages();
    report
}

#[cfg(test)]
mod patch_tests;
#[cfg(test)]
mod tests;
