//! Edit mode (ENG-EDIT): the engine's editor. So far, how edits reach source files: commits
//! written at once and all or nothing, rewriting only the entries they edit, the undo
//! history, renames, patches of entries from other content roots, the dialogue text pane,
//! and the topics the character view lists.

mod error;
mod foreign;
mod pane;
mod rename;
mod rewrite;
mod sources;
mod state;
mod topics;

pub use error::EditError;
pub use foreign::{Access, Confirm, Foreign, Removal, Roots};
pub use pane::{PANE_COMMIT_DELAY, PaneCommit, Template, TextPane};
pub use rename::{
    Reference, RenameError, RenameIndex, RenamePlan, Renamed, RootFiles, SettingChange,
};
pub use rewrite::{EntryKey, EntryOp, EntryRange, apply, entry_ranges, float_text};
pub use sources::{Commit, FileStep, HISTORY_LIMIT, ReloadBatch, Sources, Step};
pub use state::EditorState;
pub use topics::{OfferedTopic, offered_topics};
