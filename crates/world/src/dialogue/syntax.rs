//! The dialogue syntax (ENG-DLG, Dialogue syntax): a `.dlg` file's `dialogue` entries, built
//! as field trees with spans into the file, which stage 2 then checks like entries of the
//! general format. A syntax error makes the whole file unusable and is its one error.

use std::ops::Range;

use mudwright_content::{
    ContentError, KindRegistry, LineIndex, ParsedFile, Value, ValueKind, check_parsed,
};
use mudwright_core::ContentLocation;

use super::DIALOGUE_KIND;

/// How deep blocks may nest below a topic's or node's body. The parser calls itself once per
/// level, so without a limit a mod's file could exhaust the stack (ENG-DLG-062).
const MAX_NESTING: i64 = 32;

/// A syntax error: its byte offset in the file, and what is wrong.
struct Error {
    at: usize,
    message: String,
}

type Parse<T> = Result<T, Error>;

fn err<T>(at: usize, message: impl Into<String>) -> Parse<T> {
    Err(Error {
        at,
        message: message.into(),
    })
}

/// One line that isn't blank or a comment.
#[derive(Debug, Clone, Copy)]
struct Line<'a> {
    /// Its indentation, in characters.
    width: usize,
    /// Its text after the indentation, without the line end and trailing blanks.
    text: &'a str,
    /// Where that text starts in the file.
    at: usize,
}

impl Line<'_> {
    fn end(&self) -> usize {
        self.at + self.text.len()
    }

    /// The text after a keyword and a blank, with where it starts; `None` if the line
    /// doesn't start with that keyword.
    fn after(&self, keyword: &str) -> Option<(&str, usize)> {
        let rest = self.text.strip_prefix(keyword)?;
        if rest.is_empty() {
            return Some(("", self.end()));
        }
        let trimmed = rest.trim_start_matches([' ', '\t']);
        (trimmed.len() < rest.len()).then(|| (trimmed, self.end() - trimmed.len()))
    }
}

/// The file's lines that carry content. A file indents with one character, fixed by its
/// first indented line.
fn lines(text: &str) -> Parse<Vec<Line<'_>>> {
    let mut out = Vec::new();
    let mut indent: Option<char> = None;
    let mut start = 0;
    for raw in text.split_inclusive('\n') {
        let line_start = start;
        start += raw.len();
        let body = raw.trim_end_matches(['\n', '\r']);
        let content = body.trim_start_matches([' ', '\t']);
        let width = body.len() - content.len();
        let content = content.trim_end_matches([' ', '\t']);
        // Only a line whose first non-blank characters are `//` is a comment.
        if content.is_empty() || content.starts_with("//") {
            continue;
        }
        if let Some(first) = body.chars().next().filter(|_| width > 0) {
            let want = *indent.get_or_insert(first);
            if let Some(i) = body[..width].find(|c| c != want) {
                let name = |c: char| if c == '\t' { "tabs" } else { "spaces" };
                return err(
                    line_start + i,
                    format!(
                        "this line is indented with {}, but the file indents with {}, as its first indented line does",
                        name(if want == '\t' { ' ' } else { '\t' }),
                        name(want)
                    ),
                );
            }
        }
        out.push(Line {
            width,
            text: content,
            at: line_start + width,
        });
    }
    Ok(out)
}

fn value(kind: ValueKind, span: Range<usize>) -> Value {
    Value { kind, span }
}

fn string(text: &str, at: usize) -> Value {
    value(ValueKind::String(text.to_owned()), at..at + text.len())
}

fn boolean(b: bool, span: Range<usize>) -> Value {
    value(ValueKind::Bool(b), span)
}

/// A table of fields, each key spanning its value.
fn table(fields: Vec<(&str, Value)>, span: Range<usize>) -> Value {
    value(
        ValueKind::Table(
            fields
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v.span.clone(), v))
                .collect(),
        ),
        span,
    )
}

