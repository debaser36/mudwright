//! Renames of entries, sub-entries, and assets (ENG-EDIT, Renames): every reference to the
//! renamed thing in every content root, found as byte ranges by the parsers, and the span
//! edits of the target root's sources, with an asset's file move, as one commit.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::Range;
use std::path::Path;

use mudwright_assets::{
    KindRegistry as AssetKinds, LogicalPath, RULES_FILE, RuleSet, Setting, parse_rules,
};
use mudwright_content::condition::{Effect, Expr, Node};
use mudwright_content::strings::decode_map;
use mudwright_content::{
    CONDITION_KIND, Entry, FieldType, KindRegistry, LineIndex, LogicRegistry, PLACE_ENTITY_KIND,
    SOURCE_EXTENSIONS, Schema, Type, Value, ValueKind, entry_texts, is_valid_id, parse_condition,
    parse_effect, parse_source, po_path,
};
use mudwright_core::{Classify, Position, Severity};

use crate::Commit;

/// One content root's source files, each with its path relative to the root and its text.
#[derive(Debug, Clone, Copy)]
pub struct RootFiles<'a> {
    /// The root's name, as text keys and PO files name it (ENG-LOC).
    pub name: &'a str,
    /// Its source files.
    pub files: &'a [(String, String)],
}

/// What a rename renames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Renamed {
    /// An entry, by kind and ID.
    Entry { kind: String, id: String },
    /// A sub-entry, by its entry's kind and ID and its own ID. A placed entity is a
    /// sub-entry of its place entry.
    SubEntry {
        kind: String,
        entry: String,
        sub: String,
    },
    /// An asset, by its logical path (ADR-0006); its sub-assets keep their names.
    Asset { path: String },
}

impl Renamed {
    /// Whether saves can hold the renamed thing, so saves made before the rename lose it:
    /// entry IDs and sub-entry IDs, a placed entity's persistent ID among them, but not
    /// asset paths.
    pub fn saves_hold(&self) -> bool {
        !matches!(self, Self::Asset { .. })
    }

    fn old(&self) -> &str {
        match self {
            Self::Entry { id, .. } => id,
            Self::SubEntry { sub, .. } => sub,
            Self::Asset { path } => path,
        }
    }

    /// Whether an asset reference, a logical path or `<path>#<sub-asset>`, names the
    /// renamed asset.
    fn names_asset(&self, reference: &str) -> bool {
        match self {
            Self::Asset { path } => reference
                .strip_prefix(path.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('#')),
            _ => false,
        }
    }
}

/// An import setting whose resolved value changes because a rename moves an asset's file
/// where other import rules apply (ENG-ASSET, Import settings).
#[derive(Debug, Clone, PartialEq)]
pub struct SettingChange {
    /// The setting's name.
    pub name: String,
    /// Its value for the file where it is now.
    pub before: Setting,
    /// Its value for the file where the rename moves it.
    pub after: Setting,
}

/// A reference to the renamed thing, or its declaration, in a source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    /// The content root that holds it.
    pub root: String,
    /// The file, relative to the root.
    pub file: String,
    /// The byte range of the old ID.
    pub range: Range<usize>,
    /// Where it is, for the list shown before the rename writes.
    pub position: Position,
}

/// What a rename will do, listed before it writes.
#[derive(Debug, Clone, PartialEq)]
pub struct RenamePlan {
    /// The span edits of the target root, as one commit.
    pub commit: Commit,
    /// The declaration and every reference the commit rewrites, in file order.
    pub changes: Vec<Reference>,
    /// References in other content roots, which stay as they are and will break.
    pub broken: Vec<Reference>,
    /// Whether to warn that saves made before the rename lose the reference.
    pub save_warning: bool,
    /// For an asset, its source file's move, from and to; the commit holds it too.
    pub moved: Option<(String, String)>,
    /// For an asset, the import settings that change with the move.
    pub settings: Vec<SettingChange>,
}

