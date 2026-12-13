//! Translation tables (ENG-LOC, Translation files, Switching language and fallback, Stale
//! translations, Failures): the default-language messages of every root, one language's
//! table built from the PO files of every active package in load order, and the lookup by
//! root and text key that falls back to the default language.

use std::borrow::Borrow;
use std::collections::HashSet;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::mem::size_of;
use std::sync::Arc;

use crate::language::LanguageRules;
use crate::message::{Message, MessageError, MessageFormatter, Values, parse_message};
use crate::po::{PoEntry, parse_po};

/// The maps that formatting looks messages up in every frame (ENG-LOC, Budget): keyed by
/// short strings from content, which a fast hasher suits, with no untrusted input to guard.
type HashMap<K, V> = std::collections::HashMap<K, V, foldhash::fast::FixedState>;

/// A root and a text key, owned or borrowed, so a map keyed by owned pairs is looked up
/// without building one: formatting runs every frame (ENG-LOC, Budget).
trait RootKey {
    fn pair(&self) -> (&str, &str);
}

impl RootKey for (String, String) {
    fn pair(&self) -> (&str, &str) {
        (&self.0, &self.1)
    }
}

impl RootKey for (&str, &str) {
    fn pair(&self) -> (&str, &str) {
        (self.0, self.1)
    }
}

impl<'a> Borrow<dyn RootKey + 'a> for (String, String) {
    fn borrow(&self) -> &(dyn RootKey + 'a) {
        self
    }
}

impl Hash for dyn RootKey + '_ {
    // Hashes as a `(String, String)` does: each part as its `str`.
    fn hash<H: Hasher>(&self, state: &mut H) {
        let (root, key) = self.pair();
        root.hash(state);
        key.hash(state);
    }
}

impl PartialEq for dyn RootKey + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.pair() == other.pair()
    }
}

