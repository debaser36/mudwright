//! The cooker and the cook cache (ENG-ASSET, Cooking; Running from sources). Its three
//! callers, cook mode, on-demand cooking, and mod cooking, all cook through [`Cooker`].

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use twox_hash::XxHash3_64;

use crate::identity::{
    AssetId, AssetRef, CookedFile, LogicalPath, check_references, check_sources, normalize_name,
    sub_asset_names,
};
use crate::kinds::{AssetKind, CookInput, CookedPart, KindRegistry, Setting};
use crate::package::{CookedAsset, FORMAT_VERSION, Package, write_package};
use crate::rules::{RULES_FILE, RuleSet, parse_rules};
use crate::source::SourceRoot;

/// The cooked result of one source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CookResult {
    /// The source file, relative to the content root.
    pub file: PathBuf,
    /// Its logical path.
    pub path: LogicalPath,
    /// The cooked assets: the file-level one first, then its sub-assets.
    pub assets: Vec<CookedAsset>,
    /// The references of each asset, by asset name, for the reference check.
    pub references: Vec<(String, AssetRef)>,
    /// Other files the cook read.
    pub other_files: Vec<PathBuf>,
    /// The cook's warnings, each naming the file; kept in the cache with the result.
    pub warnings: Vec<String>,
}

/// What a run of the cooker did.
#[derive(Debug, Default)]
pub struct CookReport {
    /// Every file's result, by logical path.
    pub results: BTreeMap<LogicalPath, CookResult>,
    /// How many files were cooked, not taken from the cache.
    pub cooked: usize,
    /// Invalid content, each naming its files.
    pub errors: Vec<String>,
    /// Warnings, such as a rule that matches no file.
    pub warnings: Vec<String>,
    /// Whether the run was stopped before every file was cooked; the files it cooked are in
    /// the cook cache, so the next run continues from them.
    pub stopped: bool,
}

/// How many versions of a file's cooked result its cache index points to.
const INDEX_VERSIONS: usize = 4;

/// The versions in a file's cache index, newest first: each starts with its `key` line.
fn versions(index: &str) -> impl Iterator<Item = &str> {
    let mut starts: Vec<usize> = index
        .match_indices("key ")
        .map(|(i, _)| i)
        .filter(|&i| i == 0 || index.as_bytes()[i - 1] == b'\n')
        .collect();
    starts.push(index.len());
    (0..starts.len() - 1).map(move |i| &index[starts[i]..starts[i + 1]])
}

/// Cooks a content root's sources.
pub struct Cooker<'a> {
    kinds: &'a KindRegistry,
    source: SourceRoot,
    cache: Option<PathBuf>,
    /// The root's own directory of cache indexes, so roots that provide one logical path from
    /// different sources, such as two mods, don't cook it again for each other.
    namespace: Option<String>,
    format_version: u32,
}

