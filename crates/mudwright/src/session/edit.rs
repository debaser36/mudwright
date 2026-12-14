//! The session's side of edit mode (ENG-EDIT, The edit-mode world; Edits reach sources on
//! commit): the world to edit, the editor's camera and clock, and the handle that moves a
//! placed entity.

use std::path::PathBuf;

use mudwright_content::{Value, ValueKind};
use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{Entity, Transform};
use mudwright_editor::{Commit, EditError, EditorState, EntryOp, ReloadBatch, Sources};
use mudwright_world::access::lend;
use mudwright_world::npc::derive_any;
use mudwright_world::{
    Clock, ClockSettings, MS_PER_MINUTE, PLACE_KIND, Resolved, Streaming, placed_id,
};

use super::{Focus, Session};

/// What the session keeps for edit mode.
#[derive(Default)]
pub(super) struct Editor {
    /// Set until the world to edit is built, after the game's on-enter hook.
    opening: bool,
    /// Set while the loaded world is the edit-mode world.
    editing: bool,
    preview: bool,
    state_file: Option<PathBuf>,
}

/// Where a routine puts an NPC at the editor clock, for the routine preview.
#[derive(Debug, Clone, PartialEq)]
pub struct RoutineGhost {
    /// The NPC's persistent ID.
    pub id: u64,
    /// Its `<place entry>#<name>`.
    pub name: String,
    /// Where the routine puts it.
    pub position: Vec3,
    /// The direction it faces there.
    pub facing: Quat,
    /// Where its place entry puts it.
    pub placed: Vec3,
    /// The routine step that put it there.
    pub step: String,
}

/// A transform handle's drag of a placed entity: previewed on the live entity, and written to
/// its place entry on release.
pub struct MoveDrag {
    id: u64,
    place: String,
    name: String,
    file: String,
    from: Transform,
}

impl Session {
    /// The user's editor state file, in the user data directory. Without one, the editor
    /// opens at the new-game start and remembers nothing.
    pub fn set_editor_state_file(&mut self, path: PathBuf) {
        self.editor.state_file = Some(path);
    }

    /// The engine's on-enter work for Edit: the old world unloads, and the edit-mode world is
    /// built after the game's on-enter hook (ENG-LOOP-060).
    pub fn enter_edit(&mut self) {
        self.unload();
        self.editor.opening = true;
        self.pending_load = true;
        self.loaded_at = None;
    }

    /// Builds the world to edit, if Edit was just entered: content as a new game sees it, with
    /// every entity at its placed position, in the region and around the camera of the last
    /// editor session, or else at the new-game start.
    pub(super) fn open_edit_world(&mut self) -> bool {
        if !std::mem::take(&mut self.editor.opening) {
            return false;
        }
        let (start_region, start) = self.source.start.clone();
        let (region, camera) = self
            .editor
            .state_file
            .as_deref()
            .and_then(EditorState::load)
            .filter(|s| self.source.tables.contains_key(&s.region))
            .map_or((start_region, start), |s| (s.region, s.camera));
        let mut regions = self.new_world(&region, start);
        regions.streaming_mut().set_placed_positions(true);
        self.editor.editing = true;
        self.focus = Focus::Position(camera);
        self.load_around(regions, camera);
        true
    }

    /// Stores where the editor is, if the edit-mode world is loaded.
    pub(super) fn store_editor_state(&self) {
        let (true, Some(path), Some(regions), Some(camera)) = (
            self.editor.editing,
            self.editor.state_file.as_deref(),
            self.regions.as_ref(),
            self.editor_camera(),
        ) else {
            return;
        };
        let state = EditorState {
            region: regions.region().to_owned(),
            camera,
        };
        if let Err(e) = state.store(path) {
            log::warn!("can't write the editor state {}: {e}", path.display());
        }
    }

    /// Ends edit mode as its world unloads.
    pub(super) fn close_editor(&mut self) {
        self.store_editor_state();
        self.editor.editing = false;
        self.editor.opening = false;
    }

    /// The editor camera's position, while the edit-mode world is loaded.
    pub fn editor_camera(&self) -> Option<Vec3> {
        match self.focus {
            Focus::Position(p) if self.editor.editing => Some(p),
            _ => None,
        }
    }

    /// Moves the editor camera, which is the streaming focus in Edit: the load set follows at
    /// the next frame.
    pub fn set_editor_camera(&mut self, position: Vec3) {
        if self.editor.editing {
            self.focus = Focus::Position(position);
        }
    }

    /// Sets the in-game clock's day, and its time of day in clock minutes, which light, sky,
    /// routine ghosts, and the next play test show.
    pub fn set_editor_clock(&mut self, day: u64, minutes: u32) {
        let Some(settings) = self.world.try_resource::<ClockSettings>().map(|s| *s) else {
            return;
        };
        if let Some(mut clock) = self.world.try_resource_mut::<Clock>() {
            *clock = Clock {
                day,
                ms: (u64::from(minutes) * MS_PER_MINUTE) % settings.day_ms(),
                carry: 0,
            };
        }
    }

