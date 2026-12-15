//! The cooked form of data content (ENG-DATA, Cooked form): each validated entry as binary
//! bytes with its logic compiled, stored in packages under the hash of its kind and ID.

use std::fmt;
use std::path::{Path, PathBuf};

use mudwright_assets::{AssetId, CookedAsset, KindId, Package, write_package};
use mudwright_core::Position;

use crate::condition::{CompareOp, Quantifier};
use crate::export::read_lang_files;
use crate::language::{LANGUAGE_KIND, LanguageRules};
use crate::logic::{Compiled, CompiledCondition, CompiledEffect, EntityName, LogicRegistry, Type};
use crate::parse::{ContentError, Entry, SubEntry};
use crate::schema::KindRegistry;
use crate::text_keys::{GAME_ROOT, entry_texts};
use crate::translation::{
    DefaultMessages, LanguageTable, LocProblem, PoSource, check_po_files, same_tag,
};
use crate::validate::{Checked, Validated, Variable, validate};
use crate::value::{Value, ValueKind};

/// The package kind of data content entries.
pub const CONTENT_PACKAGE_KIND: &str = "content";
/// The cooked form's format version; bumped when the encoding changes.
pub(crate) const FORMAT: u8 = 1;
/// The deepest value or logic tree a cooked entry may hold, so damaged bytes can't recurse
/// without bound.
const MAX_DEPTH: usize = 1024;

/// An entry's package key: the hash of its kind and entry ID, computed like an asset ID, so
/// moving it to another file changes nothing (ENG-DATA-003).
pub fn entry_key(kind: &str, id: &str) -> AssetId {
    AssetId::of(&entry_name(kind, id))
}

fn entry_name(kind: &str, id: &str) -> String {
    format!("{kind}:{id}")
}

// Encoding.

pub(crate) struct Writer(pub(crate) Vec<u8>);

