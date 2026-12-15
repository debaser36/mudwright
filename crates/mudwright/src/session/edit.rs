//! The session's side of edit mode (ENG-EDIT, The edit-mode world; Edits reach sources on
//! commit; Play tests): the world to edit, the editor's camera and clock, the handle that
//! moves a placed entity, and play tests with their snapshot.

use std::path::PathBuf;

use mudwright_content::{ScatterPreset, Value, ValueKind};
use mudwright_core::math::{Quat, Vec2, Vec3};
use mudwright_ecs::{Entity, Transform};
use mudwright_editor::{
    Brush, Commit, EditError, EditorState, EntryOp, Ground, HandleDrag, HeightPatch, HolePatch,
    MoveHandle, ReloadBatch, Sculpt, Sources, Step, Stroke, ViewportCamera, WeightPatch, egui,
    erase_commit, height_patch, heightmap_file, hole_mask_file, hole_stroke, paint_stroke, scatter,
    scatter_commit, sculpt_stroke, terrain_file, weight_image_files, weight_patch,
};
use mudwright_physics::{Layer, LayerMask, QueryFilter};
use mudwright_world::access::lend;
use mudwright_world::dialogue::resolve_dialogue;
use mudwright_world::npc::derive_any;
use mudwright_world::quest::resolve_quests;
use mudwright_world::{
    Clock, ClockSettings, MS_PER_MINUTE, PLACE_KIND, Physics, Playthrough, Resolved, Streaming,
    UiCommand, WorldState, place_live_npcs, placed_id, queue_ui_commands,
};

use super::{Focus, Session};
use crate::states::{HookCx, PlayTestChange, Request, ShownError, StateId};

/// A terrain stroke's preview, or that of its undo or redo.
enum Shown {
    Heights(HeightPatch),
    Holes(HolePatch),
    Weights(WeightPatch),
}

/// The rectangle of weight points a paint step changed: its first point and its size.
type WeightRect = ((u32, u32), (u32, u32));

/// How far below the editor camera a play test looks for the ground, in meters.
pub const GROUND_RAY: f32 = 1000.0;

/// What the session keeps for edit mode.
#[derive(Default)]
pub(super) struct Editor {
    /// Set until the world to edit is built, after the game's on-enter hook.
    opening: bool,
    /// Set while the loaded world is the edit-mode world.
    editing: bool,
    preview: bool,
    state_file: Option<PathBuf>,
    /// The editor camera's position.
    camera: Vec3,
    /// The editor's music toggle, from the user's editor state.
    music: bool,
    /// A play test waiting for the surroundings at its start position.
    starting: Option<PlayStart>,
    /// Where the play test requested last places the player, after its snapshot.
    placement: Option<Transform>,
    /// The running play test's snapshot.
    snapshot: Option<Snapshot>,
    /// The snapshot that Edit, entered by stopping a play test, restores.
    restore: Option<Snapshot>,
    /// What the editor shows the user: an error Edit was entered with, or why a play test
    /// didn't start.
    message: Option<String>,
    /// The move handle's drag in progress.
    drag: Option<MoveDrag>,
}

/// An edit-mode snapshot (ENG-LOOP, Save point), with what the session keeps beside the world
/// state.
#[derive(Clone)]
struct Snapshot {
    state: WorldState,
    ticks: u64,
    playthrough: Playthrough,
    camera: Vec3,
}

