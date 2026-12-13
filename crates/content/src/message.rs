//! Messages: the subset of ICU MessageFormat 1 that ENG-LOC accepts (Message syntax;
//! ADR-0030), parsed once into parts and formatted in a language. A message without plurals
//! or selects is a list of text and placeholders, so formatting it is a copy.

use std::collections::HashSet;

use crate::language::{LanguageRules, Number, PluralCategory};

/// How deep plurals and selects nest.
pub const MAX_NESTING: usize = 4;

/// Invalid message syntax: what is wrong, at a byte offset into the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageError {
    /// Byte offset into the message text.
    pub at: usize,
    /// What is wrong.
    pub message: String,
}

/// A parsed message.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Message {
    parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq)]
enum Part {
    Text(String),
    Value {
        name: String,
        at: usize,
    },
    /// `#` in a plural's form: the plural's number.
    Number,
    Plural {
        name: String,
        at: usize,
        forms: Vec<PluralForm>,
    },
    Select {
        name: String,
        at: usize,
        forms: Vec<SelectForm>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum PluralKey {
    Exact(f64),
    Category(PluralCategory),
}

#[derive(Debug, Clone, PartialEq)]
struct PluralForm {
    key: PluralKey,
    at: usize,
    message: Message,
}

#[derive(Debug, Clone, PartialEq)]
struct SelectForm {
    key: String,
    message: Message,
}

/// A value a message reads, passed by its caller or a message global.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Arg<'a> {
    Number(Number),
    Text(&'a str),
}

/// The values a message is formatted with, by name.
pub trait Values {
    /// The value of a name, if there is one.
    fn get(&self, name: &str) -> Option<Arg<'_>>;
}

/// No values.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoValues;

impl Values for NoValues {
    fn get(&self, _: &str) -> Option<Arg<'_>> {
        None
    }
}

impl Values for [(&str, Arg<'_>)] {
    fn get(&self, name: &str) -> Option<Arg<'_>> {
        self.iter().find(|(n, _)| *n == name).map(|(_, a)| *a)
    }
}

impl<const N: usize> Values for [(&str, Arg<'_>); N] {
    fn get(&self, name: &str) -> Option<Arg<'_>> {
        Values::get(self.as_slice(), name)
    }
}

impl Values for Vec<(&str, Arg<'_>)> {
    fn get(&self, name: &str) -> Option<Arg<'_>> {
        Values::get(self.as_slice(), name)
    }
}

/// What was wrong with a value a message reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueProblem {
    /// Neither passed nor a message global.
    Missing,
    /// A plural's value is text.
    NotANumber,
    /// A float that isn't finite.
    NotFinite,
}

/// Parses a message. Anything outside the accepted subset is an error at its position.
pub fn parse_message(text: &str) -> Result<Message, MessageError> {
    let mut p = Parser { text, pos: 0 };
    p.message(0, Within::Top)
}

impl Message {
    /// The heap memory the message holds, in bytes, for the memory report.
    pub fn heap_bytes(&self) -> usize {
        let parts = self.parts.capacity() * std::mem::size_of::<Part>();
        parts
            + self
                .parts
                .iter()
                .map(|part| match part {
                    Part::Text(text) => text.capacity(),
                    Part::Number => 0,
                    Part::Value { name, .. } => name.capacity(),
                    Part::Plural { name, forms, .. } => {
                        name.capacity()
                            + forms.capacity() * std::mem::size_of::<PluralForm>()
                            + forms.iter().map(|f| f.message.heap_bytes()).sum::<usize>()
                    }
                    Part::Select { name, forms, .. } => {
                        name.capacity()
                            + forms.capacity() * std::mem::size_of::<SelectForm>()
                            + forms
                                .iter()
                                .map(|f| f.key.capacity() + f.message.heap_bytes())
                                .sum::<usize>()
                    }
                })
                .sum::<usize>()
    }

    /// The names the message reads, with the byte offset of each use.
    pub fn names(&self) -> Vec<(&str, usize)> {
        let mut out = Vec::new();
        self.collect_names(&mut out);
        out
    }

