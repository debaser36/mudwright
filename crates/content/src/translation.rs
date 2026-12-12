//! Translation tables (ENG-LOC, Translation files, Switching language and fallback, Stale
//! translations, Failures): the default-language messages of every root, one language's
//! table built from the PO files of every active package in load order, and the lookup by
//! root and text key that falls back to the default language.

use std::collections::{HashMap, HashSet};
use std::fmt;

use crate::language::LanguageRules;
use crate::message::{Message, MessageError, MessageFormatter, Values, parse_message};
use crate::po::{PoEntry, parse_po};

/// Whether two BCP 47 tags name the same language: compared without regard to case, with
/// `_` read as `-`.
pub fn same_tag(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes().zip(b.bytes()).all(|(x, y)| {
            let norm = |c: u8| {
                if c == b'_' {
                    b'-'
                } else {
                    c.to_ascii_lowercase()
                }
            };
            norm(x) == norm(y)
        })
}

/// The language tag and root name of a translation file's logical path,
/// `lang/<language tag>/<root name>.po`.
pub fn po_path(path: &str) -> Option<(&str, &str)> {
    let rest = path.strip_prefix("lang/")?;
    let (tag, file) = rest.split_once('/')?;
    let root = file.strip_suffix(".po")?;
    (!tag.is_empty() && !root.is_empty() && !root.contains('/')).then_some((tag, root))
}

/// A PO file of an active package, in load order.
#[derive(Debug, Clone, Copy)]
pub struct PoSource<'a> {
    /// Its logical path, `lang/<language tag>/<root name>.po`.
    pub path: &'a str,
    /// Its text.
    pub text: &'a str,
    /// Whether it is in the game's own files, where cook mode fails on its errors.
    pub own: bool,
}

/// A localization problem in a translation file; none ends the process (ENG-LOC, Failures).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocProblem {
    /// An error, or else a warning.
    pub error: bool,
    /// The file's logical path.
    pub file: String,
    /// The 1-based line, where there is one.
    pub line: Option<usize>,
    /// What is wrong.
    pub message: String,
    /// Whether the file is in the game's own files.
    pub own: bool,
}

impl fmt::Display for LocProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(f, "{}:{line}: {}", self.file, self.message),
            None => write!(f, "{}: {}", self.file, self.message),
        }
    }
}

impl LocProblem {
    fn new(source: &PoSource<'_>, error: bool, line: Option<usize>, message: String) -> Self {
        Self {
            error,
            file: source.path.to_owned(),
            line,
            message,
            own: source.own,
        }
    }

    fn log(&self) {
        if self.error {
            log::error!("{self}");
        } else {
            log::warn!("{self}");
        }
    }
}

/// Checks where translation files belong: a file for a language tag no language entry
/// declares, or at a path that isn't `lang/<language tag>/<root name>.po`, is skipped with
/// one warning, logged and returned.
pub fn check_po_files(files: &[PoSource<'_>], declared: &[&str]) -> Vec<LocProblem> {
    let mut problems = Vec::new();
    for source in files {
        let message = match po_path(source.path) {
            None => format!(
                "a translation file belongs at `lang/<language tag>/<root name>.po`, so `{}` \
                 is skipped",
                source.path
            ),
            Some((tag, _)) if !declared.iter().any(|d| same_tag(d, tag)) => {
                format!("no language entry declares `{tag}`, so this file is skipped")
            }
            Some(_) => continue,
        };
        let problem = LocProblem::new(source, false, None, message);
        problem.log();
        problems.push(problem);
    }
    problems
}

#[derive(Debug)]
struct Source {
    text: String,
    message: Message,
    names: Vec<String>,
}

/// The default-language messages of every root, by root and text key.
#[derive(Debug, Default)]
pub struct DefaultMessages {
    map: HashMap<(String, String), Source>,
}

impl DefaultMessages {
    /// No messages.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds or replaces the message of a root's key.
    pub fn insert(&mut self, root: &str, key: &str, text: &str) -> Result<(), MessageError> {
        let message = parse_message(text)?;
        let names = message.names().into_iter().map(|(n, _)| n.to_owned());
        let source = Source {
            text: text.to_owned(),
            names: names.collect(),
            message,
        };
        self.map.insert((root.to_owned(), key.to_owned()), source);
        Ok(())
    }

    /// The message of a root's key.
    pub fn get(&self, root: &str, key: &str) -> Option<&Message> {
        self.source(root, key).map(|s| &s.message)
    }

    /// The text of a root's key, as written.
    pub fn text(&self, root: &str, key: &str) -> Option<&str> {
        self.source(root, key).map(|s| s.text.as_str())
    }

    /// How many messages there are.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    fn source(&self, root: &str, key: &str) -> Option<&Source> {
        // A tuple of owned strings can't be looked up by borrowed parts, so the key is built.
        self.map.get(&(root.to_owned(), key.to_owned()))
    }
}

