//! The text pane of the quest and dialogue workspace (ENG-EDIT, Quest and dialogue
//! workspace): its content is the file's, a commit writes it whole, and a commit is refused
//! when the file changed on disk since the pane read it. Also the templates its commands
//! insert at the caret.

use std::time::{Duration, Instant};

use crate::{Commit, EditError, ReloadBatch, Sources};

/// How long after the last keystroke the pane commits.
pub const PANE_COMMIT_DELAY: Duration = Duration::from_millis(500);

/// What a pane's commit did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneCommit {
    /// The pane's text is the file's already; nothing was written.
    Unchanged,
    /// The text was written as one history step; the reload batch to hand to hot reload.
    Written(ReloadBatch),
    /// The file changed on disk since the pane read it, so nothing was written. The pane
    /// offers `reload` and `overwrite`, and commits nothing until one of them is chosen.
    Conflict,
}

/// A template a workspace command inserts at the caret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Template {
    /// A new dialogue entry.
    Dialogue { id: String },
    /// A topic offered for a character entry.
    Topic { id: String, character: String },
    /// A node, a jump target.
    Node { id: String },
    /// A choice, indented like the line at the caret.
    Choice,
}

/// The text pane on one dialogue file of the target root.
#[derive(Debug, Clone)]
pub struct TextPane {
    file: String,
    /// The file content the pane was opened, reloaded, or last committed from.
    base: String,
    text: String,
    /// A byte offset into `text`, on a character boundary.
    caret: usize,
    /// When the last keystroke not yet committed was made.
    last_key: Option<Instant>,
    conflict: bool,
}

impl TextPane {
    /// Opens a file of the target root. Refused if it doesn't exist.
    pub fn open(sources: &Sources, file: &str) -> Result<Self, EditError> {
        let base = existing(sources, file)?;
        Ok(Self {
            file: file.to_owned(),
            text: base.clone(),
            base,
            caret: 0,
            last_key: None,
            conflict: false,
        })
    }

    /// The file, relative to the target root.
    pub fn file(&self) -> &str {
        &self.file
    }

    /// The pane's text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The caret, as a byte offset into the text.
    pub fn caret(&self) -> usize {
        self.caret
    }

    /// Moves the caret, to the character boundary at or before `at`.
    pub fn set_caret(&mut self, at: usize) {
        self.caret = floor_boundary(&self.text, at);
    }

    /// Whether the text differs from the file content the pane last read or wrote.
    pub fn is_dirty(&self) -> bool {
        self.text != self.base
    }

    /// Whether a commit was refused because the file changed on disk.
    pub fn conflict(&self) -> bool {
        self.conflict
    }

    /// Replaces the text with the pane's edited text, as one keystroke at `now`.
    pub fn edit(&mut self, text: String, caret: usize, now: Instant) {
        self.text = text;
        self.set_caret(caret);
        self.last_key = Some(now);
    }

    /// Types text at the caret, as one keystroke at `now`.
    pub fn type_str(&mut self, s: &str, now: Instant) {
        self.text.insert_str(self.caret, s);
        self.caret += s.len();
        self.last_key = Some(now);
    }

    /// Inserts a template at the caret, as one keystroke at `now`. A template of whole
    /// blocks starts at the next line start if the caret is inside a line. The caret ends
    /// after the template.
    pub fn insert(&mut self, template: &Template, now: Instant) {
        let (at, text) = template_at(&self.text, self.caret, template);
        self.text.insert_str(at, &text);
        self.caret = at + text.len();
        self.last_key = Some(now);
    }

    /// Commits if `PANE_COMMIT_DELAY` has passed since the last keystroke; `None` if not.
    pub fn tick(
        &mut self,
        sources: &mut Sources,
        now: Instant,
    ) -> Result<Option<PaneCommit>, EditError> {
        let due = self
            .last_key
            .is_some_and(|t| now.saturating_duration_since(t) >= PANE_COMMIT_DELAY);
        if !due || self.conflict {
            return Ok(None);
        }
        self.commit(sources).map(Some)
    }

    /// Commits the text, as when the pane loses focus: written whole, as one history step,
    /// unless the file changed on disk since the pane read it.
    pub fn commit(&mut self, sources: &mut Sources) -> Result<PaneCommit, EditError> {
        if self.conflict {
            return Ok(PaneCommit::Conflict);
        }
        self.last_key = None;
        if !self.is_dirty() {
            return Ok(PaneCommit::Unchanged);
        }
        let commit = self.whole(&self.base);
        match sources.commit(&commit) {
            Ok(batch) => {
                self.base.clone_from(&self.text);
                Ok(PaneCommit::Written(batch))
            }
            Err(EditError::Changed { file }) if file == self.file => {
                self.conflict = true;
                Ok(PaneCommit::Conflict)
            }
            Err(e) => Err(e),
        }
    }