/// Why a rename is refused; nothing is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameError {
    /// The new ID breaks the ID rule (ENG-DATA, Files and entries).
    InvalidId { id: String },
    /// The new logical path breaks the naming rules (ADR-0006).
    InvalidPath { path: String, problem: String },
    /// Something of the same kind already has the new ID.
    Exists { id: String },
    /// Another content root declares the renamed thing, so the target root can't rename it.
    OtherRoot { root: String },
    /// No active content root declares the renamed thing.
    NotFound,
}

impl fmt::Display for RenameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidId { id } => write!(
                f,
                "`{id}` isn't a valid ID: lowercase ASCII letters, digits, and `_`, \
                 starting with a letter, and no keyword"
            ),
            Self::InvalidPath { path, problem } => {
                write!(f, "`{path}` isn't a valid logical path: {problem}")
            }
            Self::Exists { id } => write!(f, "`{id}` already exists"),
            Self::OtherRoot { root } => write!(
                f,
                "the content root `{root}` declares it, so it can be renamed only there"
            ),
            Self::NotFound => f.write_str("no active content root declares it"),
        }
    }
}

impl std::error::Error for RenameError {}

impl Classify for RenameError {
    fn severity(&self) -> Severity {
        Severity::Recoverable
    }
}

/// The parsed sources of the active content roots, for renames. Roots are in load order.
pub struct RenameIndex<'a> {
    roots: Vec<ParsedRoot<'a>>,
    kinds: &'a KindRegistry,
    logic: &'a LogicRegistry,
    components: BTreeMap<String, FieldType>,
    asset_kinds: Option<&'a AssetKinds>,
    /// Each root's asset source files, by logical path, in load order.
    assets: Vec<(&'a str, BTreeMap<String, &'a str>)>,
}

struct ParsedRoot<'a> {
    name: &'a str,
    files: &'a [(String, String)],
    /// The entries of each file, by the file's index.
    entries: Vec<Vec<Entry>>,
}

impl<'a> RenameIndex<'a> {
    /// Parses every source file of the roots.
    pub fn new(roots: &[RootFiles<'a>], kinds: &'a KindRegistry, logic: &'a LogicRegistry) -> Self {
        let roots = roots
            .iter()
            .map(|r| ParsedRoot {
                name: r.name,
                files: r.files,
                entries: r
                    .files
                    .iter()
                    .map(|(file, text)| {
                        let source = file
                            .rsplit_once('.')
                            .is_some_and(|(_, ext)| SOURCE_EXTENSIONS.contains(&ext));
                        if source {
                            parse_source(file, text, kinds).entries
                        } else {
                            Vec::new()
                        }
                    })
                    .collect(),
            })
            .collect();
        Self {
            roots,
            kinds,
            logic,
            components: BTreeMap::new(),
            asset_kinds: None,
            assets: Vec::new(),
        }
    }

    /// Adds each root's asset source files, as paths relative to the root, so assets can be
    /// renamed. The asset kinds give the import settings, and the import rules files among
    /// the target root's files give the rules that resolve them, so a rename lists the
    /// settings its move changes. Roots are in load order.
    pub fn with_assets(mut self, kinds: &'a AssetKinds, roots: &[(&'a str, &'a [String])]) -> Self {
        self.asset_kinds = Some(kinds);
        self.assets = roots
            .iter()
            .map(|(root, files)| {
                let by_path = files
                    .iter()
                    .filter_map(|f| {
                        let path = LogicalPath::of_source(Path::new(f)).ok()?;
                        Some((path.as_str().to_owned(), f.as_str()))
                    })
                    .collect();
                (*root, by_path)
            })
            .collect();
        self
    }

    /// Adds the types of the serializable components by registered name, so references
    /// in `components` tables are found too (ENG-ARCH-015).
    pub fn with_components(mut self, types: BTreeMap<String, FieldType>) -> Self {
        self.components = types;
        self
    }

    fn entries(&self) -> impl Iterator<Item = (&str, &Entry)> {
        self.roots
            .iter()
            .flat_map(|r| r.entries.iter().flatten().map(move |e| (r.name, e)))
    }

    /// Whether the target root can rename it: refused, with the reason, if another root
    /// declares it. A disabled rename command shows this reason.
    pub fn can_rename(&self, target: &str, what: &Renamed) -> Result<(), RenameError> {
        self.declared(target, what).map(|_| ())
    }

    /// The entry that declares the renamed thing, if the target root holds it: the first
    /// entry in load order of that kind and ID that isn't a patch.
    fn declared(&self, target: &str, what: &Renamed) -> Result<Declared<'_>, RenameError> {
        let Some((kind, id)) = what.entry() else {
            return self.declared_asset(target, what.old()).map(Declared::Asset);
        };
        let (root, entry) = self
            .entries()
            .find(|(_, e)| e.kind == kind && e.id == id && !e.patch)
            .ok_or(RenameError::NotFound)?;
        if root != target {
            return Err(RenameError::OtherRoot {
                root: root.to_owned(),
            });
        }
        if let Renamed::SubEntry { sub, .. } = what
            && !entry.sub_entries.iter().any(|s| s.id == *sub)
        {
            return Err(RenameError::NotFound);
        }
        Ok(Declared::Entry(entry))
    }

