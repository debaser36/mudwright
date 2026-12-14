//! The editor's errors: each names the file it is about (ENG-EDIT, Failures).

use std::fmt;

use mudwright_core::{Classify, Severity};

/// Why a commit, an undo, or a redo changed nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    /// Reading or writing a file failed; no file was changed.
    Io { file: String, message: String },
    /// The commit would change text outside the entries it edits, so nothing was written
    /// (ENG-EDIT, Rewriting sources).
    Reformat { file: String },
    /// The file isn't valid TOML, so no commit can apply to it.
    Syntax { file: String, message: String },
    /// The commit doesn't fit the file: a missing entry, a field path through a value that
    /// isn't a table, or a value content can't hold.
    Invalid { file: String, message: String },
    /// The file name would lead outside the target root (ENG-EDIT, Content roots).
    OutsideRoot { file: String },
    /// The file changed since the history step, so the step can't be undone or redone.
    Changed { file: String },
    /// The history holds no step to undo.
    NothingToUndo,
    /// The history holds no step to redo.
    NothingToRedo,
}

impl EditError {
    /// The file the error is about, if any.
    pub fn file(&self) -> Option<&str> {
        match self {
            Self::Io { file, .. }
            | Self::Reformat { file }
            | Self::Syntax { file, .. }
            | Self::Invalid { file, .. }
            | Self::OutsideRoot { file }
            | Self::Changed { file } => Some(file),
            Self::NothingToUndo | Self::NothingToRedo => None,
        }
    }
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { file, message } => write!(f, "`{file}`: {message}"),
            Self::Reformat { file } => write!(
                f,
                "`{file}`: the commit would change text outside the entries it edits; \
                 tidy the file's layout in the text pane once"
            ),
            Self::Syntax { file, message } => write!(f, "`{file}` isn't valid TOML: {message}"),
            Self::Invalid { file, message } => write!(f, "`{file}`: {message}"),
            Self::OutsideRoot { file } => {
                write!(f, "`{file}` isn't a file name inside the target root")
            }
            Self::Changed { file } => write!(
                f,
                "`{file}` changed since this step, so it can't be undone or redone; \
                 discard the history up to it to go on"
            ),
            Self::NothingToUndo => f.write_str("nothing left to undo"),
            Self::NothingToRedo => f.write_str("nothing to redo"),
        }
    }
}

impl std::error::Error for EditError {}

impl Classify for EditError {
    fn severity(&self) -> Severity {
        Severity::Recoverable
    }
}
