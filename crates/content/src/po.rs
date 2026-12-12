//! gettext PO files, the stored form and the exchange format of translations (ENG-LOC,
//! Translation files; ADR-0030). The engine parses them itself: entries, their comments
//! and flags, previous messages, and obsolete entries.

/// A PO file that can't be parsed: what is wrong, at a 1-based line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoError {
    /// The 1-based line.
    pub line: usize,
    /// What is wrong.
    pub message: String,
}

/// One entry of a PO file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PoEntry {
    /// Translator comments (`# `), without the mark.
    pub comments: Vec<String>,
    /// Extracted comments (`#.`), which the export writes.
    pub extracted: Vec<String>,
    /// Source references (`#:`).
    pub references: Vec<String>,
    /// Flags (`#,`), such as `fuzzy`.
    pub flags: Vec<String>,
    /// The previous `msgctxt` (`#| msgctxt`).
    pub previous_context: Option<String>,
    /// The previous `msgid` (`#| msgid`), kept beside a stale translation.
    pub previous_id: Option<String>,
    /// The text key; only the header has none.
    pub context: Option<String>,
    /// The default-language message the translation was made from.
    pub id: String,
    /// The translation; empty means not translated.
    pub text: String,
    /// Whether the entry uses gettext's own plurals (`msgid_plural`), which the engine
    /// doesn't: its plurals are ICU's, inside `msgstr`.
    pub gettext_plural: bool,
    /// Whether the entry is obsolete (`#~`), which the cooker ignores.
    pub obsolete: bool,
    /// The 1-based line where the entry starts.
    pub line: usize,
    /// The 1-based line of its `msgstr`.
    pub text_line: usize,
}

impl PoEntry {
    /// Whether the entry carries the fuzzy flag.
    pub fn fuzzy(&self) -> bool {
        self.flags.iter().any(|f| f == "fuzzy")
    }

    /// Whether this is the header: no `msgctxt` and an empty `msgid`.
    pub fn is_header(&self) -> bool {
        self.context.is_none() && self.id.is_empty() && !self.obsolete
    }
}

/// A parsed PO file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PoFile {
    /// Its entries in file order, the header included.
    pub entries: Vec<PoEntry>,
}