    /// The asset's source file, if the target root holds it: the first root in load order
    /// with a file at the logical path declares it, and later ones replace it.
    fn declared_asset(&self, target: &str, path: &str) -> Result<&str, RenameError> {
        let (root, file) = self
            .assets
            .iter()
            .find_map(|(root, files)| files.get(path).map(|f| (*root, *f)))
            .ok_or(RenameError::NotFound)?;
        if root != target {
            return Err(RenameError::OtherRoot {
                root: root.to_owned(),
            });
        }
        Ok(file)
    }

    /// The asset's file move, and the import settings the move changes.
    fn asset_move(
        &self,
        target: &str,
        file: &str,
        new_path: &str,
    ) -> Result<((String, String), Vec<SettingChange>), RenameError> {
        if let Err(e) = LogicalPath::new(new_path) {
            return Err(RenameError::InvalidPath {
                path: new_path.to_owned(),
                problem: e.to_string(),
            });
        }
        if self
            .assets
            .iter()
            .any(|(_, files)| files.contains_key(new_path))
        {
            return Err(RenameError::Exists {
                id: new_path.to_owned(),
            });
        }
        let ext = Path::new(file).extension().map(|e| e.to_string_lossy());
        let to = match &ext {
            Some(ext) => format!("{new_path}.{ext}"),
            None => new_path.to_owned(),
        };
        let mut settings = Vec::new();
        let kind = self
            .asset_kinds
            .zip(ext.as_deref())
            .and_then(|(kinds, ext)| Some((kinds, kinds.for_extension(ext)?)));
        if let Some((kinds, kind)) = kind {
            let rules = self.rules(target, kinds);
            let before = rules.resolve(Path::new(file), &kind.settings);
            let after = rules.resolve(Path::new(&to), &kind.settings);
            for (name, old) in before {
                if let Some(new) = after.get(&name)
                    && *new != old
                {
                    settings.push(SettingChange {
                        name,
                        before: old,
                        after: new.clone(),
                    });
                }
            }
        }
        Ok(((file.to_owned(), to), settings))
    }

    /// The import rules of the target root's rules files. A file that doesn't parse adds no
    /// rules; the cook reports it.
    fn rules(&self, target: &str, kinds: &AssetKinds) -> RuleSet {
        let mut rules = RuleSet::new();
        for root in self.roots.iter().filter(|r| r.name == target) {
            for (file, text) in root.files {
                let dir = match file.rsplit_once('/') {
                    Some((dir, RULES_FILE)) => dir,
                    None if file == RULES_FILE => "",
                    _ => continue,
                };
                if let Ok(parsed) = parse_rules(file, text, kinds) {
                    rules.insert(Path::new(dir), parsed);
                }
            }
        }
        rules
    }