fn is_name(text: &str) -> bool {
    text.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Splits a line tag off the end of a taggable element: its text, and the tag. A last word
/// that starts with `#line:` is the tag.
fn split_tag(text: &str, at: usize) -> Parse<(&str, Option<Value>)> {
    let Some(i) = text.rfind("#line:") else {
        return Ok((text, None));
    };
    let before = &text[..i];
    let tag = &text[i + "#line:".len()..];
    if !(before.is_empty() || before.ends_with([' ', '\t'])) || tag.contains([' ', '\t']) {
        return Ok((text, None));
    }
    if tag.len() != 6
        || !tag
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    {
        return err(
            at + i,
            "a line tag is `#line:` and six lower-case letters and digits",
        );
    }
    Ok((
        before.trim_end_matches([' ', '\t']),
        Some(string(tag, at + i + "#line:".len())),
    ))
}

/// Reads the quoted text at the start of `text`, where `\"` stands for a quote and `\\`
/// for a backslash: its value, and the rest of the line after the closing quote.
fn quoted(text: &str, at: usize) -> Parse<(Value, &str)> {
    if !text.starts_with('"') {
        return err(at, "expected a quoted text");
    }
    let mut out = String::new();
    let mut chars = text.char_indices().skip(1);
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => {
                return Ok((
                    value(ValueKind::String(out), at..at + i + 1),
                    &text[i + 1..],
                ));
            }
            '\\' => match chars.next() {
                Some((_, c @ ('"' | '\\'))) => out.push(c),
                _ => {
                    return err(
                        at + i,
                        "in quoted text, `\\` comes only before `\"` or `\\`",
                    );
                }
            },
            c => out.push(c),
        }
    }
    err(at, "the quoted text has no closing quote")
}

/// A quoted text with an optional tag after it, and nothing else.
fn quoted_tagged(text: &str, at: usize) -> Parse<(Value, Option<Value>)> {
    let (text_value, rest) = quoted(text, at)?;
    let rest_at = at + text.len() - rest.len();
    let (rest, tag) = split_tag(rest, rest_at)?;
    if !rest.trim().is_empty() {
        return err(rest_at, "after the quoted text comes only its line tag");
    }
    Ok((text_value, tag))
}

/// A `var` default: a boolean, a number, or a quoted text.
fn literal(text: &str, at: usize) -> Parse<Value> {
    let span = at..at + text.len();
    Ok(match text {
        "true" => boolean(true, span),
        "false" => boolean(false, span),
        _ if text.starts_with('"') => {
            let (v, rest) = quoted(text, at)?;
            if !rest.trim().is_empty() {
                return err(
                    at + text.len() - rest.len(),
                    "unexpected text after the value",
                );
            }
            v
        }
        _ => {
            if let Ok(i) = text.parse::<i64>() {
                value(ValueKind::Int(i), span)
            } else if let Ok(f) = text.parse::<f64>() {
                value(ValueKind::Float(f), span)
            } else {
                return err(
                    at,
                    "a default is `true`, `false`, a number, or a quoted text",
                );
            }
        }
    })
}

/// The words of a header line, split on blanks, each with where it starts.
fn words(text: &str, at: usize) -> Vec<(&str, usize)> {
    let mut out = Vec::new();
    let mut rest = text;
    let mut offset = at;
    loop {
        let trimmed = rest.trim_start_matches([' ', '\t']);
        offset += rest.len() - trimmed.len();
        if trimmed.is_empty() {
            return out;
        }
        let end = trimmed.find([' ', '\t']).unwrap_or(trimmed.len());
        out.push((&trimmed[..end], offset));
        rest = &trimmed[end..];
        offset += end;
    }
}

/// The keywords of a topic header.
const HEADER: [&str; 7] = [
    "when",
    "menu",
    "opening",
    "repeatable",
    "per_entity",
    "order",
    "with",
];

fn keyword<'a>(line: &Line<'a>) -> &'a str {
    line.text.split([' ', '\t']).next().unwrap_or_default()
}