    /// Shows or hides the routine ghosts.
    pub fn set_routine_preview(&mut self, on: bool) {
        self.editor.preview = on;
    }

    /// Where routines put each NPC of the region at the editor clock, loaded or not, while
    /// the preview is on; a suspended or inert one has no routine to follow. In ID order.
    pub fn routine_ghosts(&mut self) -> Vec<RoutineGhost> {
        let (true, Some(regions)) = (
            self.editor.preview && self.editor.editing,
            self.regions.as_mut(),
        ) else {
            return Vec::new();
        };
        let streaming = regions.streaming_mut();
        let table = streaming.table();
        let npcs: Vec<_> = table
            .sim
            .npcs
            .values()
            .filter(|n| n.region == table.region)
            .map(|n| (n.id, n.name.clone(), n.character.clone(), n.transform))
            .collect();
        let mut ghosts = Vec::new();
        for (id, name, character, placed) in npcs {
            if ["suspended", "inert"]
                .iter()
                .any(|c| streaming.stored_component(id, c).is_some())
            {
                continue;
            }
            let derived = lend(&mut self.world, streaming, |world| {
                let s = world.try_resource::<Streaming>()?;
                derive_any(world, &s, id)
            });
            let Some(d) = derived else { continue };
            let step = streaming
                .definitions()
                .routine(&character)
                .and_then(|r| r.plans.get(d.plan))
                .and_then(|plan| {
                    let p = plan.periods.get(d.period)?;
                    Some(format!(
                        "plan `{}`, from {:02}:{:02}: `{}` at `{}`",
                        plan.id,
                        p.at / 60,
                        p.at % 60,
                        p.activity,
                        p.role
                    ))
                })
                .unwrap_or_default();
            ghosts.push(RoutineGhost {
                id,
                name,
                position: d.position,
                facing: d.facing,
                placed: placed.translation,
                step,
            });
        }
        ghosts
    }

    fn live(&self, id: u64) -> Option<Entity> {
        match self.regions.as_ref()?.streaming().resolve(id) {
            Resolved::Live(e) => Some(e),
            _ => None,
        }
    }

    /// Starts dragging the handle of a live placed entity.
    pub fn begin_move(&mut self, id: u64) -> Option<MoveDrag> {
        let entity = self.live(id)?;
        let place = self.regions.as_ref()?.streaming().table().placed.get(&id)?;
        let entry = self.source.places.read(place).ok()?.entry;
        let ValueKind::Array(entities) = &entry.fields.get("entities")?.kind else {
            return None;
        };
        let name = entities
            .iter()
            .filter_map(|e| e.get("id").and_then(Value::as_str))
            .find(|name| placed_id(&entry.id, name) == id)?;
        Some(MoveDrag {
            id,
            name: name.to_owned(),
            place: entry.id.clone(),
            file: entry.file.clone(),
            from: *self.world.get::<Transform>(entity)?,
        })
    }

    /// Shows the dragged entity at `to`, the position its place entry would give it, and
    /// writes nothing.
    pub fn preview_move(&mut self, drag: &MoveDrag, to: Vec3) {
        if let Some(entity) = self.live(drag.id) {
            let moved = Transform {
                translation: to,
                ..drag.from
            };
            self.world.teleport(entity, moved);
        }
    }

    /// Ends a drag without writing: the entity goes back.
    pub fn cancel_move(&mut self, drag: MoveDrag) {
        self.preview_move(&drag, drag.from.translation);
    }

    /// Releases the handle at `to`: one commit sets the entity's `position`. The batch is for
    /// hot reload; if nothing could be written, the entity goes back.
    pub fn commit_move(
        &mut self,
        drag: MoveDrag,
        to: Vec3,
        sources: &mut Sources,
    ) -> Result<ReloadBatch, EditError> {
        self.preview_move(&drag, to);
        let axis = |v: f32| Value {
            // The shortest text of the stored `f32`, which reads back as the same value.
            kind: ValueKind::Float(v.to_string().parse().unwrap_or(f64::from(v))),
            span: 0..0,
        };
        let commit = Commit::new(&format!("move {}", drag.name)).op(
            &drag.file,
            EntryOp::Set {
                kind: PLACE_KIND.to_owned(),
                id: drag.place.clone(),
                path: ["entities", &drag.name, "position"]
                    .map(str::to_owned)
                    .to_vec(),
                value: ValueKind::Array(to.to_array().map(axis).to_vec()),
            },
        );
        sources.commit(&commit).inspect_err(|_| {
            self.preview_move(&drag, drag.from.translation);
        })
    }
}