impl Writer {
    pub(crate) fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    pub(crate) fn u32(&mut self, v: usize) {
        // Lengths and offsets come from parsed text, far below 4 GiB.
        self.0
            .extend_from_slice(&u32::try_from(v).unwrap_or(u32::MAX).to_le_bytes());
    }
    pub(crate) fn i64(&mut self, v: i64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn f64(&mut self, v: f64) {
        self.0.extend_from_slice(&v.to_bits().to_le_bytes());
    }
    pub(crate) fn str(&mut self, s: &str) {
        self.u32(s.len());
        self.0.extend_from_slice(s.as_bytes());
    }
    fn value(&mut self, v: &Value) {
        match &v.kind {
            ValueKind::Bool(b) => {
                self.u8(0);
                self.u8(u8::from(*b));
            }
            ValueKind::Int(i) => {
                self.u8(1);
                self.i64(*i);
            }
            ValueKind::Float(f) => {
                self.u8(2);
                self.f64(*f);
            }
            ValueKind::String(s) => {
                self.u8(3);
                self.str(s);
            }
            ValueKind::Datetime(s) => {
                self.u8(4);
                self.str(s);
            }
            ValueKind::Array(items) => {
                self.u8(5);
                self.u32(items.len());
                for i in items {
                    self.value(i);
                }
            }
            ValueKind::Table(entries) => {
                self.u8(6);
                self.u32(entries.len());
                for (k, _, v) in entries {
                    self.str(k);
                    self.value(v);
                }
            }
        }
    }
    fn ty(&mut self, t: &Type) {
        match t {
            Type::Bool => self.u8(0),
            Type::Int => self.u8(1),
            Type::Float => self.u8(2),
            Type::Entry(k) => {
                self.u8(3);
                self.str(k);
            }
            Type::SubEntry(k) => {
                self.u8(4);
                self.str(k);
            }
            Type::Entity => self.u8(5),
            Type::Asset => self.u8(6),
            Type::Amount => self.u8(9),
            Type::Template(kinds) => {
                self.u8(8);
                self.u32(kinds.len());
                for k in kinds {
                    self.str(k);
                }
            }
            Type::Collection(t) => {
                self.u8(7);
                self.ty(t);
            }
        }
    }
    fn two(&mut self, tag: u8, a: &Compiled, b: &Compiled) {
        self.u8(tag);
        self.compiled(a);
        self.compiled(b);
    }
    fn compiled(&mut self, c: &Compiled) {
        match c {
            Compiled::Bool(b) => {
                self.u8(0);
                self.u8(u8::from(*b));
            }
            Compiled::Int(i) => {
                self.u8(1);
                self.i64(*i);
            }
            Compiled::Float(f) => {
                self.u8(2);
                self.f64(*f);
            }
            Compiled::Asset(s) => {
                self.u8(3);
                self.str(s);
            }
            Compiled::Entry { kind, id } => {
                self.u8(4);
                self.str(kind);
                self.str(id);
            }
            Compiled::SubEntry { kind, entry, sub } => {
                self.u8(5);
                self.str(kind);
                self.str(entry);
                self.str(sub);
            }
            Compiled::Var(s) => {
                self.u8(6);
                self.str(s);
            }
            Compiled::KindName(s) => {
                self.u8(7);
                self.str(s);
            }
            Compiled::Named(s) => {
                self.u8(8);
                self.str(s);
            }
            Compiled::Bound(slot) => {
                self.u8(9);
                self.u32(*slot);
            }
            Compiled::Entity(name) => {
                self.u8(20);
                match name {
                    EntityName::Player => self.u8(0),
                    EntityName::Unique { kind, id } => {
                        self.u8(1);
                        self.str(kind);
                        self.str(id);
                    }
                    EntityName::Placed { place, name } => {
                        self.u8(2);
                        self.str(place);
                        self.str(name);
                    }
                }
            }
            Compiled::ToFloat(c) => {
                self.u8(10);
                self.compiled(c);
            }
            Compiled::Call { query, args } => {
                self.u8(11);
                self.u32(*query);
                self.list(args);
            }
            Compiled::Not(c) => {
                self.u8(12);
                self.compiled(c);
            }
            Compiled::Neg(c) => {
                self.u8(13);
                self.compiled(c);
            }
            Compiled::And(a, b) => self.two(14, a, b),
            Compiled::Or(a, b) => self.two(15, a, b),
            Compiled::Add(a, b) => self.two(16, a, b),
            Compiled::Sub(a, b) => self.two(17, a, b),
            Compiled::Compare(op, a, b) => {
                self.u8(18);
                self.u8(match op {
                    CompareOp::Eq => 0,
                    CompareOp::Ne => 1,
                    CompareOp::Lt => 2,
                    CompareOp::Le => 3,
                    CompareOp::Gt => 4,
                    CompareOp::Ge => 5,
                });
                self.compiled(a);
                self.compiled(b);
            }
            Compiled::Quant {
                quantifier,
                collection,
                body,
            } => {
                self.u8(19);
                self.u8(match quantifier {
                    Quantifier::Any => 0,
                    Quantifier::All => 1,
                    Quantifier::Count => 2,
                });
                self.compiled(collection);
                self.compiled(body);
            }
        }
    }
    fn list(&mut self, items: &[Compiled]) {
        self.u32(items.len());
        for i in items {
            self.compiled(i);
        }
    }
    fn named(&mut self, list: &[(String, usize)]) {
        self.u32(list.len());
        for (name, at) in list {
            self.str(name);
            self.u32(*at);
        }
    }
}

/// Encodes a validated entry. The file it came from is not part of the bytes.
pub fn encode(checked: &Checked) -> Vec<u8> {
    let mut w = Writer(Vec::new());
    let e = &checked.entry;
    w.u8(FORMAT);
    w.str(&e.kind);
    w.str(&e.id);
    w.value(&e.fields);
    w.u32(e.sub_entries.len());
    for s in &e.sub_entries {
        w.str(&s.field);
        w.str(&s.id);
    }
    w.u32(checked.vars.len());
    for v in &checked.vars {
        w.str(&v.full_name);
        w.ty(&v.ty);
        w.value(&v.default);
    }
    w.u32(checked.conditions.len());
    for (path, c) in &checked.conditions {
        w.str(path);
        w.compiled(&c.tree);
        w.named(&c.named);
        w.u8(u8::from(c.has_quantifier));
        w.named(&c.named_in_quantifier);
    }
    w.u32(checked.effects.len());
    for (path, list) in &checked.effects {
        w.str(path);
        w.u32(list.len());
        for effect in list {
            match effect {
                CompiledEffect::Call { effect, args } => {
                    w.u8(0);
                    w.u32(*effect);
                    w.list(args);
                }
                CompiledEffect::Assign { var, value } => {
                    w.u8(1);
                    w.str(var);
                    w.compiled(value);
                }
            }
        }
    }
    w.0
}

// Decoding.

pub(crate) struct Reader<'a> {
    pub(crate) bytes: &'a [u8],
    pub(crate) depth: usize,
}