    fn collect_names<'a>(&'a self, out: &mut Vec<(&'a str, usize)>) {
        for part in &self.parts {
            match part {
                Part::Text(_) | Part::Number => {}
                Part::Value { name, at } => out.push((name, *at)),
                Part::Plural { name, at, forms } => {
                    out.push((name, *at));
                    forms.iter().for_each(|f| f.message.collect_names(out));
                }
                Part::Select { name, at, forms } => {
                    out.push((name, *at));
                    forms.iter().for_each(|f| f.message.collect_names(out));
                }
            }
        }
    }

    /// The plural categories the message's plurals name, with the byte offset of each.
    pub fn plural_categories(&self) -> Vec<(PluralCategory, usize)> {
        let mut out = Vec::new();
        self.collect_categories(&mut out);
        out
    }

    fn collect_categories(&self, out: &mut Vec<(PluralCategory, usize)>) {
        for part in &self.parts {
            match part {
                Part::Plural { forms, .. } => {
                    for f in forms {
                        if let PluralKey::Category(c) = f.key {
                            out.push((c, f.at));
                        }
                        f.message.collect_categories(out);
                    }
                }
                Part::Select { forms, .. } => {
                    forms.iter().for_each(|f| f.message.collect_categories(out));
                }
                Part::Text(_) | Part::Value { .. } | Part::Number => {}
            }
        }
    }

    /// Writes the message in a language. Passed values come before message globals. A
    /// missing value shows as its placeholder, such as `{count}`, and a plural or select
    /// without its value takes its `other` form; each problem is reported to `problem`.
    pub fn format(
        &self,
        rules: &LanguageRules,
        passed: &dyn Values,
        globals: &dyn Values,
        out: &mut String,
        problem: &mut dyn FnMut(&str, ValueProblem),
    ) {
        let cx = Cx {
            rules,
            passed,
            globals,
        };
        self.write(&cx, None, out, problem);
    }

    fn write(
        &self,
        cx: &Cx<'_>,
        plural: Option<(&str, Option<Number>)>,
        out: &mut String,
        problem: &mut dyn FnMut(&str, ValueProblem),
    ) {
        for part in &self.parts {
            match part {
                Part::Text(t) => out.push_str(t),
                Part::Value { name, .. } => match cx.get(name) {
                    Some(Arg::Text(t)) => out.push_str(t),
                    Some(Arg::Number(n)) => {
                        if !cx.rules.write_number(n, out) {
                            placeholder(name, out);
                            problem(name, ValueProblem::NotFinite);
                        }
                    }
                    None => {
                        placeholder(name, out);
                        problem(name, ValueProblem::Missing);
                    }
                },
                Part::Number => match plural {
                    Some((_, Some(n))) => {
                        // A non-finite number was reported when the plural read it.
                        if !cx.rules.write_number(n, out) {
                            out.push('#');
                        }
                    }
                    Some((name, None)) => placeholder(name, out),
                    None => out.push('#'),
                },
                Part::Plural { name, forms, .. } => {
                    let n = match cx.get(name) {
                        Some(Arg::Number(n)) => {
                            if n.as_f64().is_finite() {
                                Some(n)
                            } else {
                                problem(name, ValueProblem::NotFinite);
                                None
                            }
                        }
                        Some(Arg::Text(_)) => {
                            problem(name, ValueProblem::NotANumber);
                            None
                        }
                        None => {
                            problem(name, ValueProblem::Missing);
                            None
                        }
                    };
                    let form = n.and_then(|n| pick_plural(forms, n, cx.rules));
                    let form = form.or_else(|| {
                        forms
                            .iter()
                            .find(|f| f.key == PluralKey::Category(PluralCategory::Other))
                    });
                    if let Some(f) = form {
                        f.message.write(cx, Some((name, n)), out, problem);
                    }
                }
                Part::Select { name, forms, .. } => {
                    let key = match cx.get(name) {
                        Some(Arg::Text(t)) => Some(t),
                        // A select picks by name; a number has none, so it takes `other`.
                        Some(Arg::Number(_)) => None,
                        None => {
                            problem(name, ValueProblem::Missing);
                            None
                        }
                    };
                    let form = key
                        .and_then(|k| forms.iter().find(|f| f.key == k))
                        .or_else(|| forms.iter().find(|f| f.key == "other"));
                    if let Some(f) = form {
                        f.message.write(cx, None, out, problem);
                    }
                }
            }
        }
    }
}