fn shown(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

impl<'a> Cooker<'a> {
    /// A cooker of a content root, without a cache, as cook mode runs.
    pub fn new(kinds: &'a KindRegistry, root: &Path) -> Self {
        Self::of(kinds, SourceRoot::folder(root))
    }

    /// A cooker of a content root in either form, folder or archive (ENG-MOD-001).
    pub fn of(kinds: &'a KindRegistry, source: SourceRoot) -> Self {
        Self {
            kinds,
            source,
            cache: None,
            namespace: None,
            format_version: FORMAT_VERSION,
        }
    }

    /// The same cooker keeping its cache indexes apart from other roots', under a name that
    /// is a safe file name, such as a mod ID. Cooked results stay shared by their inputs.
    pub fn with_namespace(mut self, name: &str) -> Self {
        self.namespace = Some(name.to_owned());
        self
    }

    /// The same cooker with a cook cache, as on-demand and mod cooking run.
    pub fn with_cache(mut self, cache: &Path) -> Self {
        self.cache = Some(cache.to_path_buf());
        self
    }

    /// Test hook: another package and block format version, which changes every key.
    pub fn with_format_version(mut self, version: u32) -> Self {
        self.format_version = version;
        self
    }

    /// Cook mode: cooks every asset of the root from its sources, never reading a cook
    /// cache (ENG-ASSET-057), and writes them into one package.
    pub fn cook_mode(
        kinds: &'a KindRegistry,
        root: &Path,
        package: &Path,
    ) -> std::io::Result<CookReport> {
        let report = Self::new(kinds, root).cook_all();
        let assets: Vec<CookedAsset> = report
            .results
            .values()
            .flat_map(|r| r.assets.iter().cloned())
            .collect();
        write_package(package, &assets)?;
        Ok(report)
    }

    /// Cooks every asset of the root, through the cache if it has one, and writes them into
    /// one package with an atomic replace, so the package is whole or the earlier one stays
    /// (ENG-MOD, Cooking mods). Failed assets are left out, for their kind's placeholder.
    pub fn cook_into(&self, package: &Path) -> std::io::Result<CookReport> {
        self.cook_into_with(package, &mut |_, _| {}, &|| false)
    }

    /// [`Self::cook_into`], calling `progress` with the files cooked and the files to cook,
    /// first with none cooked and then after each file (ENG-MOD-020). `stop` is asked before
    /// each file is listed and before each is cooked, and never takes a yes back: once it says so, the cook stops, a file being cooked finishes, and no
    /// package is written (ENG-MOD-021, ENG-LOOP-052).
    pub fn cook_into_with(
        &self,
        package: &Path,
        progress: &mut dyn FnMut(usize, usize),
        stop: &dyn Fn() -> bool,
    ) -> std::io::Result<CookReport> {
        let report = self.cook_all_with(progress, stop);
        if report.stopped {
            return Ok(report);
        }
        let assets: Vec<CookedAsset> = report
            .results
            .values()
            .flat_map(|r| r.assets.iter().cloned())
            .collect();
        let mut temp = package.as_os_str().to_owned();
        temp.push(".partial");
        let temp = PathBuf::from(temp);
        write_package(&temp, &assets)?;
        std::fs::rename(&temp, package)?;
        Ok(report)
    }

    /// The source files and rules files under the root, relative to it, sorted; cut short once
    /// `stop` says so.
    fn scan(&self, stop: &dyn Fn() -> bool) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let (mut sources, mut rules) = (Vec::new(), Vec::new());
        for rel in self.source.files_until(stop) {
            if rel.file_name().is_some_and(|n| n == RULES_FILE) {
                rules.push(rel);
            } else if rel
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| self.kinds.for_extension(e).is_some())
            {
                sources.push(rel);
            }
        }
        (sources, rules)
    }

    /// Cooks every source file: from the cache where its inputs are unchanged, otherwise
    /// afresh. The identity, reference, and cycle checks run on every result, cached or
    /// not (ENG-ASSET-041).
    pub fn cook_all(&self) -> CookReport {
        self.cook_all_with(&mut |_, _| {}, &|| false)
    }

    /// [`Self::cook_all`], calling `progress` and asking `stop` as [`Self::cook_into_with`]
    /// does. A stopped run skips the checks across files.
    pub fn cook_all_with(
        &self,
        progress: &mut dyn FnMut(usize, usize),
        stop: &dyn Fn() -> bool,
    ) -> CookReport {
        let mut report = CookReport::default();
        let (sources, rule_files) = self.scan(stop);
        if stop() {
            report.stopped = true;
            return report;
        }
        let mut rules = RuleSet::new();
        for file in &rule_files {
            let text = self
                .read(file)
                .and_then(|b| String::from_utf8(b).ok())
                .unwrap_or_default();
            match parse_rules(&shown(file), &text, self.kinds) {
                Ok(r) => rules.insert(file.parent().unwrap_or(Path::new("")), r),
                Err(errors) => report.errors.extend(errors.iter().map(ToString::to_string)),
            }
        }
        let refs: Vec<&Path> = sources.iter().map(PathBuf::as_path).collect();
        for (dir, rule) in rules.unused(&refs) {
            report.warnings.push(format!(
                "{}:{}: the rule for `{}` matches no file",
                shown(&dir.join(RULES_FILE)),
                rule.line,
                rule.files
            ));
        }
        let (paths, errors) = check_sources(&refs, LogicalPath::id);
        report.errors.extend(errors.iter().map(ToString::to_string));
        progress(0, paths.len());
        for (done, (path, file)) in paths.iter().enumerate() {
            if stop() {
                report.stopped = true;
                return report;
            }
            let file = PathBuf::from(file);
            let cooked = self.cook_file(&file, path, &rules);
            progress(done + 1, paths.len());
            match cooked {
                Ok((result, fresh)) => {
                    report.cooked += usize::from(fresh);
                    report.warnings.extend(result.warnings.iter().cloned());
                    report.results.insert(path.clone(), result);
                }
                Err(e) => report.errors.push(e),
            }
        }
        report.errors.extend(check_all(&report.results));
        report
    }

    /// Cooks one source file, as on-demand cooking does: the rules files above it apply,
    /// and the cache is used where its inputs are unchanged. Returns whether it cooked.
    pub fn cook_one(&self, file: &Path) -> Result<(CookResult, bool), String> {
        let path = LogicalPath::of_source(file).map_err(|e| format!("{}: {e}", shown(file)))?;
        let mut rules = RuleSet::new();
        let mut dirs: Vec<&Path> = file.ancestors().skip(1).collect();
        dirs.reverse();
        for dir in dirs {
            let rules_file = dir.join(RULES_FILE);
            if let Some(text) = self
                .read(&rules_file)
                .and_then(|b| String::from_utf8(b).ok())
            {
                let parsed =
                    parse_rules(&shown(&rules_file), &text, self.kinds).map_err(|errors| {
                        errors
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join("; ")
                    })?;
                rules.insert(dir, parsed);
            }
        }
        self.cook_file(file, &path, &rules)
    }

    fn kind_of(&self, file: &Path) -> Option<&AssetKind> {
        self.kinds.for_extension(file.extension()?.to_str()?)
    }

    fn read(&self, file: &Path) -> Option<Vec<u8>> {
        self.source.read(file).ok()
    }

    /// The kinds that add a sub-asset to this file.
    fn adding(&self, file: &Path) -> Vec<&AssetKind> {
        let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("");
        self.kinds.adding_to(ext).collect()
    }

    /// The cache key of a file's inputs (ENG-ASSET-040): its kind's and the adding kinds'
    /// cook versions among them, and its logical path, which names the cooked assets.
    fn key(
        &self,
        kind: &AssetKind,
        file: &Path,
        bytes: &[u8],
        settings: &BTreeMap<String, Setting>,
        other_files: &[PathBuf],
    ) -> u64 {
        let mut input = Vec::new();
        input.extend_from_slice(&self.format_version.to_le_bytes());
        input.extend_from_slice(shown(file).as_bytes());
        input.push(0);
        for k in std::iter::once(kind).chain(self.adding(file)) {
            input.extend_from_slice(k.name.as_bytes());
            input.push(0);
            input.extend_from_slice(&k.cook_version.to_le_bytes());
        }
        for (k, v) in settings {
            input.extend_from_slice(format!("{k}={v};").as_bytes());
        }
        input.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        input.extend_from_slice(bytes);
        for other in other_files {
            input.extend_from_slice(shown(other).as_bytes());
            input.push(0);
            let other_bytes = self.read(other).unwrap_or_default();
            input.extend_from_slice(&(other_bytes.len() as u64).to_le_bytes());
            input.extend_from_slice(&other_bytes);
        }
        XxHash3_64::oneshot(&input)
    }

    /// Cooks one file, or takes its result from the cache; returns whether it cooked.
    fn cook_file(
        &self,
        file: &Path,
        path: &LogicalPath,
        rules: &RuleSet,
    ) -> Result<(CookResult, bool), String> {
        let kind = self
            .kind_of(file)
            .ok_or_else(|| format!("{}: no asset kind cooks this file", shown(file)))?;
        let bytes = self
            .source
            .read(file)
            .map_err(|e| format!("{}: {e}", shown(file)))?;
        // The adding kinds' settings join the file's, which keeps its own where both name one.
        let adding = self.adding(file);
        let mut defaults = kind.settings.clone();
        for k in &adding {
            for (name, value) in &k.settings {
                defaults
                    .entry(name.clone())
                    .or_insert_with(|| value.clone());
            }
        }
        let settings = rules.resolve(file, &defaults);
        if let Some(cache) = &self.cache
            && let Some(result) = self.cached(cache, kind, file, path, &bytes, &settings)
        {
            return Ok((result, false));
        }
        let reader = |p: &Path| self.read(p);
        let input = CookInput {
            bytes: &bytes,
            file,
            settings: &settings,
        };
        let mut output =
            (kind.cook)(&input, &reader).map_err(|e| format!("{}: {e}", shown(file)))?;
        for k in adding {
            let added = (k.cook)(&input, &reader).map_err(|e| format!("{}: {e}", shown(file)))?;
            let fixed = k.adds_to.as_ref().and_then(|a| a.sub_asset.as_ref());
            match (fixed, added.assets.as_slice()) {
                (Some(name), [part]) => output.assets.push(CookedPart {
                    sub_asset: Some(name.clone()),
                    kind: Some(k.name.clone()),
                    ..part.clone()
                }),
                (Some(_), parts) => {
                    return Err(format!(
                        "{}: the `{}` kind's cook gave {} assets in place of one",
                        shown(file),
                        k.name,
                        parts.len()
                    ));
                }
                // A kind that names its sub-assets gives no file-level asset.
                (None, parts) => {
                    for part in parts {
                        if part.sub_asset.is_none() {
                            return Err(format!(
                                "{}: the `{}` kind's cook gave an asset without a sub-asset name",
                                shown(file),
                                k.name
                            ));
                        }
                        output.assets.push(CookedPart {
                            kind: Some(k.name.clone()),
                            ..part.clone()
                        });
                    }
                }
            }
            for other in added.other_files {
                if !output.other_files.contains(&other) {
                    output.other_files.push(other);
                }
            }
            output.warnings.extend(added.warnings);
        }
        let raw_names: Vec<&str> = output
            .assets
            .iter()
            .filter_map(|a| a.sub_asset.as_deref())
            .collect();
        let names = sub_asset_names(&shown(file), &raw_names).map_err(|e| e.to_string())?;
        let sub_ids: Vec<AssetId> = names
            .iter()
            .map(|n| AssetId::of(&format!("{path}#{n}")))
            .collect();
        let mut assets = Vec::new();
        let mut references = Vec::new();
        for part in &output.assets {
            let name = match &part.sub_asset {
                None => path.to_string(),
                Some(n) => format!("{path}#{}", normalize_name(n)),
            };
            for r in &part.references {
                references.push((name.clone(), r.clone()));
            }
            let part_kind = match &part.kind {
                None => kind.id(),
                Some(k) => self
                    .kinds
                    .by_name(k)
                    .ok_or_else(|| format!("{}: no asset kind is named `{k}`", shown(file)))?
                    .id(),
            };
            assets.push(CookedAsset {
                id: AssetId::of(&name),
                name,
                kind: part_kind,
                parts: part.parts.clone(),
                dependencies: part.references.iter().map(AssetRef::id).collect(),
                sub_assets: if part.sub_asset.is_none() {
                    sub_ids.clone()
                } else {
                    Vec::new()
                },
                file_level: part.sub_asset.is_none(),
            });
        }
        let result = CookResult {
            file: file.to_path_buf(),
            path: path.clone(),
            assets,
            references,
            other_files: output.other_files,
            warnings: output
                .warnings
                .iter()
                .map(|w| format!("{}: {w}", shown(file)))
                .collect(),
        };
        if let Some(cache) = &self.cache {
            self.store(cache, kind, &bytes, &settings, &result);
        }
        Ok((result, true))
    }

    fn index_path(&self, cache: &Path, path: &LogicalPath) -> PathBuf {
        let dir = cache.join("cook");
        let dir = match &self.namespace {
            Some(name) => dir.join(name),
            None => dir,
        };
        dir.join(format!("{}.idx", path.id()))
    }

    fn store(
        &self,
        cache: &Path,
        kind: &AssetKind,
        bytes: &[u8],
        settings: &BTreeMap<String, Setting>,
        result: &CookResult,
    ) {
        let key = self.key(kind, &result.file, bytes, settings, &result.other_files);
        let dir = cache.join("cook");
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        let mut index = format!("key {key:016x}\nfile {}\n", shown(&result.file));
        for other in &result.other_files {
            index.push_str(&format!("other {}\n", shown(other)));
        }
        for (name, r) in &result.references {
            index.push_str(&format!("ref {name} {r}\n"));
        }
        for warning in &result.warnings {
            // One line each: a line break inside a warning becomes a space.
            index.push_str(&format!("warning {}\n", warning.replace(['\n', '\r'], " ")));
        }
        // The result first, then the index that points to it, so a crash between the two
        // leaves only an unused result.
        if write_package(&dir.join(format!("{key:016x}.pak")), &result.assets).is_ok() {
            let index_path = self.index_path(cache, &result.path);
            if let Some(parent) = index_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            // The newest version first, then earlier ones, so a file changed back finds its
            // earlier result (ENG-MOD, Cooking mods).
            let earlier = std::fs::read_to_string(&index_path).unwrap_or_default();
            let own = format!("key {key:016x}");
            for version in versions(&earlier)
                .filter(|v| v.lines().next() != Some(own.as_str()))
                .take(INDEX_VERSIONS - 1)
            {
                index.push_str(version);
            }
            let _ = std::fs::write(index_path, index);
        }
    }

    fn cached(
        &self,
        cache: &Path,
        kind: &AssetKind,
        file: &Path,
        path: &LogicalPath,
        bytes: &[u8],
        settings: &BTreeMap<String, Setting>,
    ) -> Option<CookResult> {
        let index = std::fs::read_to_string(self.index_path(cache, path)).ok()?;
        versions(&index)
            .find_map(|v| self.cached_version(cache, kind, file, path, bytes, settings, v))
    }

    /// The result one version of a file's index points to, if its key matches the inputs.
    #[allow(clippy::too_many_arguments)]
    fn cached_version(
        &self,
        cache: &Path,
        kind: &AssetKind,
        file: &Path,
        path: &LogicalPath,
        bytes: &[u8],
        settings: &BTreeMap<String, Setting>,
        index: &str,
    ) -> Option<CookResult> {
        let mut stored_key = None;
        let mut other_files = Vec::new();
        let mut references = Vec::new();
        let mut warnings = Vec::new();
        for line in index.lines() {
            let (tag, rest) = line.split_once(' ')?;
            match tag {
                "key" => stored_key = u64::from_str_radix(rest, 16).ok(),
                "other" => other_files.push(PathBuf::from(rest)),
                "warning" => warnings.push(rest.to_owned()),
                "ref" => {
                    let (name, r) = rest.split_once(' ')?;
                    references.push((name.to_owned(), AssetRef::parse(r).ok()?));
                }
                _ => {}
            }
        }
        let key = self.key(kind, file, bytes, settings, &other_files);
        if stored_key != Some(key) {
            return None;
        }
        let package = Package::open(&cache.join("cook").join(format!("{key:016x}.pak"))).ok()?;
        let mut assets = Vec::new();
        for e in package.entries() {
            let mut parts = Vec::new();
            for i in 0..e.parts.len() {
                parts.push(package.read_part(e, i).ok()?);
            }
            assets.push(CookedAsset {
                id: e.id,
                name: e.name.clone(),
                kind: e.kind,
                parts,
                dependencies: e.dependencies.clone(),
                sub_assets: e.sub_assets.clone(),
                file_level: e.file_level,
            });
        }
        // The file-level asset first, as a fresh cook gives them.
        assets.sort_by_key(|a| !a.file_level);
        Some(CookResult {
            file: file.to_path_buf(),
            path: path.clone(),
            assets,
            references,
            other_files,
            warnings,
        })
    }
}