pub(crate) type Decode<T> = Result<T, String>;

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Decode<&[u8]> {
        if self.bytes.len() < n {
            return Err("the data ends early".to_owned());
        }
        let (head, rest) = self.bytes.split_at(n);
        self.bytes = rest;
        Ok(head)
    }
    pub(crate) fn u8(&mut self) -> Decode<u8> {
        Ok(self.take(1)?[0])
    }
    pub(crate) fn u32(&mut self) -> Decode<usize> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    }
    pub(crate) fn i64(&mut self) -> Decode<i64> {
        let b = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(i64::from_le_bytes(a))
    }
    fn f64(&mut self) -> Decode<f64> {
        Ok(f64::from_bits(self.i64()? as u64))
    }
    pub(crate) fn str(&mut self) -> Decode<String> {
        let n = self.u32()?;
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| "a string isn't UTF-8".to_owned())
    }
    /// A count of items each at least one byte long, checked against what is left.
    pub(crate) fn count(&mut self) -> Decode<usize> {
        let n = self.u32()?;
        if n > self.bytes.len() {
            return Err("a count exceeds the data".to_owned());
        }
        Ok(n)
    }
    fn deeper(&mut self) -> Decode<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err("the data nests too deeply".to_owned());
        }
        Ok(())
    }
    fn value(&mut self) -> Decode<Value> {
        self.deeper()?;
        let kind = match self.u8()? {
            0 => ValueKind::Bool(self.u8()? != 0),
            1 => ValueKind::Int(self.i64()?),
            2 => ValueKind::Float(self.f64()?),
            3 => ValueKind::String(self.str()?),
            4 => ValueKind::Datetime(self.str()?),
            5 => {
                let n = self.count()?;
                ValueKind::Array((0..n).map(|_| self.value()).collect::<Decode<_>>()?)
            }
            6 => {
                let n = self.count()?;
                let mut entries = Vec::with_capacity(n);
                for _ in 0..n {
                    let key = self.str()?;
                    entries.push((key, 0..0, self.value()?));
                }
                ValueKind::Table(entries)
            }
            t => return Err(format!("unknown value tag {t}")),
        };
        self.depth -= 1;
        Ok(Value { kind, span: 0..0 })
    }
    fn ty(&mut self) -> Decode<Type> {
        self.deeper()?;
        let t = match self.u8()? {
            0 => Type::Bool,
            1 => Type::Int,
            2 => Type::Float,
            3 => Type::Entry(self.str()?),
            4 => Type::SubEntry(self.str()?),
            5 => Type::Entity,
            6 => Type::Asset,
            7 => Type::Collection(Box::new(self.ty()?)),
            8 => {
                let n = self.count()?;
                Type::Template((0..n).map(|_| self.str()).collect::<Decode<Vec<_>>>()?)
            }
            9 => Type::Amount,
            t => return Err(format!("unknown type tag {t}")),
        };
        self.depth -= 1;
        Ok(t)
    }
    fn boxed(&mut self) -> Decode<Box<Compiled>> {
        Ok(Box::new(self.compiled()?))
    }
    fn compiled(&mut self) -> Decode<Compiled> {
        self.deeper()?;
        let c = match self.u8()? {
            0 => Compiled::Bool(self.u8()? != 0),
            1 => Compiled::Int(self.i64()?),
            2 => Compiled::Float(self.f64()?),
            3 => Compiled::Asset(self.str()?),
            4 => Compiled::Entry {
                kind: self.str()?,
                id: self.str()?,
            },
            5 => Compiled::SubEntry {
                kind: self.str()?,
                entry: self.str()?,
                sub: self.str()?,
            },
            6 => Compiled::Var(self.str()?),
            7 => Compiled::KindName(self.str()?),
            8 => Compiled::Named(self.str()?),
            9 => Compiled::Bound(self.u32()?),
            10 => Compiled::ToFloat(self.boxed()?),
            11 => Compiled::Call {
                query: self.u32()?,
                args: self.list()?,
            },
            12 => Compiled::Not(self.boxed()?),
            13 => Compiled::Neg(self.boxed()?),
            14 => Compiled::And(self.boxed()?, self.boxed()?),
            15 => Compiled::Or(self.boxed()?, self.boxed()?),
            16 => Compiled::Add(self.boxed()?, self.boxed()?),
            17 => Compiled::Sub(self.boxed()?, self.boxed()?),
            18 => {
                let op = match self.u8()? {
                    0 => CompareOp::Eq,
                    1 => CompareOp::Ne,
                    2 => CompareOp::Lt,
                    3 => CompareOp::Le,
                    4 => CompareOp::Gt,
                    5 => CompareOp::Ge,
                    t => return Err(format!("unknown comparison {t}")),
                };
                Compiled::Compare(op, self.boxed()?, self.boxed()?)
            }
            19 => {
                let quantifier = match self.u8()? {
                    0 => Quantifier::Any,
                    1 => Quantifier::All,
                    2 => Quantifier::Count,
                    t => return Err(format!("unknown quantifier {t}")),
                };
                Compiled::Quant {
                    quantifier,
                    collection: self.boxed()?,
                    body: self.boxed()?,
                }
            }
            20 => Compiled::Entity(match self.u8()? {
                0 => EntityName::Player,
                1 => EntityName::Unique {
                    kind: self.str()?,
                    id: self.str()?,
                },
                2 => EntityName::Placed {
                    place: self.str()?,
                    name: self.str()?,
                },
                t => return Err(format!("unknown entity name tag {t}")),
            }),
            t => return Err(format!("unknown logic tag {t}")),
        };
        self.depth -= 1;
        Ok(c)
    }
    fn list(&mut self) -> Decode<Vec<Compiled>> {
        let n = self.count()?;
        (0..n).map(|_| self.compiled()).collect()
    }
    fn named(&mut self) -> Decode<Vec<(String, usize)>> {
        let n = self.count()?;
        (0..n).map(|_| Ok((self.str()?, self.u32()?))).collect()
    }
}