    /// Plans renaming `what` to `new_id` in the target root: refused if the target root
    /// doesn't declare it, or if the new ID is invalid or taken.
    ///
    /// For an asset, `new_id` is the new logical path: refused if it breaks the naming rules
    /// or another file has it.
    pub fn plan(
        &self,
        target: &str,
        what: &Renamed,
        new_id: &str,
    ) -> Result<RenamePlan, RenameError> {
        if !matches!(what, Renamed::Asset { .. }) && !is_valid_id(new_id) {
            return Err(RenameError::InvalidId {
                id: new_id.to_owned(),
            });
        }
        let (declared, moved, settings) = match self.declared(target, what)? {
            Declared::Entry(entry) => (Some(entry), None, Vec::new()),
            Declared::Asset(file) => {
                let (moved, settings) = self.asset_move(target, file, new_id)?;
                (None, Some(moved), settings)
            }
        };
        let taken = match (what, declared) {
            (Renamed::Entry { kind, .. }, _) => self
                .entries()
                .any(|(_, e)| e.kind == *kind && e.id == new_id),
            (Renamed::SubEntry { .. }, Some(declared)) => {
                declared.sub_entries.iter().any(|s| s.id == new_id)
            }
            _ => false,
        };
        if taken {
            return Err(RenameError::Exists {
                id: new_id.to_owned(),
            });
        }
        // A bare ID where any unique entry fits means the renamed entry only if no entry
        // of another kind has the same ID.
        let ambiguous = match what {
            Renamed::Entry { kind, id } => {
                self.entries().any(|(_, e)| e.id == *id && e.kind != *kind)
            }
            Renamed::SubEntry { .. } | Renamed::Asset { .. } => false,
        };
        let keys = declared
            .map(|d| self.renamed_keys(d, what, new_id))
            .unwrap_or_default();
        let mut changes = Vec::new();
        let mut broken = Vec::new();
        let mut commit = Commit::new(&format!("rename `{}` to `{new_id}`", what.old()));
        if let Some((from, to)) = &moved {
            commit = commit.move_file(from, to);
        }
        for root in &self.roots {
            for ((file, text), entries) in root.files.iter().zip(&root.entries) {
                let mut finder = Finder {
                    what,
                    kinds: self.kinds,
                    logic: self.logic,
                    components: &self.components,
                    ambiguous,
                    text,
                    found: Vec::new(),
                };
                for entry in entries {
                    finder.entry(entry);
                }
                let mut found: Vec<_> = finder
                    .found
                    .into_iter()
                    .map(|r| (r, what.old(), new_id))
                    .collect();
                found.extend(po_keys(file, text, target, &keys));
                // Only ranges that hold the old text, once each, in file order.
                found.retain(|(r, old, _)| text.get(r.clone()) == Some(*old));
                found.sort_by_key(|(r, _, _)| (r.start, r.end));
                found.dedup_by_key(|(r, _, _)| (r.start, r.end));
                if found.is_empty() {
                    continue;
                }
                let lines = LineIndex::new(text);
                let refs = found.iter().map(|(range, _, _)| Reference {
                    root: root.name.to_owned(),
                    file: file.clone(),
                    range: range.clone(),
                    position: lines.position(text, range.start),
                });
                if root.name == target {
                    changes.extend(refs);
                    let edits = found
                        .iter()
                        .map(|(r, _, new)| (r.clone(), (*new).to_owned()))
                        .collect();
                    commit = commit.replace(file, text, edits);
                } else {
                    broken.extend(refs);
                }
            }
        }
        Ok(RenamePlan {
            commit,
            changes,
            broken,
            save_warning: what.saves_hold(),
            moved,
            settings,
        })
    }

