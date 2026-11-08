//! Asset identity: logical paths, asset IDs, sub-asset references, and the cooker's checks
//! on them (ENG-ASSET, Asset identity; ADR-0006).

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use mudwright_core::{Classify, Severity};
use twox_hash::XxHash3_64;

/// A 64-bit asset ID: the XXH3 hash of a logical path or a sub-asset reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AssetId(pub u64);

impl AssetId {
    /// The ID of a logical path or reference text.
    pub fn of(text: &str) -> Self {
        Self(XxHash3_64::oneshot(text.as_bytes()))
    }
}

/// A hasher for maps keyed by asset IDs, which are already hashes: it passes them through.
#[derive(Debug, Default, Clone, Copy)]
pub struct IdHasher(u64);

impl std::hash::Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(b);
        }
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = v;
    }
}

/// A map keyed by asset IDs.
pub type IdMap<V> = std::collections::HashMap<AssetId, V, std::hash::BuildHasherDefault<IdHasher>>;

impl fmt::Display for AssetId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:016x}", self.0)
    }
}

/// Why a logical path breaks the naming rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathError {
    /// It is empty, or has an empty segment.
    Empty,
    /// It holds a character other than a lower-case ASCII letter, a digit, `_`, `-`, or `/`.
    Character(char),
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "the logical path is empty or has an empty segment"),
            Self::Character(c) => write!(
                f,
                "the logical path holds `{c}`; only lower-case ASCII letters, digits, `_`, `-`, and `/` are allowed"
            ),
        }
    }
}

/// A logical path: an asset's path under its content root, without the file extension,
/// such as `textures/wood_01`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LogicalPath(String);

impl LogicalPath {
    /// A logical path, checked against the naming rules.
    pub fn new(text: &str) -> Result<Self, PathError> {
        if text.is_empty() || text.split('/').any(str::is_empty) {
            return Err(PathError::Empty);
        }
        if let Some(c) = text.chars().find(|&c| {
            !(c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-' | '/'))
        }) {
            return Err(PathError::Character(c));
        }
        Ok(Self(text.to_owned()))
    }

    /// The logical path of a source file, given relative to its content root: the path
    /// with `/` separators and without the extension.
    pub fn of_source(relative: &Path) -> Result<Self, PathError> {
        let without = relative.with_extension("");
        let parts: Vec<String> = without
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        Self::new(&parts.join("/"))
    }

    /// The path text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The asset ID.
    pub fn id(&self) -> AssetId {
        AssetId::of(&self.0)
    }
}

impl fmt::Display for LogicalPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A reference to an asset: a logical path, or a sub-asset `path#name`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AssetRef {
    path: LogicalPath,
    sub: Option<String>,
}

impl AssetRef {
    /// Parses a reference; a sub-asset name must already be normalized.
    pub fn parse(text: &str) -> Result<Self, PathError> {
        match text.split_once('#') {
            None => Ok(Self {
                path: LogicalPath::new(text)?,
                sub: None,
            }),
            Some((path, name)) => {
                if name.is_empty() {
                    return Err(PathError::Empty);
                }
                if let Some(c) = name.chars().find(|&c| normalize_char(c) != c) {
                    return Err(PathError::Character(c));
                }
                Ok(Self {
                    path: LogicalPath::new(path)?,
                    sub: Some(name.to_owned()),
                })
            }
        }
    }

    /// The file-level asset's logical path.
    pub fn path(&self) -> &LogicalPath {
        &self.path
    }

    /// The sub-asset's name, if this refers to one.
    pub fn sub_asset(&self) -> Option<&str> {
        self.sub.as_deref()
    }

    /// The ID: of the logical path, or of the whole sub-asset reference.
    pub fn id(&self) -> AssetId {
        match &self.sub {
            None => self.path.id(),
            Some(name) => {
                let mut h = XxHash3_64::new();
                std::hash::Hasher::write(&mut h, self.path.0.as_bytes());
                std::hash::Hasher::write(&mut h, b"#");
                std::hash::Hasher::write(&mut h, name.as_bytes());
                AssetId(std::hash::Hasher::finish(&h))
            }
        }
    }
}

impl fmt::Display for AssetRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.sub {
            None => write!(f, "{}", self.path),
            Some(name) => write!(f, "{}#{name}", self.path),
        }
    }
}

fn normalize_char(c: char) -> char {
    let c = c.to_ascii_lowercase();
    if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' {
        c
    } else {
        '_'
    }
}

/// Normalizes a name from a source file into a sub-asset name: letters lower-case, every
/// other character but digits, `_`, and `-` becomes `_`.
pub fn normalize_name(name: &str) -> String {
    name.chars().map(normalize_char).collect()
}