impl Eq for dyn RootKey + '_ {}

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
    /// The roots each key of the active content shows from, its own first.
    shown: HashMap<String, Vec<String>>,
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

    /// Sets the roots a key of the active content shows from: its own root first, then
    /// roots whose translations still apply, as for a replacement with unchanged text.
    pub fn show_from(&mut self, key: &str, roots: Vec<String>) {
        self.shown.insert(key.to_owned(), roots);
    }

    /// The roots a key of the active content shows from, its own first.
    pub fn roots(&self, key: &str) -> Option<&[String]> {
        self.shown.get(key).map(Vec::as_slice)
    }

    /// How many messages there are.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// The memory the messages hold, in bytes, for the memory report.
    pub fn bytes(&self) -> usize {
        let entry = size_of::<((String, String), Source)>();
        let map: usize = self
            .map
            .iter()
            .map(|((root, key), s)| {
                root.capacity()
                    + key.capacity()
                    + s.text.capacity()
                    + s.names.capacity() * size_of::<String>()
                    + s.names.iter().map(String::capacity).sum::<usize>()
                    + s.message.heap_bytes()
            })
            .sum();
        let shown: usize = self
            .shown
            .iter()
            .map(|(key, roots)| {
                key.capacity()
                    + roots.capacity() * size_of::<String>()
                    + roots.iter().map(String::capacity).sum::<usize>()
            })
            .sum();
        self.map.capacity() * entry
            + map
            + self.shown.capacity() * size_of::<(String, Vec<String>)>()
            + shown
    }

    fn source(&self, root: &str, key: &str) -> Option<&Source> {
        self.map.get(&(root, key) as &dyn RootKey)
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

/// A language's table without its rules, which can't leave the thread that loaded them: how a
/// table built on a worker reaches the main thread.
#[derive(Debug)]
pub struct SendableTable {
    tag: String,
    map: HashMap<(String, String), Translated>,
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
            map: HashMap::default(),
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

    /// The table without its rules, to send to another thread.
    pub fn into_sendable(self) -> SendableTable {
        SendableTable {
            tag: self.rules.tag().to_owned(),
            map: self.map,
        }
    }

    /// The table again, with its rules loaded on this thread. The rules' warnings were
    /// logged when the table was built, so they aren't logged again.
    pub fn from_sendable(table: SendableTable) -> Self {
        Self {
            rules: LanguageRules::load(&table.tag, false),
            map: table.map,
        }
    }

    /// The language's rules.
    pub fn rules(&self) -> &LanguageRules {
        &self.rules
    }

    /// The translation of a root's key.
    pub fn get(&self, root: &str, key: &str) -> Option<&Translated> {
        self.map.get(&(root, key) as &dyn RootKey)
    }

    /// The memory the table holds, in bytes, for the memory report.
    pub fn bytes(&self) -> usize {
        let entries: usize = self
            .map
            .iter()
            .map(|((root, key), t)| {
                root.capacity() + key.capacity() + t.file.capacity() + t.message.heap_bytes()
            })
            .sum();
        size_of::<Self>()
            + self.map.capacity() * size_of::<((String, String), Translated)>()
            + entries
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
    defaults: Arc<DefaultMessages>,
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
            defaults: Arc::new(defaults),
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

    /// The default-language messages, shared, so a worker can build a language's table.
    pub fn shared_defaults(&self) -> Arc<DefaultMessages> {
        Arc::clone(&self.defaults)
    }

    /// The current language's table, `None` for the default language.
    pub fn table(&self) -> Option<&LanguageTable> {
        self.current.as_ref()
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
        self.show(std::slice::from_ref(&root), key, passed, globals, out);
    }

    /// Appends the message of a key of the active content to `out`, from the root it shows
    /// from (see [`DefaultMessages::roots`]): that root's translation, else the translation
    /// of a root it keeps, else its default-language message. A key the active content
    /// lacks shows itself, with one error.
    pub fn format_text_into(
        &mut self,
        key: &str,
        passed: &dyn Values,
        globals: &dyn Values,
        out: &mut String,
    ) {
        let Self {
            defaults,
            formatter,
            current,
            development,
            warned,
        } = self;
        match defaults.shown.get(key) {
            Some(roots) => show(
                defaults,
                formatter,
                current.as_ref(),
                *development,
                warned,
                roots,
                key,
                passed,
                globals,
                out,
            ),
            None => missing(warned, None, key, out),
        }
    }

    /// The message of a key of the active content, formatted in the current language.
    pub fn format_text(&mut self, key: &str, passed: &dyn Values, globals: &dyn Values) -> String {
        let mut out = String::new();
        self.format_text_into(key, passed, globals, &mut out);
        out
    }

    fn show(
        &mut self,
        roots: &[&str],
        key: &str,
        passed: &dyn Values,
        globals: &dyn Values,
        out: &mut String,
    ) {
        show(
            &self.defaults,
            &mut self.formatter,
            self.current.as_ref(),
            self.development,
            &mut self.warned,
            roots,
            key,
            passed,
            globals,
            out,
        );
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

/// Shows a key from the first of its roots the current language translates, else from its
/// first root's default-language message.
#[allow(clippy::too_many_arguments)]
fn show<R: AsRef<str>>(
    defaults: &DefaultMessages,
    formatter: &mut MessageFormatter,
    current: Option<&LanguageTable>,
    development: bool,
    warned: &mut HashSet<(String, String)>,
    roots: &[R],
    key: &str,
    passed: &dyn Values,
    globals: &dyn Values,
    out: &mut String,
) {
    if let Some(table) = current
        && let Some((root, t)) = roots
            .iter()
            .find_map(|r| table.get(r.as_ref(), key).map(|t| (r.as_ref(), t)))
    {
        if t.stale && development && first_time(warned, root, key) {
            log::warn!(
                "{}:{}: the `{}` translation of `{key}` is stale; it shows until a \
                 translator reviews it",
                t.file,
                t.line,
                table.rules.tag()
            );
        }
        formatter.format_with(&table.rules, key, &t.message, passed, globals, out);
        return;
    }
    let first = roots.first().map(AsRef::as_ref);
    match first.and_then(|r| defaults.source(r, key)) {
        Some(s) => formatter.format_into(key, &s.message, passed, globals, out),
        None => missing(warned, first, key, out),
    }
}

/// Whether a root's key is new to `warned`, which it then holds; one already there costs no
/// allocation, since a missing or stale message shows every frame.
fn first_time(warned: &mut HashSet<(String, String)>, root: &str, key: &str) -> bool {
    !warned.contains(&(root, key) as &dyn RootKey)
        && warned.insert((root.to_owned(), key.to_owned()))
}

/// Shows a key that has no message, with one error per root and key.
fn missing(
    warned: &mut HashSet<(String, String)>,
    root: Option<&str>,
    key: &str,
    out: &mut String,
) {
    let root = root.unwrap_or_default();
    if first_time(warned, root, key) {
        if root.is_empty() {
            log::error!("the content has no message `{key}`, so the key shows");
        } else {
            log::error!("the root `{root}` has no message `{key}`, so the key shows");
        }
    }
    out.push_str(key);
}

#[cfg(test)]
mod tests;