impl PoFile {
    /// A header field's value, such as `Language`, compared without regard to case.
    pub fn header(&self, name: &str) -> Option<&str> {
        let header = self.entries.iter().find(|e| e.is_header())?;
        header.text.lines().find_map(|line| {
            let (n, v) = line.split_once(':')?;
            n.trim().eq_ignore_ascii_case(name).then(|| v.trim())
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Context,
    Id,
    IdPlural,
    Text,
    TextPlural,
    PreviousContext,
    PreviousId,
}

/// Parses a PO file.
pub fn parse_po(text: &str) -> Result<PoFile, PoError> {
    let mut file = PoFile::default();
    let mut entry = PoEntry::default();
    // The field the last string belongs to, and whether the entry has any keyword yet.
    let mut field: Option<Field> = None;
    let mut started = false;
    let mut has_id = false;
    let mut has_text = false;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let finish = |entry: &mut PoEntry,
                  file: &mut PoFile,
                  started: bool,
                  has_id: bool,
                  has_text: bool,
                  line: usize|
     -> Result<(), PoError> {
        if !started {
            // Comments without an entry, such as a file's leading notes, belong to nothing.
            *entry = PoEntry::default();
            return Ok(());
        }
        if !has_id || !has_text {
            return Err(PoError {
                line,
                message: format!(
                    "the entry starting at line {} is truncated: it has no {}",
                    entry.line,
                    if has_id { "msgstr" } else { "msgid" }
                ),
            });
        }
        file.entries.push(std::mem::take(entry));
        Ok(())
    };

    let mut last_line = 0;
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        last_line = n;
        let line = raw.trim();
        if line.is_empty() {
            finish(&mut entry, &mut file, started, has_id, has_text, n)?;
            (field, started, has_id, has_text) = (None, false, false, false);
            continue;
        }
        let (obsolete, line) = match line.strip_prefix("#~") {
            Some(rest) => (true, rest.trim_start()),
            None => (false, line),
        };
        // An obsolete entry's previous message is `#~|`, so its `#~` leaves `|`.
        let previous_mark = if obsolete { "|" } else { "#|" };
        let (previous, line) = match line.strip_prefix(previous_mark) {
            Some(rest) => (true, rest.trim_start()),
            None => (false, line),
        };
        if obsolete && !line.starts_with('#') {
            entry.obsolete = true;
        }
        if !previous && let Some(comment) = line.strip_prefix('#') {
            // A comment after a keyword starts a new entry, as in a file without blank lines.
            if has_text {
                finish(&mut entry, &mut file, started, has_id, has_text, n)?;
                (field, started, has_id, has_text) = (None, false, false, false);
            }
            if entry.line == 0 {
                entry.line = n;
            }
            match comment.chars().next() {
                Some('.') => entry.extracted.push(comment[1..].trim().to_owned()),
                Some(':') => entry.references.push(comment[1..].trim().to_owned()),
                Some(',') => entry.flags.extend(
                    comment[1..]
                        .split(',')
                        .map(|f| f.trim().to_owned())
                        .filter(|f| !f.is_empty()),
                ),
                _ => entry
                    .comments
                    .push(comment.strip_prefix(' ').unwrap_or(comment).to_owned()),
            }
            continue;
        }
        let (keyword, rest) = match line.find(|c: char| c.is_whitespace() || c == '"') {
            Some(at) => (&line[..at], line[at..].trim_start()),
            None => (line, ""),
        };
        let next = if keyword.is_empty() {
            match field {
                Some(f) => f,
                None => {
                    return Err(PoError {
                        line: n,
                        message: "a string continues no keyword".to_owned(),
                    });
                }
            }
        } else {
            let f = match (previous, keyword) {
                (true, "msgctxt") => Field::PreviousContext,
                (true, "msgid") => Field::PreviousId,
                (true, "msgid_plural") => Field::PreviousId,
                (false, "msgctxt") => Field::Context,
                (false, "msgid") => Field::Id,
                (false, "msgid_plural") => Field::IdPlural,
                (false, "msgstr") => Field::Text,
                (false, k) if k.starts_with("msgstr[") && k.ends_with(']') => Field::TextPlural,
                _ => {
                    return Err(PoError {
                        line: n,
                        message: format!("unknown keyword `{keyword}`"),
                    });
                }
            };
            // A keyword after `msgstr` starts a new entry.
            if has_text
                && matches!(
                    f,
                    Field::Context | Field::Id | Field::PreviousContext | Field::PreviousId
                )
            {
                finish(&mut entry, &mut file, started, has_id, has_text, n)?;
                (started, has_id, has_text) = (false, false, false);
            }
            if entry.line == 0 {
                entry.line = n;
            }
            match f {
                Field::Context => entry.context = Some(String::new()),
                Field::Id => has_id = true,
                Field::IdPlural => entry.gettext_plural = true,
                Field::Text | Field::TextPlural => {
                    if !has_id {
                        return Err(PoError {
                            line: n,
                            message: "msgstr before msgid".to_owned(),
                        });
                    }
                    if !has_text {
                        entry.text_line = n;
                    }
                    has_text = true;
                }
                Field::PreviousContext => entry.previous_context = Some(String::new()),
                Field::PreviousId => {
                    entry.previous_id.get_or_insert_with(String::new);
                }
            }
            started |= !matches!(f, Field::PreviousContext | Field::PreviousId);
            f
        };
        let value = unquote(rest).map_err(|message| PoError { line: n, message })?;
        field = Some(next);
        // Only the first form of gettext's plurals is kept; the entry is invalid anyway.
        let target = match next {
            Field::Context => entry.context.as_mut(),
            Field::Id => Some(&mut entry.id),
            Field::Text if !entry.gettext_plural => Some(&mut entry.text),
            Field::PreviousContext => entry.previous_context.as_mut(),
            Field::PreviousId => entry.previous_id.as_mut(),
            Field::IdPlural | Field::Text | Field::TextPlural => None,
        };
        if let Some(t) = target {
            t.push_str(&value);
        }
    }
    finish(
        &mut entry,
        &mut file,
        started,
        has_id,
        has_text,
        last_line.max(1),
    )?;
    Ok(file)
}

/// A quoted PO string's value, with C escapes resolved.
fn unquote(s: &str) -> Result<String, String> {
    let Some(inner) = s.strip_prefix('"') else {
        return Err("a keyword needs a quoted string".to_owned());
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    loop {
        match chars.next() {
            None => return Err("a string isn't closed".to_owned()),
            Some('"') => break,
            Some('\\') => out.push(match chars.next() {
                Some('n') => '\n',
                Some('t') => '\t',
                Some('r') => '\r',
                Some('"') => '"',
                Some('\\') => '\\',
                Some('a') => '\u{07}',
                Some('b') => '\u{08}',
                Some('f') => '\u{0C}',
                Some('v') => '\u{0B}',
                Some(c) => return Err(format!("unknown escape `\\{c}`")),
                None => return Err("a string isn't closed".to_owned()),
            }),
            Some(c) => out.push(c),
        }
    }
    if !chars.as_str().trim().is_empty() {
        return Err("text after a closed string".to_owned());
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