/// The reference and dependency cycle checks over a set of results (ENG-ASSET-005,
/// ENG-ASSET-031, ENG-ASSET-042).
pub fn check_all(results: &BTreeMap<LogicalPath, CookResult>) -> Vec<String> {
    let files: Vec<CookedFile> = results
        .values()
        .map(|r| CookedFile {
            file: shown(&r.file),
            path: r.path.clone(),
            sub_assets: r
                .assets
                .iter()
                .filter_map(|a| a.name.split_once('#').map(|(_, n)| n.to_owned()))
                .collect(),
            references: r.references.iter().map(|(_, r)| r.clone()).collect(),
        })
        .collect();
    let mut errors: Vec<String> = check_references(&files)
        .iter()
        .map(ToString::to_string)
        .collect();
    // Cycles: a depth-first search over the dependency graph by asset ID.
    let graph: BTreeMap<AssetId, (&str, &[AssetId])> = results
        .values()
        .flat_map(|r| r.assets.iter())
        .map(|a| (a.id, (a.name.as_str(), a.dependencies.as_slice())))
        .collect();
    let mut done: BTreeSet<AssetId> = BTreeSet::new();
    for &start in graph.keys() {
        let mut path: Vec<AssetId> = Vec::new();
        visit(start, &graph, &mut path, &mut done, &mut errors);
    }
    errors
}

fn visit(
    id: AssetId,
    graph: &BTreeMap<AssetId, (&str, &[AssetId])>,
    path: &mut Vec<AssetId>,
    done: &mut BTreeSet<AssetId>,
    errors: &mut Vec<String>,
) {
    if done.contains(&id) {
        return;
    }
    if let Some(at) = path.iter().position(|&p| p == id) {
        let names: Vec<&str> = path[at..]
            .iter()
            .filter_map(|p| graph.get(p).map(|(n, _)| *n))
            .collect();
        errors.push(format!("dependency cycle: {}", names.join(" -> ")));
        return;
    }
    let Some((_, deps)) = graph.get(&id) else {
        return;
    };
    path.push(id);
    for &d in *deps {
        visit(d, graph, path, done, errors);
    }
    path.pop();
    done.insert(id);
}

#[cfg(test)]
mod tests;