struct Parser<'a> {
    lines: Vec<Line<'a>>,
    i: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<Line<'a>> {
        self.lines.get(self.i).copied()
    }

    /// The lines deeper than `parent`: their common width, if any.
    fn block(&self, parent: usize) -> Option<usize> {
        self.peek().filter(|l| l.width > parent).map(|l| l.width)
    }

    /// Parses a body: the elements on lines deeper than `parent`, at `depth` and below, in
    /// written order.
    fn body(&mut self, parent: usize, depth: i64, out: &mut Vec<Value>) -> Parse<()> {
        let Some(width) = self.block(parent) else {
            return Ok(());
        };
        if depth > MAX_NESTING {
            let at = self.peek().map_or(0, |l| l.at);
            return err(at, format!("blocks nest at most {MAX_NESTING} levels deep"));
        }
        let mut previous: Option<&str> = None;
        while let Some(line) = self.peek() {
            if line.width <= parent {
                break;
            }
            if line.width > width {
                return err(line.at, "unexpected indentation");
            }
            if line.width < width {
                return err(
                    line.at,
                    "this line's indentation matches no enclosing block",
                );
            }
            self.i += 1;
            let (kind, mut fields) = element(&line, previous)?;
            fields.insert(0, ("kind", string(kind, line.at)));
            fields.insert(
                1,
                ("depth", value(ValueKind::Int(depth), line.at..line.end())),
            );
            if kind == "choice" {
                // Its header: `when` and `shown`, directly under it.
                while let Some(next) = self.peek().filter(|l| l.width > width) {
                    if let Some((cond, at)) = next.after("when") {
                        fields.push(("when", string(cond, at)));
                    } else if next.text == "shown" {
                        fields.push(("shown", boolean(true, next.at..next.end())));
                    } else {
                        break;
                    }
                    self.i += 1;
                }
            }
            out.push(table(fields, line.at..line.end()));
            if matches!(kind, "choice" | "if" | "else") {
                self.body(width, depth + 1, out)?;
            } else if let Some(next) = self.peek().filter(|l| l.width > width) {
                return err(
                    next.at,
                    "unexpected indentation: only a choice, `if`, or `else` has a body",
                );
            }
            previous = Some(kind);
        }
        Ok(())
    }

    /// A topic: `topic <id> for <character>`, its header, and its body.
    fn topic(&mut self, line: Line<'a>) -> Parse<Value> {
        let w = words(line.text, line.at);
        let [(_, _), (id, id_at), ("for", _), (character, character_at)] = w[..] else {
            return err(line.at, "a topic starts `topic <id> for <character>`");
        };
        let mut fields = vec![
            ("id", string(id, id_at)),
            ("for", string(character, character_at)),
        ];
        let mut seen: Vec<&str> = Vec::new();
        if let Some(width) = self.block(0) {
            while let Some(header) = self.peek().filter(|l| l.width == width) {
                let key = keyword(&header);
                if !HEADER.contains(&key) {
                    break;
                }
                if seen.contains(&key) {
                    return err(header.at, format!("the topic has two `{key}` lines"));
                }
                seen.push(key);
                self.i += 1;
                let (rest, at) = header.after(key).unwrap_or(("", header.end()));
                let span = header.at..header.end();
                match key {
                    "when" => fields.push(("when", string(rest, at))),
                    "menu" => {
                        let (text, tag) = quoted_tagged(rest, at)?;
                        let mut menu = vec![("text", text)];
                        menu.extend(tag.map(|t| ("tag", t)));
                        fields.push(("menu", table(menu, span)));
                    }
                    "order" => match rest.parse::<i64>() {
                        Ok(n) => fields.push(("order", value(ValueKind::Int(n), at..header.end()))),
                        Err(_) => return err(at, "`order` takes an integer"),
                    },
                    "with" => fields.push(("with", speakers(rest, at, span)?)),
                    flag => {
                        if !rest.is_empty() {
                            return err(at, format!("`{flag}` takes nothing after it"));
                        }
                        fields.push((flag, boolean(true, span)));
                    }
                }
            }
        }
        let mut body = Vec::new();
        self.body(0, 0, &mut body)?;
        let end = self.lines[..self.i].last().map_or(line.end(), Line::end);
        fields.push(("body", value(ValueKind::Array(body), line.at..end)));
        Ok(table(fields, line.at..end))
    }

    /// A node: `node <id>` and its body.
    fn node(&mut self, line: Line<'a>) -> Parse<Value> {
        let w = words(line.text, line.at);
        let [(_, _), (id, id_at)] = w[..] else {
            return err(line.at, "a node starts `node <id>`");
        };
        let mut body = Vec::new();
        self.body(0, 0, &mut body)?;
        let end = self.lines[..self.i].last().map_or(line.end(), Line::end);
        Ok(table(
            vec![
                ("id", string(id, id_at)),
                ("body", value(ValueKind::Array(body), line.at..end)),
            ],
            line.at..end,
        ))
    }
}