    /// The text keys of the renamed thing's texts, old and new, where they change.
    fn renamed_keys(
        &self,
        declared: &Entry,
        what: &Renamed,
        new_id: &str,
    ) -> Vec<(String, String)> {
        let mut renamed = declared.clone();
        match what {
            Renamed::Entry { .. } => renamed.id = new_id.to_owned(),
            Renamed::SubEntry { sub, .. } => {
                let fields: BTreeSet<_> = declared
                    .sub_entries
                    .iter()
                    .filter(|s| s.id == *sub)
                    .map(|s| s.field.as_str())
                    .collect();
                for field in fields {
                    let Some(ValueKind::Array(items)) =
                        table_mut(&mut renamed.fields, field).map(|v| &mut v.kind)
                    else {
                        continue;
                    };
                    for item in items {
                        if let Some(id) = table_mut(item, "id")
                            && id.as_str() == Some(sub)
                        {
                            id.kind = ValueKind::String(new_id.to_owned());
                        }
                    }
                }
            }
            Renamed::Asset { .. } => return Vec::new(),
        }
        let old = entry_texts(declared, self.kinds);
        let new = entry_texts(&renamed, self.kinds);
        old.into_iter()
            .zip(new)
            .filter(|(a, b)| a.key != b.key)
            .map(|(a, b)| (a.key, b.key))
            .collect()
    }
}

/// What declares the renamed thing: an entry, or an asset's source file.
enum Declared<'e> {
    Entry(&'e Entry),
    Asset(&'e str),
}

impl Renamed {
    /// The kind and ID of the entry that is, or holds, the renamed thing; `None` for an
    /// asset.
    fn entry(&self) -> Option<(&str, &str)> {
        match self {
            Self::Entry { kind, id } => Some((kind, id)),
            Self::SubEntry { kind, entry, .. } => Some((kind, entry)),
            Self::Asset { .. } => None,
        }
    }
}

fn table_mut<'v>(value: &'v mut Value, key: &str) -> Option<&'v mut Value> {
    match &mut value.kind {
        ValueKind::Table(fields) => fields
            .iter_mut()
            .find(|(k, _, _)| k == key)
            .map(|f| &mut f.2),
        _ => None,
    }
}

/// The keys of `msgctxt` lines in a PO file that translates the target root's texts, where
/// the key is an old key of the renamed thing's texts, each with the old and new key.
fn po_keys<'k>(
    file: &str,
    text: &str,
    target: &str,
    keys: &'k [(String, String)],
) -> Vec<(Range<usize>, &'k str, &'k str)> {
    const CONTEXT: &str = "msgctxt \"";
    if keys.is_empty() || po_path(file).is_none_or(|(_, root)| root != target) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let start = at + CONTEXT.len();
        at += line.len();
        let Some((key, _)) = line
            .strip_prefix(CONTEXT)
            .and_then(|rest| rest.split_once('"'))
        else {
            continue;
        };
        if let Some((old, new)) = keys.iter().find(|(old, _)| old == key) {
            let (changed, old, new) = changed_segments(old, new);
            out.push((start + changed.start..start + changed.end, old, new));
        }
    }
    out
}

/// The dot-separated segments where two text keys differ: their range in the old key, and
/// the old and new text, such as the entry ID in `item.iron_sword.name`.
fn changed_segments<'k>(old: &'k str, new: &'k str) -> (Range<usize>, &'k str, &'k str) {
    let common = |a: &mut dyn Iterator<Item = u8>, b: &mut dyn Iterator<Item = u8>| {
        a.zip(b).take_while(|(x, y)| x == y).count()
    };
    let shorter = old.len().min(new.len());
    let prefix = common(&mut old.bytes(), &mut new.bytes());
    let prefix = old[..prefix].rfind('.').map_or(0, |i| i + 1);
    let suffix = common(&mut old.bytes().rev(), &mut new.bytes().rev()).min(shorter - prefix);
    let suffix = old[old.len() - suffix..]
        .find('.')
        .map_or(0, |i| suffix - i);
    let range = prefix..old.len() - suffix;
    (range.clone(), &old[range], &new[prefix..new.len() - suffix])
}