/// Decodes a cooked entry. Its location becomes `file`, which names where it was read from,
/// and a key path.
pub fn decode(bytes: &[u8], file: &str) -> Result<Checked, String> {
    let mut r = Reader { bytes, depth: 0 };
    let format = r.u8()?;
    if format != FORMAT {
        return Err(format!("cooked format {format}, not {FORMAT}"));
    }
    let kind = r.str()?;
    let id = r.str()?;
    let fields = r.value()?;
    let n = r.count()?;
    let mut sub_entries = Vec::with_capacity(n);
    for _ in 0..n {
        let field = r.str()?;
        let sub = r.str()?;
        sub_entries.push(SubEntry {
            position: Position::KeyPath(format!("{kind}.{id}.{field}.{sub}")),
            field,
            id: sub,
        });
    }
    let n = r.count()?;
    let mut vars = Vec::with_capacity(n);
    for _ in 0..n {
        vars.push(Variable {
            full_name: r.str()?,
            ty: r.ty()?,
            default: r.value()?,
        });
    }
    let n = r.count()?;
    let mut conditions = Vec::with_capacity(n);
    for _ in 0..n {
        let path = r.str()?;
        conditions.push((
            path,
            CompiledCondition {
                tree: r.compiled()?,
                named: r.named()?,
                has_quantifier: r.u8()? != 0,
                named_in_quantifier: r.named()?,
            },
        ));
    }
    let n = r.count()?;
    let mut effects = Vec::with_capacity(n);
    for _ in 0..n {
        let path = r.str()?;
        let count = r.count()?;
        let mut list = Vec::with_capacity(count);
        for _ in 0..count {
            list.push(match r.u8()? {
                0 => CompiledEffect::Call {
                    effect: r.u32()?,
                    args: r.list()?,
                },
                1 => CompiledEffect::Assign {
                    var: r.str()?,
                    value: r.compiled()?,
                },
                t => return Err(format!("unknown effect tag {t}")),
            });
        }
        effects.push((path, list));
    }
    if !r.bytes.is_empty() {
        return Err("bytes left after the entry".to_owned());
    }
    let replace = fields.get("replace").and_then(Value::as_bool) == Some(true);
    let patch = fields.get("patch").and_then(Value::as_bool) == Some(true);
    Ok(Checked {
        entry: Entry {
            position: Position::KeyPath(format!("{kind}.{id}")),
            kind,
            id,
            file: file.to_owned(),
            fields,
            replace,
            patch,
            sub_entries,
            merged: None,
        },
        vars,
        conditions,
        effects,
    })
}