/// The extra speakers of a `with` line: `<entry>` or `<place>#<name>`, each with an
/// optional `as <label>`, separated by commas.
fn speakers(text: &str, at: usize, span: Range<usize>) -> Parse<Value> {
    let mut list = Vec::new();
    let mut offset = at;
    for part in text.split(',') {
        let here = offset;
        offset += part.len() + 1;
        let w = words(part, here);
        let (speaker, label) = match w[..] {
            [(speaker, s_at)] => {
                let name = speaker.rsplit('#').next().unwrap_or(speaker);
                let name_at = s_at + speaker.len() - name.len();
                ((speaker, s_at), (name, name_at))
            }
            [(speaker, s_at), ("as", _), (label, l_at)] => ((speaker, s_at), (label, l_at)),
            _ => {
                return err(
                    here,
                    "an extra speaker is `<entry>` or `<place>#<name>`, with an optional `as <label>`",
                );
            }
        };
        list.push(table(
            vec![
                ("speaker", string(speaker.0, speaker.1)),
                ("label", string(label.0, label.1)),
            ],
            speaker.1..label.1 + label.0.len(),
        ));
    }
    Ok(value(ValueKind::Array(list), span))
}

/// One element of a body: its kind and fields. `previous` is the kind of the element
/// before it at the same depth.
fn element<'a>(
    line: &Line<'a>,
    previous: Option<&str>,
) -> Parse<(&'static str, Vec<(&'static str, Value)>)> {
    if let Some((rest, at)) = line.after("choice") {
        let (text, tag) = quoted_tagged(rest, at)?;
        let mut fields = vec![("text", text)];
        fields.extend(tag.map(|t| ("tag", t)));
        return Ok(("choice", fields));
    }
    if let Some((cond, at)) = line.after("if") {
        if cond.is_empty() {
            return err(line.at, "`if` takes a condition");
        }
        return Ok(("if", vec![("when", string(cond, at))]));
    }
    if line.text == "else" {
        if previous != Some("if") {
            return err(line.at, "`else` comes right after an `if` and its body");
        }
        return Ok(("else", Vec::new()));
    }
    if let Some((effect, at)) = line.after("do") {
        if effect.is_empty() {
            return err(line.at, "`do` takes an effect");
        }
        let list = value(ValueKind::Array(vec![string(effect, at)]), at..line.end());
        return Ok(("do", vec![("effect", list)]));
    }
    if let Some(target) = line.text.strip_prefix("->") {
        let name = target.trim_start_matches([' ', '\t']);
        if !is_name(name) {
            return err(line.at, "a jump is `-> <node>` or `-> end`");
        }
        return Ok((
            "jump",
            vec![("target", string(name, line.end() - name.len()))],
        ));
    }
    if let Some((label, rest)) = line.text.split_once(':')
        && is_name(label)
    {
        let rest_at = line.at + label.len() + 1;
        let text = rest.trim_start_matches([' ', '\t']);
        let text_at = rest_at + rest.len() - text.len();
        let (text, tag) = split_tag(text, text_at)?;
        if text.is_empty() {
            return err(line.at, "a line has no text after its label");
        }
        let mut fields = vec![
            ("label", string(label, line.at)),
            ("text", string(text, text_at)),
        ];
        fields.extend(tag.map(|t| ("tag", t)));
        return Ok(("line", fields));
    }
    if HEADER.contains(&keyword(line)) {
        return err(
            line.at,
            format!(
                "`{}` belongs to a topic's header, before its body",
                keyword(line)
            ),
        );
    }
    err(
        line.at,
        "expected a line `<label>: <text>`, `choice`, `if`, `else`, `do`, or `->`",
    )
}