/// Where a play test places the player (ENG-EDIT, Play tests).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PlayStart {
    /// On the ground below the editor camera, turned to `facing`, the camera's direction.
    Camera {
        /// The player's rotation.
        facing: Quat,
    },
    /// At the new-game start marker.
    NewGameStart,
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
    /// built after the game's on-enter hook (ENG-LOOP-060). Entered by stopping a play test,
    /// that world is the snapshot's (ENG-LOOP, Edit). An error in the payload is shown.
    pub fn enter_edit(&mut self, cx: &HookCx<'_>) {
        let snapshot = self.editor.snapshot.take();
        self.unload();
        self.editor.restore = snapshot.filter(|_| cx.play_test == PlayTestChange::Stops);
        self.editor.message = cx
            .payload
            .and_then(|p| p.downcast_ref::<ShownError>())
            .map(|e| e.0.clone());
        self.editor.starting = None;
        self.editor.placement = None;
        self.loading_save = None;
        self.editor.opening = true;
        self.pending_load = true;
        self.loaded_at = None;
    }

    /// The engine's on-enter work for Play: a transition that starts a play test serializes
    /// the snapshot, before Play's own hooks run, and queues the player's placement and the
    /// NPCs' derived positions for the first tick (ENG-LOOP, Save point; ENG-EDIT, Play
    /// tests).
    pub fn enter_play(&mut self, cx: &HookCx<'_>) {
        if cx.play_test != PlayTestChange::Starts || !self.editor.editing {
            return;
        }
        let Some(state) = self.snapshot() else {
            return;
        };
        self.editor.snapshot = Some(Snapshot {
            state,
            ticks: self.ticks,
            playthrough: self.playthrough,
            camera: self.editor.camera,
        });
        self.editor.editing = false;
        if let Some(r) = self.regions.as_mut() {
            r.streaming_mut().set_placed_positions(false);
        }
        self.focus = Focus::Player;
        let player = self.player;
        let placement = self.editor.placement.take();
        if let Some(t) = placement {
            self.bound.arrived(t.translation);
            // The load set follows the placement after the first tick.
            self.teleported = true;
        }
        let place = UiCommand::new("start the play test", move |world| {
            if let (Some(player), Some(t)) = (player, placement) {
                world.teleport(player, t);
            }
            place_live_npcs(world);
            Ok(())
        });
        queue_ui_commands(&mut self.world, [place]);
    }

    /// The snapshot of the running play test: the world state, and the session's tick count
    /// when it was serialized.
    pub fn play_test_snapshot(&self) -> Option<(&WorldState, u64)> {
        self.editor.snapshot.as_ref().map(|s| (&s.state, s.ticks))
    }

    /// Asks for a play test: the editor requests Play once the surroundings at the start
    /// position are loaded (see [`Session::play_test_waiting`]). An error says why none can
    /// start now.
    pub fn start_play_test(&mut self, from: PlayStart) -> Result<(), String> {
        if !self.editor.editing || self.regions.is_none() {
            return Err("a play test starts only from the edit-mode world".to_owned());
        }
        if self.editor.starting.is_some() {
            return Err("a play test is already waiting to start".to_owned());
        }
        if from == PlayStart::NewGameStart {
            let (region, start) = self.source.start.clone();
            if self.regions.as_ref().is_some_and(|r| r.region() != region) {
                return Err(format!(
                    "the new-game start is in the region `{region}`; open it in the editor first"
                ));
            }
            // The editor waits for the start's surroundings, wherever its camera is.
            self.focus = Focus::Position(start);
        }
        self.editor.message = None;
        self.editor.starting = Some(from);
        self.set_column_focus(matches!(from, PlayStart::Camera { .. }));
        Ok(())
    }

    /// Whether a play test waits for its surroundings to load, which the editor shows.
    pub fn play_test_waiting(&self) -> bool {
        self.editor.starting.is_some()
    }

    /// Cancels a play test that waits to start: Edit stays as it was.
    pub fn cancel_play_test(&mut self) {
        if self.editor.starting.take().is_some() {
            self.focus = Focus::Position(self.editor.camera);
            self.set_column_focus(false);
        }
    }

    fn set_column_focus(&mut self, on: bool) {
        if let Some(r) = self.regions.as_mut() {
            r.streaming_mut().set_column_focus(on);
        }
    }

    /// What the editor shows the user, if anything: an error Edit was entered with, or why a
    /// play test didn't start.
    pub fn editor_message(&self) -> Option<&str> {
        self.editor.message.as_deref()
    }

    /// After the load set's update in Edit: a waiting play test whose surroundings are loaded
    /// finds where the player goes and requests Play, or gives up if there is no ground
    /// below the camera.
    pub(super) fn poll_play_test(&mut self) -> Option<Request> {
        let from = self.editor.starting?;
        if !self.surroundings_loaded() {
            return None;
        }
        self.editor.starting = None;
        self.focus = Focus::Position(self.editor.camera);
        self.set_column_focus(false);
        let placement = match from {
            PlayStart::NewGameStart => Transform::from_translation(self.source.start.1),
            PlayStart::Camera { facing } => {
                let Some(ground) = self.ground_below(self.editor.camera) else {
                    let e = format!(
                        "the play test didn't start: there is no ground within {GROUND_RAY} m below the camera"
                    );
                    log::warn!("{e}");
                    self.reports.push(e.clone());
                    self.editor.message = Some(e);
                    return None;
                };
                Transform {
                    translation: ground,
                    rotation: facing,
                    ..Transform::default()
                }
            }
        };
        self.editor.placement = Some(placement);
        Some(Request::to(StateId::PLAY, "play test").0)
    }

    /// The first hit of a ray straight down from `from`, against what the player stands on.
    fn ground_below(&self, from: Vec3) -> Option<Vec3> {
        self.ground_hit(from, GROUND_RAY).map(|g| g.point)
    }

    /// The first hit of a ray straight down from `from` within `length`, against what the
    /// player stands on.
    fn ground_hit(&self, from: Vec3, length: f32) -> Option<Ground> {
        let physics = self.world.try_resource::<Physics>()?;
        let layers = physics.world.layers();
        let ground =
            LayerMask(layers.collision_mask(Layer::CHARACTER).0 & !Layer::CHARACTER.mask().0);
        physics
            .world
            .cast_ray(from, -Vec3::Y, length, QueryFilter::layers(ground))
            .map(|hit| Ground {
                point: hit.point,
                normal: hit.normal,
            })
    }

    /// Builds the world a stopped play test returns to: the snapshot's, with every entity at
    /// its placed position, and its running state resolved against current content as hot
    /// reload resolves it (ENG-DATA-016).
    fn restore_snapshot(&mut self, snapshot: Snapshot) {
        let regions = self.install_state(&snapshot.state, true);
        self.playthrough = snapshot.playthrough;
        self.ticks = snapshot.ticks;
        self.editor.camera = snapshot.camera;
        self.editor.editing = true;
        self.focus = Focus::Position(snapshot.camera);
        self.load_around(regions, snapshot.camera);
        let mut warnings = resolve_quests(&self.world);
        warnings.extend(self.with_world(resolve_dialogue));
        for w in warnings {
            log::warn!("{w}");
            self.reports.push(w);
        }
    }

    /// Builds the world to edit, if Edit was just entered: content as a new game sees it, with
    /// every entity at its placed position, in the region and around the camera of the last
    /// editor session, or else at the new-game start.
    pub(super) fn open_edit_world(&mut self) -> bool {
        if !std::mem::take(&mut self.editor.opening) {
            return false;
        }
        if let Some(snapshot) = self.editor.restore.take() {
            self.restore_snapshot(snapshot);
            return true;
        }
        let (start_region, start) = self.source.start.clone();
        let saved = self
            .editor
            .state_file
            .as_deref()
            .and_then(EditorState::load);
        self.editor.music = saved.as_ref().is_some_and(|s| s.music);
        let (region, camera) = saved
            .filter(|s| self.source.tables.contains_key(&s.region))
            .map_or((start_region, start), |s| (s.region, s.camera));
        let mut regions = self.new_world(&region, start);
        regions.streaming_mut().set_placed_positions(true);
        self.editor.editing = true;
        self.editor.camera = camera;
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
            music: self.editor.music,
        };
        if let Err(e) = state.store(path) {
            log::warn!("can't write the editor state {}: {e}", path.display());
        }
    }

    /// Ends edit mode as its world unloads.
    pub(super) fn close_editor(&mut self) {
        self.store_editor_state();
        self.editor.drag = None;
        self.editor.editing = false;
        self.editor.opening = false;
        self.editor.starting = None;
    }

    /// Whether the editor's music toggle is on, so music plays in Edit (ENG-AUD-048); step 6
    /// passes it to [`crate::audio_mode`].
    pub fn editor_music(&self) -> bool {
        self.editor.music
    }

    /// Switches the editor's music toggle, and keeps it in the user's editor state.
    pub fn set_editor_music(&mut self, on: bool) {
        self.editor.music = on;
        self.store_editor_state();
    }

    /// The editor camera's position, while the edit-mode world is loaded.
    pub fn editor_camera(&self) -> Option<Vec3> {
        self.editor.editing.then_some(self.editor.camera)
    }

    /// Moves the editor camera, which is the streaming focus in Edit: the load set follows at
    /// the next frame. While a play test waits for the new-game start's surroundings, they
    /// stay the focus.
    pub fn set_editor_camera(&mut self, position: Vec3) {
        if self.editor.editing {
            self.editor.camera = position;
            if self.editor.starting != Some(PlayStart::NewGameStart) {
                self.focus = Focus::Position(position);
            }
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

    /// Draws the viewport's move handle at a live placed entity for one frame of the editor's
    /// UI, and follows it: picking an arrow begins a move, dragging previews it, releasing
    /// commits it, and Escape cancels it. Gives the release's commit, whose batch is for hot
    /// reload; `None` while there is nothing to commit, and when `id` isn't a live placed
    /// entity, which has no handle.
    pub fn move_handle(
        &mut self,
        ui: &egui::Ui,
        view: &ViewportCamera,
        handle: &mut MoveHandle,
        id: u64,
        sources: &mut Sources,
    ) -> Option<Result<ReloadBatch, EditError>> {
        if self.editor.drag.as_ref().is_some_and(|d| d.id != id) {
            let other = self.editor.drag.take()?;
            self.cancel_move(other);
        }
        let entity = self.live(id)?;
        let at = self.world.get::<Transform>(entity)?.translation;
        match handle.ui(ui, view, at)? {
            HandleDrag::Started => {
                self.editor.drag = self.begin_move(id);
                None
            }
            HandleDrag::Moved(to) => {
                let drag = self.editor.drag.take()?;
                self.preview_move(&drag, to);
                self.editor.drag = Some(drag);
                None
            }
            HandleDrag::Released(to) => {
                let drag = self.editor.drag.take()?;
                Some(self.commit_move(drag, to, sources))
            }
            HandleDrag::Cancelled => {
                let drag = self.editor.drag.take()?;
                self.cancel_move(drag);
                None
            }
        }
    }

    /// Ends a scatter brush stroke in the place entry `place`, the active one: one commit
    /// adds the items the stroke paints on the loaded collision below it, `None` if it
    /// paints none (ENG-EDIT, Scenery scatter brush). The batch is for hot reload. Each
    /// stroke takes a new `seed`, such as [`mudwright_editor::fresh_seed`]'s.
    pub fn scatter_stroke(
        &self,
        place: &str,
        preset: &ScatterPreset,
        stroke: &Stroke,
        seed: u64,
        sources: &mut Sources,
    ) -> Result<Option<ReloadBatch>, EditError> {
        let entry = self.place_entry(place)?;
        let heights = stroke.path.iter().map(|p| p.y);
        let top = heights.clone().fold(f32::NEG_INFINITY, f32::max) + stroke.radius;
        let length = top - heights.fold(f32::INFINITY, f32::min) + stroke.radius;
        let ground = |p: Vec2| self.ground_hit(Vec3::new(p.x, top, p.y), length);
        let items = scatter(&entry, preset, stroke, seed, ground);
        scatter_commit(&entry, &items)
            .map(|commit| sources.commit(&commit))
            .transpose()
    }

    /// Ends a scatter brush stroke in erase mode: one commit removes the scenery items of
    /// the preset's assets under the stroke from `place`, `None` if there are none.
    pub fn erase_stroke(
        &self,
        place: &str,
        preset: &ScatterPreset,
        stroke: &Stroke,
        sources: &mut Sources,
    ) -> Result<Option<ReloadBatch>, EditError> {
        let entry = self.place_entry(place)?;
        erase_commit(&entry, preset, stroke)
            .map(|commit| sources.commit(&commit))
            .transpose()
    }

    /// Ends a sculpting stroke of `tool` on the region's terrain, along `path` in region-space
    /// X and Z: one commit writes the changed rectangle of the heightmap, and the stroke shows
    /// in drawing and collision from the next frame on, until the re-cooked terrain replaces
    /// it (ENG-EDIT, Terrain sculpt and paint). False if the stroke changes no height.
    pub fn terrain_stroke(
        &mut self,
        tool: Sculpt,
        brush: &Brush,
        path: &[Vec2],
        sources: &mut Sources,
    ) -> Result<bool, EditError> {
        let (file, terrain) = self.region_terrain()?;
        let Some((patch, commit)) = sculpt_stroke(sources, &file, &terrain, tool, brush, path)?
        else {
            return Ok(false);
        };
        sources.commit(&commit)?;
        self.show_strokes(vec![Shown::Heights(patch)]);
        Ok(true)
    }

    /// Ends a paint stroke of terrain layer `layer` on the region's terrain: one commit writes
    /// the changed rectangle of its weight images, adding one the layer needs to the terrain
    /// source, and the stroke shows in drawing from the next frame on, until the re-cooked
    /// terrain replaces it (ENG-EDIT, Terrain sculpt and paint). The batch, which holds the
    /// source if the stroke changed it, is for hot reload; `None` if the stroke changes no
    /// weight.
    pub fn paint_stroke(
        &mut self,
        layer: usize,
        brush: &Brush,
        path: &[Vec2],
        sources: &mut Sources,
    ) -> Result<Option<ReloadBatch>, EditError> {
        let (file, terrain) = self.region_terrain()?;
        let Some((patch, commit)) = paint_stroke(sources, &file, &terrain, layer, brush, path)?
        else {
            return Ok(None);
        };
        let batch = sources.commit(&commit)?;
        self.show_strokes(vec![Shown::Weights(patch)]);
        Ok(Some(batch))
    }

    /// Ends a hole stroke on the region's terrain, cutting holes (`cut`) or filling them: one
    /// commit writes the changed rectangle of the hole mask, created and named in the terrain
    /// source by a terrain's first cut, and the stroke shows in collision from the next frame
    /// on, until the re-cooked terrain replaces it (ENG-EDIT, Terrain sculpt and paint). The
    /// batch is for hot reload; `None` if the stroke changes no cell.
    pub fn hole_stroke(
        &mut self,
        cut: bool,
        brush: &Brush,
        path: &[Vec2],
        sources: &mut Sources,
    ) -> Result<Option<ReloadBatch>, EditError> {
        let (file, terrain) = self.region_terrain()?;
        let Some((patch, commit)) = hole_stroke(sources, &file, &terrain, cut, brush, path)? else {
            return Ok(None);
        };
        let batch = sources.commit(&commit)?;
        self.show_strokes(vec![Shown::Holes(patch)]);
        Ok(Some(batch))
    }

    /// Undoes the history's last step. A step of the region's heightmap, hole mask, or weight
    /// images shows its undone rectangle at once, as a stroke does. The batch is for hot
    /// reload.
    pub fn undo(&mut self, sources: &mut Sources) -> Result<ReloadBatch, EditError> {
        let mut shown = self.stroke_sides(sources, sources.next_undo(), true);
        let weights = self.weight_rect(sources, sources.next_undo());
        let batch = sources.undo()?;
        // The weight points are read once the images are written.
        shown.extend(self.weights_shown(sources, weights));
        self.show_strokes(shown);
        Ok(batch)
    }

    /// Redoes the step undo last reverted, showing a terrain step at once as [`Self::undo`]
    /// does.
    pub fn redo(&mut self, sources: &mut Sources) -> Result<ReloadBatch, EditError> {
        let batch = sources.redo()?;
        // Read after the redo, which names an image the step created in the source.
        let mut shown = self.stroke_sides(sources, sources.next_undo(), false);
        let weights = self.weight_rect(sources, sources.next_undo());
        shown.extend(self.weights_shown(sources, weights));
        self.show_strokes(shown);
        Ok(batch)
    }

    /// The rectangle of weight points of `step`, if it writes the region's weight images. The
    /// terrain source must name the files, as it does before an undo and after a redo.
    fn weight_rect(&self, sources: &Sources, step: Option<&Step>) -> Option<WeightRect> {
        let (file, _) = self.region_terrain().ok()?;
        let files = weight_image_files(sources, &file).ok()?;
        let rect = &step?.images.iter().find(|i| files.contains(&i.file))?.after;
        Some(((rect.x, rect.y), (rect.width, rect.height)))
    }

    /// The preview of the weight points over `rect` as the weight images hold them now.
    fn weights_shown(&self, sources: &Sources, rect: Option<WeightRect>) -> Option<Shown> {
        let (at, size) = rect?;
        let (file, terrain) = self.region_terrain().ok()?;
        weight_patch(sources, &file, &terrain, at, size)
            .ok()
            .map(Shown::Weights)
    }

    /// The source file of the region's terrain, with its loaded version.
    fn region_terrain(
        &self,
    ) -> Result<(String, std::sync::Arc<mudwright_editor::Terrain>), EditError> {
        let invalid = |message: &str| EditError::Invalid {
            file: String::new(),
            message: message.to_owned(),
        };
        let streaming = self
            .regions
            .as_ref()
            .ok_or_else(|| invalid("no world is loaded"))?
            .streaming();
        let terrain = streaming
            .table()
            .terrain
            .as_deref()
            .ok_or_else(|| invalid("the region has no terrain"))?;
        let loaded = streaming
            .loaded_terrain()
            .ok_or_else(|| invalid("the region's terrain isn't loaded yet"))?;
        Ok((terrain_file(terrain), loaded))
    }

    /// The rectangles of `step` that the undo (`undo`) or redo of it writes into the region's
    /// heightmap and hole mask, as previews, in the order to show them; empty for any other
    /// step. The terrain source must name the files, as it does before an undo and after a redo.
    fn stroke_sides(&self, sources: &Sources, step: Option<&Step>, undo: bool) -> Vec<Shown> {
        let Some(step) = step.filter(|s| !s.images.is_empty()) else {
            return Vec::new();
        };
        let Ok((file, _)) = self.region_terrain() else {
            return Vec::new();
        };
        let heightmap = heightmap_file(sources, &file).ok();
        let holes = hole_mask_file(sources, &file).ok().flatten();
        let mut shown: Vec<_> = step
            .images
            .iter()
            .filter_map(|i| {
                let rect = if undo { &i.before } else { &i.after };
                if heightmap.as_deref() == Some(i.file.as_str()) {
                    Some(Shown::Heights(height_patch(rect)))
                } else if holes.as_deref() == Some(i.file.as_str()) {
                    Some(Shown::Holes(HolePatch {
                        x: rect.x,
                        z: rect.y,
                        width: rect.width,
                        depth: rect.height,
                        holes: rect.bytes.iter().map(|&b| b != 0).collect(),
                    }))
                } else {
                    None
                }
            })
            .collect();
        if undo {
            shown.reverse();
        }
        shown
    }

    fn show_strokes(&mut self, shown: Vec<Shown>) {
        let Some(regions) = self.regions.as_mut() else {
            return;
        };
        let streaming = regions.streaming_mut();
        for stroke in shown {
            match stroke {
                Shown::Heights(patch) => streaming.preview_terrain(&mut self.world, patch),
                Shown::Holes(patch) => streaming.preview_terrain_holes(&mut self.world, patch),
                Shown::Weights(patch) => streaming.preview_terrain_weights(&mut self.world, patch),
            };
        }
    }

    fn place_entry(&self, place: &str) -> Result<mudwright_content::Entry, EditError> {
        self.source
            .places
            .read(place)
            .map(|c| c.entry)
            .map_err(|message| EditError::Invalid {
                file: String::new(),
                message,
            })
    }
}