/// The package assets of validated content, one per entry.
pub fn cook_entries(validated: &Validated, kinds: &KindRegistry) -> Vec<CookedAsset> {
    validated
        .entries
        .values()
        .filter(|c| !kinds.is_left_out(&c.entry.kind))
        .map(|c| {
            // Fields the cooker leaves out don't reach the package.
            let leave = kinds.uncooked(&c.entry.kind);
            if leave.is_empty() {
                return (c, None);
            }
            let mut stripped = c.clone();
            if let ValueKind::Table(fields) = &mut stripped.entry.fields.kind {
                fields.retain(|(k, _, _)| !leave.contains(&k.as_str()));
            }
            (c, Some(stripped))
        })
        .map(|(c, stripped)| CookedAsset {
            id: entry_key(&c.entry.kind, &c.entry.id),
            name: entry_name(&c.entry.kind, &c.entry.id),
            kind: KindId::of(CONTENT_PACKAGE_KIND),
            parts: vec![encode(stripped.as_ref().unwrap_or(c))],
            dependencies: Vec::new(),
            sub_assets: Vec::new(),
            file_level: false,
        })
        .collect()
}

/// Why a content cook failed.
#[derive(Debug)]
pub enum CookFailure {
    /// The content is invalid; every error is listed.
    Invalid(Vec<ContentError>),
    /// The game's own translation files hold invalid translations; every error is listed
    /// (ENG-LOC, Failures).
    Translations(Vec<LocProblem>),
    /// A file couldn't be read or the package written.
    Io(String),
}

impl fmt::Display for CookFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(errors) => {
                writeln!(f, "the cook failed with {} errors:", errors.len())?;
                for e in errors {
                    writeln!(f, "{e}")?;
                }
                Ok(())
            }
            Self::Translations(errors) => {
                writeln!(
                    f,
                    "the cook failed with {} translation errors:",
                    errors.len()
                )?;
                for e in errors {
                    writeln!(f, "{e}")?;
                }
                Ok(())
            }
            Self::Io(message) => write!(f, "the cook failed: {message}"),
        }
    }
}

