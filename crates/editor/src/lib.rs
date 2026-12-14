//! Edit mode (ENG-EDIT): the engine's editor. So far, how edits reach source files: commits
//! written at once and all or nothing, rewriting only the entries they edit, and the undo
//! history.

mod error;
mod rewrite;
mod sources;
mod state;

pub use error::EditError;
pub use rewrite::{EntryKey, EntryOp, EntryRange, apply, entry_ranges, float_text};
pub use sources::{Commit, FileStep, HISTORY_LIMIT, ReloadBatch, Sources, Step};
pub use state::EditorState;