    /// Reads the file again, dropping the pane's own changes.
    pub fn reload(&mut self, sources: &Sources) -> Result<(), EditError> {
        self.base = existing(sources, &self.file)?;
        self.text.clone_from(&self.base);
        self.set_caret(self.caret);
        self.last_key = None;
        self.conflict = false;
        Ok(())
    }

    /// Commits the pane's text over the file as it is on disk now, as a new history step.
    pub fn overwrite(&mut self, sources: &mut Sources) -> Result<PaneCommit, EditError> {
        let disk = existing(sources, &self.file)?;
        let batch = sources.commit(&self.whole(&disk))?;
        self.base.clone_from(&self.text);
        self.last_key = None;
        self.conflict = false;
        Ok(if batch.is_empty() {
            PaneCommit::Unchanged
        } else {
            PaneCommit::Written(batch)
        })
    }

    /// Follows the file after another commit, an undo, or a hand edit changed it: a pane
    /// without changes of its own reloads. Returns whether it did.
    pub fn refresh(&mut self, sources: &Sources) -> Result<bool, EditError> {
        if self.is_dirty() || self.conflict {
            return Ok(false);
        }
        let disk = existing(sources, &self.file)?;
        if disk == self.base {
            return Ok(false);
        }
        self.reload(sources)?;
        Ok(true)
    }

    /// The commit writing the text whole over `before`.
    fn whole(&self, before: &str) -> Commit {
        Commit::new(&format!("edit `{}`", self.file)).replace(
            &self.file,
            before,
            vec![(0..before.len(), self.text.clone())],
        )
    }
}

fn existing(sources: &Sources, file: &str) -> Result<String, EditError> {
    sources.read(file)?.ok_or_else(|| EditError::Invalid {
        file: file.to_owned(),
        message: "the file doesn't exist".to_owned(),
    })
}

fn floor_boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// One indentation step of a dialogue file: the indentation of its first indented line,
/// or two spaces.
fn indent_unit(text: &str) -> String {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| &l[..l.len() - l.trim_start().len()])
        .find(|i| !i.is_empty())
        .unwrap_or("  ")
        .to_owned()
}

/// Where a template goes for a caret, and its text.
fn template_at(text: &str, caret: usize, template: &Template) -> (usize, String) {
    let caret = floor_boundary(text, caret);
    let line_start = text[..caret].rfind('\n').map_or(0, |i| i + 1);
    // A template of whole lines starts at a line start.
    let (at, lead) = if text[line_start..caret].trim().is_empty() {
        (line_start, "")
    } else {
        match text[caret..].find('\n') {
            Some(i) => (caret + i + 1, ""),
            None => (text.len(), "\n"),
        }
    };
    let u = indent_unit(text);
    let body = match template {
        Template::Dialogue { id } => format!("dialogue {id}\n"),
        Template::Topic { id, character } => {
            format!("topic {id} for {character}\n{u}menu \"New topic\"\n\n{u}speaker: New line.\n")
        }
        Template::Node { id } => format!("node {id}\n{u}speaker: New line.\n{u}-> end\n"),
        Template::Choice => {
            // The indentation of the last non-blank line above, the caret's own line if
            // it isn't blank.
            let d = text[..at]
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .map_or(u.as_str(), |l| &l[..l.len() - l.trim_start().len()]);
            let d = if d.is_empty() { u.as_str() } else { d };
            format!("{d}choice \"New choice\"\n{d}{u}speaker: New line.\n")
        }
    };
    // Blocks stand apart from the text above them by a blank line.
    let block = !matches!(template, Template::Choice);
    let above = text[..at].trim_end_matches('\n');
    let blank = if block && !above.is_empty() && !text[..at].ends_with("\n\n") {
        "\n"
    } else {
        ""
    };
    (at, format!("{lead}{blank}{body}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_topic_inside_a_line_goes_to_the_next_line_after_a_blank_line() {
        let text = "dialogue d\n\ttopic_x\nnode n\n";
        let (at, t) = template_at(
            text,
            3,
            &Template::Topic {
                id: "t".into(),
                character: "smith".into(),
            },
        );
        assert_eq!(at, 11);
        assert_eq!(
            t,
            "\ntopic t for smith\n\tmenu \"New topic\"\n\n\tspeaker: New line.\n"
        );
    }

    #[test]
    fn a_choice_takes_the_indentation_of_the_line_above() {
        let text = "topic t for s\n    menu \"m\"\n    speaker: hi\n";
        let (at, t) = template_at(text, text.len(), &Template::Choice);
        assert_eq!(at, text.len());
        assert_eq!(t, "    choice \"New choice\"\n        speaker: New line.\n");
    }

    #[test]
    fn a_template_at_the_end_of_a_file_without_a_newline_starts_one() {
        let (at, t) = template_at("dialogue d", 10, &Template::Node { id: "n".into() });
        assert_eq!(at, 10);
        assert_eq!(t, "\n\nnode n\n  speaker: New line.\n  -> end\n");
    }
}