/// The data content files under a root, as (name relative to the root, text), sorted.
pub fn read_root(root: &Path) -> Result<Vec<(String, String)>, String> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries =
            std::fs::read_dir(&dir).map_err(|e| format!("can't read {}: {e}", dir.display()))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .is_some_and(|e| crate::parse::SOURCE_EXTENSIONS.iter().any(|x| e == *x))
            {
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

/// Cook mode for data content: validates every file of the root and writes one package, or,
/// with any invalid content, reports every error and writes nothing (ENG-DATA-008).
pub fn cook_content_mode(
    root: &Path,
    kinds: &KindRegistry,
    logic: &LogicRegistry,
    package: &Path,
) -> Result<usize, CookFailure> {
    let files = read_root(root).map_err(CookFailure::Io)?;
    let validated = validate(&files, kinds, logic);
    // Cook mode rejects what a development build only warns about.
    if !validated.errors.is_empty() || !validated.warnings.is_empty() {
        let mut errors = validated.errors;
        errors.extend(validated.warnings);
        return Err(CookFailure::Invalid(errors));
    }
    let lang_files = read_lang_files(root).map_err(CookFailure::Io)?;
    let globals = logic.message_globals();
    let translations: Vec<LocProblem> =
        check_translations(&validated, kinds, &lang_files, &globals)
            .into_iter()
            .filter(|p| p.error)
            .collect();
    if !translations.is_empty() {
        return Err(CookFailure::Translations(translations));
    }
    let assets = cook_entries(&validated, kinds);
    write_package(package, &assets)
        .map_err(|e| CookFailure::Io(format!("can't write {}: {e}", package.display())))?;
    Ok(assets.len())
}

/// Checks the game root's translation files, given as (logical path, text) pairs, against
/// its validated content, the way a language's table is built from them: each file for
/// each language the root declares. Every problem is returned (ENG-LOC, Failures).
pub fn check_translations(
    validated: &Validated,
    kinds: &KindRegistry,
    lang_files: &[(String, String)],
    globals: &[&str],
) -> Vec<LocProblem> {
    let mut defaults = DefaultMessages::new();
    for checked in validated.entries.values() {
        for t in entry_texts(&checked.entry, kinds) {
            // Validation checked the syntax of every accepted entry's text.
            let _ = defaults.insert(GAME_ROOT, &t.key, &t.text);
        }
    }
    let declared: Vec<&str> = validated
        .entries
        .values()
        .filter(|c| c.entry.kind == LANGUAGE_KIND)
        .filter_map(|c| c.entry.fields.get("tag").and_then(Value::as_str))
        .collect();
    // Templates, `lang/<root name>.pot`, hold no translations.
    let sources: Vec<PoSource<'_>> = lang_files
        .iter()
        .filter(|(path, _)| path.ends_with(".po"))
        .map(|(path, text)| PoSource {
            path,
            text,
            own: true,
        })
        .collect();
    let mut problems = check_po_files(&sources, &declared);
    let mut done: Vec<&str> = Vec::new();
    for tag in declared {
        if done.iter().any(|d| same_tag(d, tag)) {
            continue;
        }
        done.push(tag);
        let (_, found) =
            LanguageTable::build(LanguageRules::new(tag), &sources, &defaults, globals);
        problems.extend(found);
    }
    problems
}

/// A failed read of a cooked entry, naming it (ENG-ASSET-047).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadError {
    /// The entry, as `kind:id`.
    pub entry: String,
    /// The package.
    pub package: PathBuf,
    /// What went wrong.
    pub message: String,
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "can't read the content entry `{}` from {}: {}",
            self.entry,
            self.package.display(),
            self.message
        )
    }
}

/// Reads one entry from a package. A missing or damaged entry is an error for the caller; no
/// placeholder stands in (ENG-ASSET-047).
pub fn read_entry(package: &Package, kind: &str, id: &str) -> Result<Checked, ReadError> {
    let name = entry_name(kind, id);
    let fail = |message: String| ReadError {
        entry: name.clone(),
        package: package.path().to_path_buf(),
        message,
    };
    let entry = package
        .entry(entry_key(kind, id))
        .ok_or_else(|| fail("the package has no such entry".to_owned()))?;
    let bytes = package
        .read_part(entry, 0)
        .map_err(|e| fail(e.to_string()))?;
    let checked = decode(&bytes, &package.path().to_string_lossy()).map_err(fail)?;
    if checked.entry.kind != kind || checked.entry.id != id {
        return Err(fail(format!(
            "the data holds `{}`",
            entry_name(&checked.entry.kind, &checked.entry.id)
        )));
    }
    Ok(checked)
}

/// Reads every content entry of a package, as a release build's mod cooker sees the
/// game's content.
pub fn read_all(package: &Package) -> Result<Vec<Checked>, ReadError> {
    let kind = KindId::of(CONTENT_PACKAGE_KIND);
    let mut out = Vec::new();
    for entry in package.entries().filter(|e| e.kind == kind) {
        let (k, id) = entry.name.split_once(':').unwrap_or((&entry.name, ""));
        out.push(read_entry(package, k, id)?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
