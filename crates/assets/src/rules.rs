//! Import rules files: `import-rules.toml` in a directory sets settings for matching files
//! in it and below (ENG-ASSET, Import settings).
//!
//! ```text
//! [[rule]]
//! files = "*_n.png"
//! normal_map = true
//! max_size = 512
//! ```

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::kinds::{KindRegistry, Setting};

/// The rules file name in a directory.
pub const RULES_FILE: &str = "import-rules.toml";

/// One rule: a name pattern and the settings it sets.
#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    /// The file-name pattern, with `*` and `?`.
    pub files: String,
    /// The settings it names, in order.
    pub settings: BTreeMap<String, Setting>,
    /// The rule's line in its file, for reports.
    pub line: usize,
}

/// A problem in a rules file.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleError {
    /// The rules file, relative to the content root.
    pub file: String,
    /// The line, from 1.
    pub line: usize,
    /// What is wrong.
    pub problem: String,
}

impl fmt::Display for RuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}", self.file, self.line, self.problem)
    }
}

/// Whether a file name matches a pattern with `*` and `?`.
pub fn matches(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pattern.chars().collect(), name.chars().collect());
    // Classic wildcard matching with backtracking on the last `*`.
    let (mut pi, mut ni, mut star, mut mark) = (0, 0, None, 0);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// Parses one rules file's text; `file` names it in errors. Unknown settings, those no
/// registered kind has, are invalid content (ENG-ASSET-035).
pub fn parse_rules(
    file: &str,
    text: &str,
    kinds: &KindRegistry,
) -> Result<Vec<Rule>, Vec<RuleError>> {
    let error = |line: usize, problem: String| RuleError {
        file: file.to_owned(),
        line,
        problem,
    };
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| {
        let line = e.span().map_or(1, |s| {
            text[..s.start.min(text.len())].lines().count().max(1)
        });
        vec![error(line, e.message().to_owned())]
    })?;
    // The lines where each `[[rule]]` starts, to locate rules and their keys.
    let starts: Vec<usize> = text
        .lines()
        .enumerate()
        .filter(|(_, l)| l.trim() == "[[rule]]")
        .map(|(i, _)| i + 1)
        .collect();
    let key_line = |rule: usize, key: &str| -> usize {
        let from = starts.get(rule).copied().unwrap_or(1);
        let to = starts.get(rule + 1).copied().unwrap_or(usize::MAX);
        text.lines()
            .enumerate()
            .skip(from)
            .take(to.saturating_sub(from + 1))
            .find(|(_, l)| l.trim_start().starts_with(key) && l.contains('='))
            .map_or(from, |(i, _)| i + 1)
    };
    let mut errors = Vec::new();
    let mut rules = Vec::new();
    for (key, _) in table.iter().filter(|(k, _)| k.as_str() != "rule") {
        errors.push(error(
            1,
            format!("unknown key `{key}`; rules go in [[rule]] tables"),
        ));
    }
    let list = match table.get("rule") {
        None => Vec::new(),
        Some(toml::Value::Array(list)) => list.clone(),
        Some(_) => {
            errors.push(error(
                1,
                "`rule` must be a list of [[rule]] tables".to_owned(),
            ));
            Vec::new()
        }
    };
    for (i, value) in list.into_iter().enumerate() {
        let line = starts.get(i).copied().unwrap_or(1);
        let toml::Value::Table(mut t) = value else {
            errors.push(error(line, "a rule must be a table".to_owned()));
            continue;
        };
        let files = match t.remove("files") {
            Some(toml::Value::String(s)) => s,
            _ => {
                errors.push(error(
                    line,
                    "a rule needs `files`, a file-name pattern".to_owned(),
                ));
                continue;
            }
        };
        for key in t.keys() {
            if !kinds.knows_setting(key) {
                errors.push(error(key_line(i, key), format!("unknown setting `{key}`")));
            }
        }
        rules.push(Rule {
            files,
            settings: t.into_iter().collect(),
            line,
        });
    }
    if errors.is_empty() {
        Ok(rules)
    } else {
        Err(errors)
    }
}

/// The rules files of a content root, by directory relative to the root.
#[derive(Debug, Clone, Default)]
pub struct RuleSet {
    by_dir: BTreeMap<PathBuf, Vec<Rule>>,
}

impl RuleSet {
    /// No rules.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the parsed rules of the rules file in `dir`.
    pub fn insert(&mut self, dir: &Path, rules: Vec<Rule>) {
        self.by_dir.insert(dir.to_path_buf(), rules);
    }

    /// A file's resolved settings: `defaults`, then the matching rules from the root
    /// down, each overriding only the settings it names, a later rule in a file after an
    /// earlier one.
    pub fn resolve(
        &self,
        file: &Path,
        defaults: &BTreeMap<String, Setting>,
    ) -> BTreeMap<String, Setting> {
        let mut settings = defaults.clone();
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut dirs: Vec<&Path> = file.ancestors().skip(1).collect();
        dirs.reverse();
        for dir in dirs {
            for rule in self.by_dir.get(dir).into_iter().flatten() {
                if matches(&rule.files, &name) {
                    for (k, v) in &rule.settings {
                        if settings.contains_key(k) {
                            settings.insert(k.clone(), v.clone());
                        }
                    }
                }
            }
        }
        settings
    }

    /// Rules that match none of `files`, for the warnings.
    pub fn unused<'a>(&'a self, files: &[&Path]) -> Vec<(&'a Path, &'a Rule)> {
        let mut out = Vec::new();
        for (dir, rules) in &self.by_dir {
            for rule in rules {
                let used = files.iter().any(|f| {
                    f.starts_with(dir)
                        && f.file_name()
                            .is_some_and(|n| matches(&rule.files, &n.to_string_lossy()))
                });
                if !used {
                    out.push((dir.as_path(), rule));
                }
            }
        }
        out
    }
}