/// Invalid content the cooker reports about identity (ENG-ASSET, Asset identity). Each
/// names the files involved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CookError {
    /// A source file's logical path breaks the naming rules.
    BadPath { file: String, problem: PathError },
    /// Two source files have the same logical path.
    SamePath { path: String, files: [String; 2] },
    /// Two logical paths have the same asset ID.
    SameId { id: AssetId, paths: [String; 2] },
    /// A reference names no asset, or no sub-asset of an existing file.
    Missing { file: String, reference: String },
    /// Two names in one source file normalize to the same sub-asset.
    SameName {
        file: String,
        names: [String; 2],
        normalized: String,
    },
}

impl fmt::Display for CookError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadPath { file, problem } => write!(f, "{file}: {problem}"),
            Self::SamePath { path, files } => write!(
                f,
                "{} and {} have the same logical path `{path}`",
                files[0], files[1]
            ),
            Self::SameId { id, paths } => write!(
                f,
                "`{}` and `{}` have the same asset ID {id}",
                paths[0], paths[1]
            ),
            Self::Missing { file, reference } => {
                write!(f, "{file}: the reference `{reference}` names no asset")
            }
            Self::SameName {
                file,
                names,
                normalized,
            } => write!(
                f,
                "{file}: `{}` and `{}` both become the sub-asset `{normalized}`",
                names[0], names[1]
            ),
        }
    }
}

impl Classify for CookError {
    fn severity(&self) -> Severity {
        Severity::Recoverable
    }
}

fn display(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// The logical paths of a content root's source files, given relative to the root, with
/// the files that hold them. Reports bad paths, two files with one path, and two paths
/// with one ID; `id` computes IDs, so a test can force collisions.
pub fn check_sources(
    files: &[&Path],
    id: impl Fn(&LogicalPath) -> AssetId,
) -> (BTreeMap<LogicalPath, String>, Vec<CookError>) {
    let mut paths: BTreeMap<LogicalPath, String> = BTreeMap::new();
    let mut errors = Vec::new();
    for file in files {
        let shown = display(file);
        match LogicalPath::of_source(file) {
            Err(problem) => errors.push(CookError::BadPath {
                file: shown,
                problem,
            }),
            Ok(path) => {
                if let Some(first) = paths.get(&path) {
                    errors.push(CookError::SamePath {
                        path: path.to_string(),
                        files: [first.clone(), shown],
                    });
                } else {
                    paths.insert(path, shown);
                }
            }
        }
    }
    let mut ids: BTreeMap<AssetId, &LogicalPath> = BTreeMap::new();
    for path in paths.keys() {
        let this = id(path);
        if let Some(first) = ids.get(&this) {
            errors.push(CookError::SameId {
                id: this,
                paths: [first.to_string(), path.to_string()],
            });
        } else {
            ids.insert(this, path);
        }
    }
    (paths, errors)
}

/// The sub-asset names of a source file, normalized; reports two names that normalize to
/// the same one.
pub fn sub_asset_names(file: &str, raw: &[&str]) -> Result<Vec<String>, CookError> {
    let mut seen: BTreeMap<String, &str> = BTreeMap::new();
    let mut out = Vec::new();
    for &name in raw {
        let normalized = normalize_name(name);
        if let Some(first) = seen.get(&normalized) {
            return Err(CookError::SameName {
                file: file.to_owned(),
                names: [(*first).to_owned(), name.to_owned()],
                normalized,
            });
        }
        seen.insert(normalized.clone(), name);
        out.push(normalized);
    }
    Ok(out)
}

/// One cooked file as the reference check sees it: its logical path, its sub-assets, and
/// the references its cooked assets hold, with the file named in errors.
#[derive(Debug, Clone)]
pub struct CookedFile {
    /// The file, as shown in errors.
    pub file: String,
    /// Its logical path.
    pub path: LogicalPath,
    /// Its sub-assets, normalized.
    pub sub_assets: Vec<String>,
    /// The references its cooked assets hold.
    pub references: Vec<AssetRef>,
}

/// Reports references to a logical path with no asset, or to a sub-asset its file doesn't
/// provide (ENG-ASSET-005, ENG-ASSET-031). `files` is the stack after replacements: a mod's
/// file replaces the base file of the same path, with only its own sub-assets.
pub fn check_references(files: &[CookedFile]) -> Vec<CookError> {
    let by_path: BTreeMap<&LogicalPath, &CookedFile> = files.iter().map(|f| (&f.path, f)).collect();
    let mut errors = Vec::new();
    for file in files {
        for r in &file.references {
            let found = by_path
                .get(r.path())
                .is_some_and(|target| match r.sub_asset() {
                    None => true,
                    Some(name) => target.sub_assets.iter().any(|s| s == name),
                });
            if !found {
                errors.push(CookError::Missing {
                    file: file.file.clone(),
                    reference: r.to_string(),
                });
            }
        }
    }
    errors
}

#[cfg(test)]
mod tests;