fn placeholder(name: &str, out: &mut String) {
    out.push('{');
    out.push_str(name);
    out.push('}');
}

/// An exact match first, then the number's category.
fn pick_plural<'a>(
    forms: &'a [PluralForm],
    n: Number,
    rules: &LanguageRules,
) -> Option<&'a PluralForm> {
    let exact = n.as_f64();
    forms
        .iter()
        .find(|f| f.key == PluralKey::Exact(exact))
        .or_else(|| {
            let c = rules.category(n);
            forms.iter().find(|f| f.key == PluralKey::Category(c))
        })
}

struct Cx<'a> {
    rules: &'a LanguageRules,
    passed: &'a dyn Values,
    globals: &'a dyn Values,
}

impl Cx<'_> {
    fn get(&self, name: &str) -> Option<Arg<'_>> {
        self.passed.get(name).or_else(|| self.globals.get(name))
    }
}

/// Formats messages in one language, logging each problem with a value once per key and
/// value (ENG-LOC, Failures). The record of what was logged survives a language change.
#[derive(Debug)]
pub struct MessageFormatter {
    rules: LanguageRules,
    reported: HashSet<(String, String)>,
}

impl MessageFormatter {
    /// A formatter for a language.
    pub fn new(rules: LanguageRules) -> Self {
        Self {
            rules,
            reported: HashSet::new(),
        }
    }

    /// The current language's rules.
    pub fn rules(&self) -> &LanguageRules {
        &self.rules
    }

    /// Changes the language.
    pub fn set_rules(&mut self, rules: LanguageRules) {
        self.rules = rules;
    }

    /// Appends the message named `key`, formatted in the current language, to `out`.
    pub fn format_into(
        &mut self,
        key: &str,
        message: &Message,
        passed: &dyn Values,
        globals: &dyn Values,
        out: &mut String,
    ) {
        report(
            &mut self.reported,
            &self.rules,
            key,
            message,
            passed,
            globals,
            out,
        );
    }

    /// Appends the message named `key`, formatted in another language, such as a
    /// translation's, to `out`; problems are logged once per key and value as before.
    pub fn format_with(
        &mut self,
        rules: &LanguageRules,
        key: &str,
        message: &Message,
        passed: &dyn Values,
        globals: &dyn Values,
        out: &mut String,
    ) {
        report(
            &mut self.reported,
            rules,
            key,
            message,
            passed,
            globals,
            out,
        );
    }

    /// The message named `key`, formatted in the current language.
    pub fn format(
        &mut self,
        key: &str,
        message: &Message,
        passed: &dyn Values,
        globals: &dyn Values,
    ) -> String {
        let mut out = String::new();
        self.format_into(key, message, passed, globals, &mut out);
        out
    }
}

