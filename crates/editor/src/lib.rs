//! Edit mode (ENG-EDIT): the engine's editor. So far, how edits reach source files: commits
//! written at once and all or nothing, rewriting only the entries they edit, the undo
//! history, renames, patches of entries from other content roots, the dialogue text pane,
//! the inspector with its field widgets, the character view with its routine timeline and
//! topics, the item view, the scenery scatter brush, the terrain sculpting strokes, the
//! viewport's move handle, and the panels a game adds, all drawn with egui (ADR-0029).

mod error;
mod foreign;
mod image;
mod inspector;
mod pane;
mod panel;
mod rename;
mod rewrite;
mod scatter;
mod sources;
mod state;
mod terrain;
mod topics;
mod viewport;
mod views;

/// The egui version the editor draws with, for panels and the viewport (ADR-0029).
pub use egui;
pub use error::EditError;
pub use foreign::{Access, Confirm, Foreign, Removal, Roots};
pub use image::{ImageKind, ImageRect};
pub use inspector::{Control, FieldView, FieldWidget, FieldWidgets, Inspected, Inspector, Target};
/// The sculpting brush and tools a terrain stroke takes (ENG-EDIT, Terrain sculpt and paint).
pub use mudwright_terrain::{Brush, Falloff, HeightPatch, HolePatch, Sculpt, Terrain, WeightPatch};
pub use pane::{PANE_COMMIT_DELAY, PaneCommit, Template, TextPane};
pub use panel::{EditorFrame, Edits, Panel, Panels, editor_context, editor_frame};
pub use rename::{
    Reference, RenameError, RenameIndex, RenamePlan, Renamed, RootFiles, SettingChange,
};
pub use rewrite::{EntryKey, EntryOp, EntryRange, apply, entry_ranges, float_text};
pub use scatter::{Ground, ScatterItem, Stroke, erase_commit, fresh_seed, scatter, scatter_commit};
pub use sources::{
    Commit, CreatedImage, FileStep, HISTORY_LIMIT, ImageStep, ReloadBatch, Sources, Step,
};
pub use state::EditorState;
pub use terrain::{
    Heightmap, height_patch, height_rect, heightmap_file, hole_mask_file, hole_stroke,
    paint_stroke, sculpt_stroke, terrain_file, weight_image_files, weight_patch,
};
pub use topics::{OfferedTopic, offered_topics};
pub use viewport::{GRID, HANDLE_LENGTH, HANDLE_PICK, HandleDrag, MoveHandle, ViewportCamera};
pub use views::{CharacterView, Held, ItemUse, ItemView, TIMELINE_SNAP, item_uses};