/// One translation in a language's table.
#[derive(Debug)]
pub struct Translated {
    /// The compiled translation.
    pub message: Message,
    /// Whether it is stale: made from another default-language message, or marked fuzzy.
    pub stale: bool,
    /// The file it came from.
    pub file: String,
    /// The 1-based line of its `msgstr`.
    pub line: usize,
}

/// One language's translations of every root, by root and text key.
#[derive(Debug)]
pub struct LanguageTable {
    rules: LanguageRules,
    map: HashMap<(String, String), Translated>,
}

impl LanguageTable {
    /// Builds the table of the language `rules` names from the PO files of every active
    /// package, in load order, so a later file's translation of a key wins. Files for other
    /// languages are passed over. Every problem is logged and returned.
    pub fn build(
        rules: LanguageRules,
        files: &[PoSource<'_>],
        defaults: &DefaultMessages,
        globals: &[&str],
    ) -> (Self, Vec<LocProblem>) {
        let mut table = Self {
            rules,
            map: HashMap::new(),
        };
        let mut problems = Vec::new();
        for source in files {
            let Some((tag, root)) = po_path(source.path) else {
                continue;
            };
            if same_tag(tag, table.rules.tag()) {
                table.add(source, root, defaults, globals, &mut problems);
            }
        }
        problems.iter().for_each(LocProblem::log);
        (table, problems)
    }

    fn add(
        &mut self,
        source: &PoSource<'_>,
        root: &str,
        defaults: &DefaultMessages,
        globals: &[&str],
        problems: &mut Vec<LocProblem>,
    ) {
        let file = match parse_po(source.text) {
            Ok(file) => file,
            Err(e) => {
                let message = format!("{}, so none of its translations apply", e.message);
                problems.push(LocProblem::new(source, true, Some(e.line), message));
                return;
            }
        };
        let tag = self.rules.tag();
        match file.header("Language") {
            Some(header) if same_tag(header, tag) => {}
            header => {
                let line = file.entries.iter().find(|e| e.is_header()).map(|e| e.line);
                let message = match header {
                    Some(h) => format!("the `Language` header `{h}` doesn't match `{tag}`"),
                    None => format!("there is no `Language` header for `{tag}`"),
                };
                let message = format!("{message}, so none of its translations apply");
                problems.push(LocProblem::new(source, true, line, message));
                return;
            }
        }
        let mut unknown = Vec::new();
        for entry in &file.entries {
            if entry.obsolete || entry.is_header() || entry.text.is_empty() {
                continue;
            }
            let Some(key) = entry.context.as_deref() else {
                let message = "an entry without `msgctxt` has no text key".to_owned();
                problems.push(LocProblem::new(source, true, Some(entry.line), message));
                continue;
            };
            let Some(default) = defaults.source(root, key) else {
                unknown.push(key);
                continue;
            };
            match self.check(entry, default, globals) {
                Ok(message) => {
                    let translated = Translated {
                        message,
                        stale: entry.fuzzy() || entry.id != default.text,
                        file: source.path.to_owned(),
                        line: entry.text_line,
                    };
                    self.map
                        .insert((root.to_owned(), key.to_owned()), translated);
                }
                Err(e) => {
                    let message = format!("the translation of `{key}` {e}, so it is skipped");
                    problems.push(LocProblem::new(
                        source,
                        true,
                        Some(entry.text_line),
                        message,
                    ));
                }
            }
        }
        if let Some(first) = unknown.first() {
            let message = format!(
                "{} translations, such as `{first}`, are of keys the root `{root}` doesn't \
                 have, so they are skipped",
                unknown.len()
            );
            problems.push(LocProblem::new(source, false, None, message));
        }
    }

    /// The translation, compiled, or what makes it invalid (ENG-LOC, Failures).
    fn check(
        &self,
        entry: &PoEntry,
        default: &Source,
        globals: &[&str],
    ) -> Result<Message, String> {
        if entry.gettext_plural {
            return Err("uses gettext plurals (`msgid_plural`) instead of ICU plurals".to_owned());
        }
        let message = parse_message(&entry.text)
            .map_err(|e| format!("has a syntax error at {}: {}", e.at, e.message))?;
        for (name, _) in message.names() {
            if !default.names.iter().any(|n| n == name) && !globals.contains(&name) {
                return Err(format!(
                    "reads `{name}`, which its default-language message doesn't use and \
                     which isn't a message global"
                ));
            }
        }
        let categories = self.rules.categories();
        for (category, _) in message.plural_categories() {
            if !categories.contains(&category) {
                return Err(format!(
                    "has the plural category `{}`, which `{}` doesn't have",
                    category.name(),
                    self.rules.tag()
                ));
            }
        }
        Ok(message)
    }

    /// The language's rules.
    pub fn rules(&self) -> &LanguageRules {
        &self.rules
    }

    /// The translation of a root's key.
    pub fn get(&self, root: &str, key: &str) -> Option<&Translated> {
        self.map.get(&(root.to_owned(), key.to_owned()))
    }

    /// How many translations there are.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

/// Shows messages by root and text key in the current language, falling back straight to
/// the default language (ENG-LOC, Switching language and fallback).
#[derive(Debug)]
pub struct Localizer {
    defaults: DefaultMessages,
    formatter: MessageFormatter,
    current: Option<LanguageTable>,
    development: bool,
    warned: HashSet<(String, String)>,
}

impl Localizer {
    /// Shows the default language, whose rules the formatter has. A development build warns
    /// once about each stale translation it shows.
    pub fn new(defaults: DefaultMessages, formatter: MessageFormatter, development: bool) -> Self {
        Self {
            defaults,
            formatter,
            current: None,
            development,
            warned: HashSet::new(),
        }
    }

    /// Switches to a language's table, or with `None` to the default language, and gives
    /// back the previous table.
    pub fn set_language(&mut self, table: Option<LanguageTable>) -> Option<LanguageTable> {
        std::mem::replace(&mut self.current, table)
    }

    /// The current language's tag.
    pub fn language(&self) -> &str {
        self.current
            .as_ref()
            .map_or(self.formatter.rules().tag(), |t| t.rules.tag())
    }

    /// The default-language messages.
    pub fn defaults(&self) -> &DefaultMessages {
        &self.defaults
    }

    /// Appends a root's message, formatted in the current language, to `out`. A key missing
    /// in the default language shows itself, with one error.
    pub fn format_into(
        &mut self,
        root: &str,
        key: &str,
        passed: &dyn Values,
        globals: &dyn Values,
        out: &mut String,
    ) {
        if let Some(table) = &self.current
            && let Some(t) = table.get(root, key)
        {
            if t.stale && self.development && self.warned.insert((root.to_owned(), key.to_owned()))
            {
                log::warn!(
                    "{}:{}: the `{}` translation of `{key}` is stale; it shows until a \
                     translator reviews it",
                    t.file,
                    t.line,
                    table.rules.tag()
                );
            }
            self.formatter
                .format_with(&table.rules, key, &t.message, passed, globals, out);
            return;
        }
        match self.defaults.source(root, key) {
            Some(s) => self
                .formatter
                .format_into(key, &s.message, passed, globals, out),
            None => {
                if self.warned.insert((root.to_owned(), key.to_owned())) {
                    log::error!("the root `{root}` has no message `{key}`, so the key shows");
                }
                out.push_str(key);
            }
        }
    }

    /// A root's message, formatted in the current language.
    pub fn format(
        &mut self,
        root: &str,
        key: &str,
        passed: &dyn Values,
        globals: &dyn Values,
    ) -> String {
        let mut out = String::new();
        self.format_into(root, key, passed, globals, &mut out);
        out
    }
}

#[cfg(test)]
mod tests;