/// Formats a message in a language, logging each problem with a value once per key and
/// value in `reported`.
fn report(
    reported: &mut HashSet<(String, String)>,
    rules: &LanguageRules,
    key: &str,
    message: &Message,
    passed: &dyn Values,
    globals: &dyn Values,
    out: &mut String,
) {
    message.format(rules, passed, globals, out, &mut |name, problem| {
        if reported.contains(&(key.to_owned(), name.to_owned())) {
            return;
        }
        reported.insert((key.to_owned(), name.to_owned()));
        let what = match problem {
            ValueProblem::Missing => "isn't passed",
            ValueProblem::NotANumber => "isn't a number",
            ValueProblem::NotFinite => "isn't a finite number",
        };
        log::error!("the message `{key}` reads the value `{name}`, which {what}");
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Within {
    Top,
    Plural,
    Select,
}

struct Parser<'a> {
    text: &'a str,
    pos: usize,
}

/// ICU's Pattern_White_Space, which may surround names, commas, and keys.
fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{0B}'
            | '\u{0C}'
            | '\r'
            | ' '
            | '\u{85}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{2028}'
            | '\u{2029}'
    )
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.text[self.pos..].chars().next()
    }

    fn skip_space(&mut self) {
        while let Some(c) = self.peek().filter(|c| is_space(*c)) {
            self.pos += c.len_utf8();
        }
    }

    fn word(&mut self) -> &str {
        let start = self.pos;
        while let Some(c) = self.peek().filter(|c| is_word(*c)) {
            self.pos += c.len_utf8();
        }
        &self.text[start..self.pos]
    }

    fn error<T>(&self, at: usize, message: impl Into<String>) -> Result<T, MessageError> {
        Err(MessageError {
            at,
            message: message.into(),
        })
    }

    /// Text and arguments up to the end of the text or, inside a form, its closing `}`,
    /// which is left for the caller.
    fn message(&mut self, depth: usize, within: Within) -> Result<Message, MessageError> {
        let mut parts = Vec::new();
        let mut text = String::new();
        let flush = |text: &mut String, parts: &mut Vec<Part>| {
            if !text.is_empty() {
                parts.push(Part::Text(std::mem::take(text)));
            }
        };
        while let Some(c) = self.peek() {
            match c {
                '\'' => self.apostrophe(&mut text, within),
                '#' if within == Within::Plural => {
                    flush(&mut text, &mut parts);
                    parts.push(Part::Number);
                    self.pos += 1;
                }
                '{' => {
                    flush(&mut text, &mut parts);
                    parts.push(self.argument(depth)?);
                }
                // A `}` at the top level is text, as in ICU.
                '}' if within != Within::Top => break,
                _ => {
                    text.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
        flush(&mut text, &mut parts);
        Ok(Message { parts })
    }

    /// ICU's "double optional" apostrophe: `''` is one apostrophe, and `'` quotes only
    /// before `{`, `}`, or, in a plural's form, `#`; any other `'` is itself.
    fn apostrophe(&mut self, text: &mut String, within: Within) {
        self.pos += 1;
        match self.peek() {
            Some('\'') => {
                text.push('\'');
                self.pos += 1;
            }
            Some('{' | '}') => self.quoted(text),
            Some('#') if within == Within::Plural => self.quoted(text),
            _ => text.push('\''),
        }
    }

    /// Quoted text after its opening `'`, up to the closing one or the end of the text.
    fn quoted(&mut self, text: &mut String) {
        while let Some(c) = self.peek() {
            self.pos += c.len_utf8();
            if c != '\'' {
                text.push(c);
            } else if self.peek() == Some('\'') {
                text.push('\'');
                self.pos += 1;
            } else {
                return;
            }
        }
    }

    /// An argument from its `{`: a placeholder, a plural, or a select.
    fn argument(&mut self, depth: usize) -> Result<Part, MessageError> {
        let open = self.pos;
        self.pos += 1;
        self.skip_space();
        let at = self.pos;
        let name = self.word().to_owned();
        if name.is_empty() {
            return self.error(self.pos, "expected a value name after `{`");
        }
        self.skip_space();
        match self.peek() {
            Some('}') => {
                self.pos += 1;
                return Ok(Part::Value { name, at });
            }
            Some(',') => self.pos += 1,
            Some(_) => return self.error(self.pos, "expected `,` or `}` after the value name"),
            None => return self.error(open, "this `{` isn't closed"),
        }
        self.skip_space();
        let type_at = self.pos;
        let ty = self.word().to_owned();
        let within = match ty.as_str() {
            "plural" => Within::Plural,
            "select" => Within::Select,
            "" => return self.error(type_at, "expected `plural` or `select`"),
            _ => {
                return self.error(
                    type_at,
                    format!("`{ty}` isn't accepted: only `plural` and `select` are"),
                );
            }
        };
        if depth >= MAX_NESTING {
            return self.error(
                open,
                format!("plurals and selects nest at most {MAX_NESTING} levels deep"),
            );
        }
        self.skip_space();
        match self.peek() {
            Some(',') => self.pos += 1,
            Some(_) => return self.error(self.pos, format!("expected `,` after `{ty}`")),
            None => return self.error(open, "this `{` isn't closed"),
        }
        if within == Within::Plural {
            let forms = self.plural_forms(open, depth)?;
            Ok(Part::Plural { name, at, forms })
        } else {
            let forms = self.select_forms(open, depth)?;
            Ok(Part::Select { name, at, forms })
        }
    }

    /// One form's `{message}`, from its `{` through its `}`.
    fn form(&mut self, depth: usize, within: Within) -> Result<Message, MessageError> {
        self.skip_space();
        if self.peek() != Some('{') {
            return self.error(self.pos, "expected `{` to start the form's text");
        }
        let open = self.pos;
        self.pos += 1;
        let message = self.message(depth + 1, within)?;
        if self.peek() != Some('}') {
            return self.error(open, "this form's `{` isn't closed");
        }
        self.pos += 1;
        Ok(message)
    }

    fn plural_forms(&mut self, open: usize, depth: usize) -> Result<Vec<PluralForm>, MessageError> {
        let mut forms: Vec<PluralForm> = Vec::new();
        loop {
            self.skip_space();
            let at = self.pos;
            let key = match self.peek() {
                Some('}') => {
                    self.pos += 1;
                    break;
                }
                None => return self.error(open, "this `{` isn't closed"),
                Some('=') => {
                    self.pos += 1;
                    let start = self.pos;
                    if self.peek() == Some('-') {
                        self.pos += 1;
                    }
                    while self.peek().is_some_and(|c| c.is_ascii_digit() || c == '.') {
                        self.pos += 1;
                    }
                    match self.text[start..self.pos].parse::<f64>() {
                        Ok(n) => PluralKey::Exact(n),
                        Err(_) => return self.error(start, "expected a number after `=`"),
                    }
                }
                Some(_) => {
                    let word = self.word().to_owned();
                    match PluralCategory::from_name(&word) {
                        Some(c) => PluralKey::Category(c),
                        None if word == "offset" => {
                            return self.error(at, "`offset` isn't accepted");
                        }
                        None if word.is_empty() => {
                            return self
                                .error(at, "expected a plural category or `=` and a number");
                        }
                        None => {
                            return self
                                .error(at, format!("`{word}` isn't a CLDR plural category"));
                        }
                    }
                }
            };
            if forms.iter().any(|f| f.key == key) {
                return self.error(at, "this form is given twice");
            }
            let message = self.form(depth, Within::Plural)?;
            forms.push(PluralForm { key, at, message });
        }
        if !forms
            .iter()
            .any(|f| f.key == PluralKey::Category(PluralCategory::Other))
        {
            return self.error(open, "a plural needs an `other` form");
        }
        Ok(forms)
    }

    fn select_forms(&mut self, open: usize, depth: usize) -> Result<Vec<SelectForm>, MessageError> {
        let mut forms: Vec<SelectForm> = Vec::new();
        loop {
            self.skip_space();
            let at = self.pos;
            match self.peek() {
                Some('}') => {
                    self.pos += 1;
                    break;
                }
                None => return self.error(open, "this `{` isn't closed"),
                Some(_) => {}
            }
            let key = self.word().to_owned();
            if key.is_empty() {
                return self.error(at, "expected a form name");
            }
            if forms.iter().any(|f| f.key == key) {
                return self.error(at, format!("the form `{key}` is given twice"));
            }
            let message = self.form(depth, Within::Select)?;
            forms.push(SelectForm { key, message });
        }
        if !forms.iter().any(|f| f.key == "other") {
            return self.error(open, "a select needs an `other` form");
        }
        Ok(forms)
    }
}

#[cfg(test)]
mod tests;