/// Finds the byte ranges of a file's text where its entries declare or name the renamed
/// thing, guided by the kinds' schemas and the logic registry's signatures.
struct Finder<'f> {
    what: &'f Renamed,
    kinds: &'f KindRegistry,
    logic: &'f LogicRegistry,
    components: &'f BTreeMap<String, FieldType>,
    ambiguous: bool,
    text: &'f str,
    found: Vec<Range<usize>>,
}

impl Finder<'_> {
    fn entry(&mut self, entry: &Entry) {
        if self
            .what
            .entry()
            .is_some_and(|(kind, id)| entry.kind == kind && entry.id == id)
        {
            match self.what {
                // The declaration, and the ID of a patch or replacement of it.
                Renamed::Entry { .. } => {
                    if let Some(v) = entry.fields.get("id") {
                        self.whole(v);
                    }
                }
                Renamed::SubEntry { sub, .. } => {
                    for s in entry.sub_entries.iter().filter(|s| s.id == *sub) {
                        let Some(ValueKind::Array(items)) =
                            entry.fields.get(&s.field).map(|v| &v.kind)
                        else {
                            continue;
                        };
                        for v in items.iter().filter_map(|item| item.get("id")) {
                            self.whole(v);
                        }
                    }
                }
                Renamed::Asset { .. } => {}
            }
        }
        if let Some(kind) = self.kinds.get(&entry.kind) {
            self.fields(&entry.fields, &kind.schema);
        }
    }

    fn fields(&mut self, value: &Value, schema: &Schema) {
        for field in &schema.fields {
            if let Some(v) = value.get(&field.name) {
                self.value(v, &field.ty);
            }
        }
    }

    /// A string value's text, and for each of its bytes, and one past its end, the byte
    /// offset in the file.
    fn decoded<'v>(&self, value: &'v Value) -> Option<(&'v str, Vec<usize>)> {
        let ValueKind::String(s) = &value.kind else {
            return None;
        };
        Some((s, decode_map(self.text, value.span.clone())))
    }

    /// Records ranges of a string value's text, mapped into the file.
    fn record(&mut self, map: &[usize], ranges: impl IntoIterator<Item = Range<usize>>) {
        for r in ranges {
            if let (Some(&start), Some(&end)) = (map.get(r.start), map.get(r.end)) {
                self.found.push(start..end);
            }
        }
    }

    /// A string value that is the old ID as a whole.
    fn whole(&mut self, value: &Value) {
        if let Some((s, map)) = self.decoded(value)
            && s == self.what.old()
        {
            self.record(&map, Some(0..s.len()));
        }
    }

    fn value(&mut self, value: &Value, ty: &FieldType) {
        match (ty, &value.kind) {
            (FieldType::EntryRef(k), ValueKind::String(_)) => {
                if let Renamed::Entry { kind, .. } = self.what
                    && k == kind
                {
                    self.whole(value);
                }
            }
            (FieldType::AssetPath, ValueKind::String(_)) => {
                if let Some((s, map)) = self.decoded(value)
                    && self.what.names_asset(s)
                {
                    self.record(&map, Some(0..self.what.old().len()));
                }
            }
            (FieldType::SubEntryRef(k), ValueKind::String(_)) => {
                let Some((s, map)) = self.decoded(value) else {
                    return;
                };
                if let Some((e, sub)) = s.split_once('#') {
                    let ranges = name_refs(self.what, k, e, Some(sub));
                    self.record(&map, ranges);
                }
            }
            (FieldType::Condition, ValueKind::String(_)) => {
                let Some((s, map)) = self.decoded(value) else {
                    return;
                };
                if let Ok(node) = parse_condition(s) {
                    let mut ranges = Vec::new();
                    self.node(s, &node, None, &mut ranges);
                    self.record(&map, ranges);
                }
            }
            (FieldType::Effects, ValueKind::Array(items)) => {
                for item in items {
                    let Some((s, map)) = self.decoded(item) else {
                        continue;
                    };
                    let mut ranges = Vec::new();
                    match parse_effect(s) {
                        Ok(Effect::Call(node)) => self.call(s, &node, true, &mut ranges),
                        Ok(Effect::Assign { name, at, value }) => {
                            self.var(&name, at, &mut ranges);
                            self.node(s, &value, None, &mut ranges);
                        }
                        Err(_) => {}
                    }
                    self.record(&map, ranges);
                }
            }
            (FieldType::List(t), ValueKind::Array(items)) => {
                for item in items {
                    self.value(item, t);
                }
            }
            (FieldType::SubEntries(s) | FieldType::Table(s), ValueKind::Array(items)) => {
                for item in items {
                    self.fields(item, s);
                }
            }
            (FieldType::Table(s), ValueKind::Table(_)) => self.fields(value, s),
            (FieldType::Map(t), ValueKind::Table(fields)) => {
                for (_, _, v) in fields {
                    self.value(v, t);
                }
            }
            (FieldType::Components, ValueKind::Table(fields)) => {
                for (name, _, v) in fields {
                    if let Some(t) = self.components.get(name) {
                        self.value(v, t);
                    }
                }
            }
            _ => {}
        }
    }

    /// A variable's name, `<kind>.<entry>.<name>`, names its entry.
    fn var(&self, parts: &[String], at: usize, out: &mut Vec<Range<usize>>) {
        if let (Renamed::Entry { kind, id }, [k, e, _]) = (self.what, parts)
            && k == kind
            && e == id
        {
            let start = at + k.len() + 1;
            out.push(start..start + e.len());
        }
    }

    /// The ranges of a condition expression, in the condition's text, that name the renamed
    /// thing. `want` is the parameter type the expression is an argument for.
    fn node(&self, text: &str, node: &Node, want: Option<&Type>, out: &mut Vec<Range<usize>>) {
        let at = node.at;
        match &node.expr {
            Expr::Name { parts, sub } => {
                if parts.len() == 3 && sub.is_none() {
                    self.var(parts, at, out);
                    return;
                }
                let [name] = parts.as_slice() else {
                    return;
                };
                let relative = match want {
                    Some(Type::Entry(k)) if sub.is_none() => name_refs(self.what, k, name, None),
                    Some(Type::SubEntry(k)) => name_refs(self.what, k, name, sub.as_deref()),
                    Some(Type::Template(kinds)) if sub.is_none() => kinds
                        .iter()
                        .find_map(|k| name_refs(self.what, k, name, None)),
                    // A unique entry's ID, or a placed entity as `<place>#<name>`.
                    Some(Type::Entity) => match sub {
                        Some(_) => name_refs(self.what, PLACE_ENTITY_KIND, name, sub.as_deref()),
                        None if !self.ambiguous => self
                            .what
                            .entry()
                            .and_then(|(kind, _)| name_refs(self.what, kind, name, None)),
                        None => None,
                    },
                    // A named condition.
                    None if sub.is_none() => name_refs(self.what, CONDITION_KIND, name, None),
                    _ => None,
                };
                // The parser gives where the name starts; the name is written without spaces.
                if let Some(r) = relative {
                    let range = at + r.start..at + r.end;
                    if text.get(range.clone()) == Some(self.what.old()) {
                        out.push(range);
                    }
                }
            }
            Expr::Call { .. } => self.call(text, node, false, out),
            Expr::Not(a) | Expr::Neg(a) => self.node(text, a, None, out),
            Expr::And(a, b)
            | Expr::Or(a, b)
            | Expr::Add(a, b)
            | Expr::Sub(a, b)
            | Expr::Compare(_, a, b) => {
                self.node(text, a, None, out);
                self.node(text, b, None, out);
            }
            Expr::Quant {
                collection, body, ..
            } => {
                self.node(text, collection, None, out);
                self.node(text, body, None, out);
            }
            // An asset path in quotes; the parser gives where the opening quote is.
            Expr::Asset(path) => {
                if self.what.names_asset(path) {
                    let start = at + 1;
                    out.push(start..start + self.what.old().len());
                }
            }
            Expr::Bool(_) | Expr::Int(_) | Expr::Float(_) => {}
        }
    }

    /// A call's arguments, each typed by the query function's or effect type's signature.
    fn call(&self, text: &str, node: &Node, effect: bool, out: &mut Vec<Range<usize>>) {
        let Expr::Call { name, args } = &node.expr else {
            return;
        };
        let params = if effect {
            (0..)
                .map_while(|i| self.logic.effect_sig(i))
                .find(|s| s.name == *name)
                .map(|s| s.params.clone())
        } else {
            (0..)
                .map_while(|i| self.logic.query_sig(i))
                .find(|s| s.name == *name)
                .map(|s| s.params.clone())
        }
        .unwrap_or_default();
        for (i, arg) in args.iter().enumerate() {
            self.node(text, arg, params.get(i), out);
        }
    }
}