/// One `dialogue` entry: its `dialogue` line, `var` lines, topics, and nodes.
fn entry<'a>(p: &mut Parser<'a>, line: Line<'a>) -> Parse<Value> {
    let w = words(line.text, line.at);
    let (id, id_at, marker) = match w[..] {
        [(_, _), (id, at)] => (id, at, None),
        [(_, _), (id, at), (marker, m_at)] => (id, at, Some((marker, m_at))),
        _ => {
            return err(
                line.at,
                "an entry starts `dialogue <id>`, with an optional `replace`",
            );
        }
    };
    let mut fields = vec![("id", string(id, id_at))];
    match marker {
        None => {}
        Some(("replace", at)) => fields.push(("replace", boolean(true, at..at + 7))),
        Some(("patch", at)) => {
            return err(
                at,
                "the dialogue syntax has no patch marker: replace the entry with `dialogue <id> replace`, or add topics in an entry of your own",
            );
        }
        Some((_, at)) => return err(at, "after the entry ID comes only `replace`"),
    }
    let mut vars = Vec::new();
    while let Some(next) = p.peek().filter(|l| l.width == 0) {
        let Some((rest, at)) = next.after("var") else {
            break;
        };
        p.i += 1;
        let Some((name, default)) = rest.split_once('=') else {
            return err(next.at, "a variable is `var <name> = <default>`");
        };
        let name = name.trim_end_matches([' ', '\t']);
        let default_text = default.trim_matches([' ', '\t']);
        let lead = default.len() - default.trim_start_matches([' ', '\t']).len();
        let default_at = at + (rest.len() - default.len()) + lead;
        let v = literal(default_text, default_at)?;
        vars.push((name.to_owned(), at..at + name.len(), v));
    }
    if let Some(first) = p.peek().filter(|l| l.width > 0) {
        return err(first.at, "unexpected indentation");
    }
    if !vars.is_empty() {
        let span = vars[0].1.start..vars.last().map_or(0, |v| v.2.span.end);
        fields.push(("vars", value(ValueKind::Table(vars), span)));
    }
    let (mut topics, mut nodes) = (Vec::new(), Vec::new());
    while let Some(next) = p.peek() {
        match keyword(&next) {
            "topic" => {
                p.i += 1;
                topics.push(p.topic(next)?);
            }
            "node" => {
                p.i += 1;
                nodes.push(p.node(next)?);
            }
            "var" => {
                return err(
                    next.at,
                    "`var` lines come directly after the `dialogue` line",
                );
            }
            "dialogue" => break,
            _ => return err(next.at, "expected `topic`, `node`, or the next `dialogue`"),
        }
    }
    let end = p.lines[..p.i].last().map_or(line.end(), Line::end);
    if !topics.is_empty() {
        fields.push(("topics", value(ValueKind::Array(topics), line.at..end)));
    }
    if !nodes.is_empty() {
        fields.push(("nodes", value(ValueKind::Array(nodes), line.at..end)));
    }
    Ok(table(fields, line.at..end))
}

/// The entries of a file, as field trees.
fn entries(text: &str) -> Parse<Vec<Value>> {
    let mut p = Parser {
        lines: lines(text)?,
        i: 0,
    };
    let mut out = Vec::new();
    while let Some(line) = p.peek() {
        p.i += 1;
        if line.width > 0 {
            return err(line.at, "unexpected indentation");
        }
        if keyword(&line) != "dialogue" {
            return err(line.at, "expected `dialogue <id>`");
        }
        out.push(entry(&mut p, line)?);
    }
    Ok(out)
}

/// Whether a line's text, without its indentation and trailing blanks, is a taggable
/// element: `Some(true)` for a tagged one, `Some(false)` for an untagged one, and `None`
/// for any other line. A malformed tag counts as a tag.
pub(super) fn tag_state(content: &str) -> Option<bool> {
    let line = Line {
        width: 0,
        text: content,
        at: 0,
    };
    let taggable = line.after("menu").is_some()
        || line.after("choice").is_some()
        || content
            .split_once(':')
            .is_some_and(|(label, _)| is_name(label));
    taggable.then(|| !matches!(split_tag(content, 0), Ok((_, None))))
}

/// Parses a `.dlg` file into `dialogue` entries, each checked by stage 2. An untagged line,
/// choice, or menu is a warning, which cook mode and the mod cook reject.
pub(super) fn parse_dialogue(file: &str, text: &str, kinds: &KindRegistry) -> ParsedFile {
    let mut out = ParsedFile::default();
    match entries(text) {
        Ok(list) => {
            let lines = LineIndex::new(text);
            for v in list {
                let id = v
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                for (what, at, tag) in super::tags::taggables(&v) {
                    if tag.is_none() {
                        out.warnings.push(ContentError {
                            location: ContentLocation::new(file, lines.position(text, at), &id),
                            message: format!(
                                "the {what} has no line tag, so it can't be translated or voiced; the tagging command gives it one"
                            ),
                        });
                    }
                }
                check_parsed(file, text, kinds, DIALOGUE_KIND, v, &mut out);
            }
        }
        Err(e) => {
            let position = LineIndex::new(text).position(text, e.at);
            out.errors.push(ContentError {
                location: ContentLocation::new(file, position, ""),
                message: format!("syntax error: {}", e.message),
            });
        }
    }
    out
}
