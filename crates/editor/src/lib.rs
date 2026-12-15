//! Edit mode (ENG-EDIT): the engine's editor. So far, how edits reach source files: commits
//! written at once and all or nothing, rewriting only the entries they edit, the undo
//! history, renames, patches of entries from other content roots, the dialogue text pane,
//! the inspector with its field widgets, the character view with its routine timeline and
//! topics, the item view, the scenery scatter brush, the viewport's move handle, and the
//! panels a game adds, all drawn with egui (ADR-0029).

mod error;
mod foreign;
mod inspector;
mod pane;
mod panel;
mod rename;
mod rewrite;
mod scatter;
mod sources;
mod state;
mod topics;
mod viewport;
mod views;

/// The egui version the editor draws with, for panels and the viewport (ADR-0029).
pub use egui;
pub use error::EditError;
pub use foreign::{Access, Confirm, Foreign, Removal, Roots};
pub use inspector::{Control, FieldView, FieldWidget, FieldWidgets, Inspected, Inspector, Target};
pub use pane::{PANE_COMMIT_DELAY, PaneCommit, Template, TextPane};
pub use panel::{EditorFrame, Edits, Panel, Panels, editor_context, editor_frame};
pub use rename::{
    Reference, RenameError, RenameIndex, RenamePlan, Renamed, RootFiles, SettingChange,
};
pub use rewrite::{EntryKey, EntryOp, EntryRange, apply, entry_ranges, float_text};
pub use scatter::{Ground, ScatterItem, Stroke, erase_commit, fresh_seed, scatter, scatter_commit};
pub use sources::{Commit, FileStep, HISTORY_LIMIT, ReloadBatch, Sources, Step};
pub use state::EditorState;
pub use topics::{OfferedTopic, offered_topics};
pub use viewport::{GRID, HANDLE_LENGTH, HANDLE_PICK, HandleDrag, MoveHandle, ViewportCamera};
pub use views::{CharacterView, Held, ItemUse, ItemView, TIMELINE_SNAP, item_uses};