/// The range, relative to the start of `entry`, of a reference `<entry>` or
/// `<entry>#<sub>` of kind `kind` that names the renamed thing.
fn name_refs(what: &Renamed, kind: &str, entry: &str, sub: Option<&str>) -> Option<Range<usize>> {
    match (what, sub) {
        (Renamed::Entry { kind: k, id }, _) if k == kind && id == entry => Some(0..entry.len()),
        (
            Renamed::SubEntry {
                kind: k,
                entry: e,
                sub: old,
            },
            Some(s),
        ) if k == kind && e == entry && s == old => {
            let start = entry.len() + 1;
            Some(start..start + s.len())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(what: &Renamed, condition: &str) -> Vec<String> {
        let kinds = KindRegistry::new();
        let logic = LogicRegistry::new();
        let components = BTreeMap::new();
        let finder = Finder {
            what,
            kinds: &kinds,
            logic: &logic,
            components: &components,
            ambiguous: false,
            text: "",
            found: Vec::new(),
        };
        let node = parse_condition(condition).unwrap();
        let mut out = Vec::new();
        finder.node(condition, &node, None, &mut out);
        out.into_iter().map(|r| condition[r].to_owned()).collect()
    }

    // req: ENG-EDIT-010
    #[test]
    fn variables_of_the_entry_and_named_conditions_are_references() {
        let ware = Renamed::Entry {
            kind: "ware".to_owned(),
            id: "iron_sword".to_owned(),
        };
        let condition = "ware.iron_sword.sold > 2 and not ware.bread.sold > 0";
        assert_eq!(found(&ware, condition), ["iron_sword"]);
        let named = Renamed::Entry {
            kind: CONDITION_KIND.to_owned(),
            id: "armed".to_owned(),
        };
        assert_eq!(found(&named, "armed or not armed_well"), ["armed"]);
    }

    // req: ENG-EDIT-011
    #[test]
    fn a_renamed_text_key_changes_only_its_renamed_segment() {
        let (range, old, new) = changed_segments("ware.iron_sword.name", "ware.steel_sword.name");
        assert_eq!((range, old, new), (5..15, "iron_sword", "steel_sword"));
        let (range, old, new) = changed_segments("text.sword", "text.blade");
        assert_eq!((range, old, new), (5..10, "sword", "blade"));
        let (range, old, new) = changed_segments("quest.main.a.journal", "quest.main.ab.journal");
        assert_eq!((range, old, new), (11..12, "a", "ab"));
    }
}
