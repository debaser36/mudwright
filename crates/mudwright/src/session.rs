//! The world session: the ECS world, assets, and regions of a loaded world, driven by the
//! application states (ENG-LOOP, Loading and Hold; ENG-WORLD, Load set; Surroundings the
//! player needs).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use mudwright_assets::{Assets, step2};
use mudwright_core::WorkerPool;
use mudwright_core::math::Vec3;
use mudwright_core::serial::EntryRef;
use mudwright_ecs::{Entity, Transform, World};
use mudwright_render::ThumbnailRequests;
use mudwright_world::access::lend;
use mudwright_world::{
    AreaTable, BoundCheck, BuildInfo, Capture, CharacterMotion, CheckedSave, Current, Declared,
    Listing, LogicFns, Migration, MovementMode, NamedConditions, Places, PlayerStuck, Playthrough,
    RefreshRequested, Regions, SaveError, SaveKind, SaveProblem, SaveStore, SaveWriter, SavedMod,
    Slice, Slot, UiCommand, apply_ui_commands, capture, capture_shared, check_save, clear_queues,
    condition_holds, install, new_playthrough, queue_ui_commands, schema_of, ui_commands_queued,
};

use crate::states::{Request, RequestKind, ShownError, StateId, States, Target};

mod bundle;
#[cfg(feature = "editor")]
mod edit;
pub use bundle::BUNDLE_SAVE_NAME;
mod reload;

#[cfg(feature = "editor")]
pub use edit::{MoveDrag, PlayStart, RoutineGhost};
pub use reload::WorldContent;

/// In states that run ticks, the load set updates every this many ticks, and after any
/// teleport (ENG-WORLD, Load set).
pub const LOAD_SET_TICKS: u64 = 15;
/// The step-2 slice for spawning and unloading in Play and Paused (ENG-ARCH, Frame
/// sequence).
pub const PLAY_SLICE: Duration = Duration::from_millis(1);
/// A ready gate still blocking this long after the surroundings are loaded is warned about
/// (ENG-LOOP-028).
pub const GATE_WARNING: Duration = Duration::from_secs(30);
/// The player's persistent ID.
pub const PLAYER_ID: u64 = 1;
/// Holder areas of moving entities are checked, and the player's safe position sampled,
/// every this many ticks: about once per second (ENG-WORLD, Area record; Leaving the bound).
pub const SECOND_TICKS: u64 = 60;

/// A ready gate: Loading enters Play only once every gate has passed (ENG-LOOP-012).
pub struct ReadyGate {
    /// Its name, for the warning.
    pub name: String,
    /// Whether it passes now.
    pub check: Box<dyn FnMut(&World) -> bool>,
}

/// What the session loads a world from.
pub struct WorldSource {
    /// Every region's area table.
    pub tables: BTreeMap<String, AreaTable>,
    /// The place entries.
    pub places: Places,
    /// The new game's region and start position.
    pub start: (String, Vec3),
    /// The definitions of the defining entries, which load at Boot (ENG-ENT, Entity
    /// definitions).
    pub definitions: std::sync::Arc<mudwright_world::Definitions>,
    /// The named conditions, which areas' conditions and the world's logic use.
    pub conditions: NamedConditions,
}

/// What saving needs: the store, the build, its migration steps, the declared variables,
/// the active mods, and how to tell whether a content entry exists.
pub struct SaveSetup {
    /// The save files.
    pub store: SaveStore,
    /// The build's game ID and versions.
    pub build: BuildInfo,
    /// The migration steps.
    pub migrations: Vec<Migration>,
    /// The declared world-state variables.
    pub variables: Vec<Declared>,
    /// The active mods.
    pub mods: Vec<SavedMod>,
    /// Whether a content entry exists.
    pub entry_exists: Box<dyn Fn(&EntryRef) -> bool>,
}

/// What became of a save the game requested: written, or not, with the reason.
#[derive(Debug, Clone, PartialEq)]
pub struct SaveOutcome {
    /// The slot.
    pub slot: Slot,
    /// The file, or why it wasn't written.
    pub result: Result<std::path::PathBuf, String>,
}

/// Where distances are measured from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Focus {
    /// The player.
    Player,
    /// A fixed position, such as a cutscene camera or the editor camera.
    Position(Vec3),
}

/// The world session.
pub struct Session {
    /// The ECS world.
    pub world: World,
    /// The asset loader.
    pub assets: Assets,
    /// The asset loader's worker pool.
    pub pool: WorkerPool<Assets>,
    source: WorldSource,
    regions: Option<Regions>,
    player: Option<Entity>,
    focus: Focus,
    ticks: u64,
    teleported: bool,
    gates: Vec<(ReadyGate, bool)>,
    /// The frame clock, and when the surroundings were first loaded in this Loading.
    clock: Duration,
    loaded_at: Option<Duration>,
    warned: BTreeSet<String>,
    exiting: bool,
    /// Loading's world is built after the game's on-enter hook (ENG-LOOP-060).
    pending_load: bool,
    bound: BoundCheck,
    on_ground: bool,
    /// The warnings the session logged, for tests and the debug overlay.
    pub reports: Vec<String>,
    saves: Option<(SaveSetup, SaveWriter)>,
    playthrough: Playthrough,
    /// Saves requested and not yet serialized, one per slot, in request order.
    pending: Vec<Slot>,
    outcomes: Vec<SaveOutcome>,
    loading_save: Option<std::rc::Rc<CheckedSave>>,
    counter: u64,
    thumbnails: Option<ThumbnailRequests>,
    bundle: bundle::BundleState,
    #[cfg(feature = "editor")]
    editor: edit::Editor,
}

impl Session {
    /// A session with no world loaded.
    pub fn new(
        world: World,
        assets: Assets,
        pool: WorkerPool<Assets>,
        source: WorldSource,
    ) -> Self {
        Self {
            world,
            assets,
            pool,
            source,
            regions: None,
            player: None,
            focus: Focus::Player,
            ticks: 0,
            teleported: false,
            gates: Vec::new(),
            clock: Duration::ZERO,
            loaded_at: None,
            warned: BTreeSet::new(),
            exiting: false,
            pending_load: false,
            bound: BoundCheck::new(),
            on_ground: false,
            reports: Vec::new(),
            saves: None,
            playthrough: [0; 16],
            pending: Vec::new(),
            outcomes: Vec::new(),
            loading_save: None,
            counter: 1,
            thumbnails: None,
            bundle: bundle::BundleState::default(),
            #[cfg(feature = "editor")]
            editor: edit::Editor::default(),
        }
    }

    /// Where saves request their thumbnails: render's queue, from [`mudwright_render::Passes`].
    /// Without it, saves have none.
    pub fn set_thumbnails(&mut self, thumbnails: ThumbnailRequests) {
        self.thumbnails = Some(thumbnails);
    }

    /// Registers a ready gate, at startup.
    pub fn add_gate(&mut self, gate: ReadyGate) {
        self.gates.push((gate, false));
    }

    /// The regions of the loaded world.
    pub fn regions(&self) -> Option<&Regions> {
        self.regions.as_ref()
    }

    /// The regions of the loaded world, mutably.
    pub fn regions_mut(&mut self) -> Option<&mut Regions> {
        self.regions.as_mut()
    }

    /// How many ticks the session has run.
    pub fn ticks(&self) -> u64 {
        self.ticks
    }

    /// The player entity.
    pub fn player(&self) -> Option<Entity> {
        self.player
    }

    /// The focus position now.
    pub fn focus_position(&self) -> Vec3 {
        match self.focus {
            Focus::Position(p) => p,
            Focus::Player => self
                .player
                .and_then(|e| self.world.get::<Transform>(e).map(|t| t.translation))
                .unwrap_or(Vec3::ZERO),
        }
    }

    /// The engine's on-enter work for Loading: the old world unloads at once, and the new
    /// game is built after the game's on-enter hook has run (ENG-LOOP-060).
    pub fn enter_loading(&mut self) {
        self.enter_loading_with(None);
    }

    /// Loading's on-enter work with its payload: a new game, or a checked save.
    pub fn enter_loading_with(&mut self, save: Option<std::rc::Rc<CheckedSave>>) {
        self.unload();
        self.loading_save = save;
        self.pending_load = true;
        self.loaded_at = None;
        for (_, passed) in &mut self.gates {
            *passed = false;
        }
    }

    /// Which areas of a region are active: each area's condition evaluated against the
    /// world state, as at a world load or a region entry (ENG-WORLD, Conditional areas).
    fn active_areas(world: &World, table: &AreaTable) -> BTreeSet<String> {
        let fns = world
            .try_resource::<LogicFns>()
            .map(|f| f.clone())
            .unwrap_or_default();
        table
            .areas
            .values()
            .filter(|a| {
                a.condition
                    .as_ref()
                    .is_none_or(|c| condition_holds(world, &fns, c))
            })
            .map(|a| a.id.clone())
            .collect()
    }

    /// Builds what Loading or Edit asked for: a new game at its start position, a save, or
    /// the world to edit.
    fn build_world(&mut self) {
        self.pending_load = false;
        #[cfg(feature = "editor")]
        if self.open_edit_world() {
            return;
        }
        if let Some(checked) = self.loading_save.take() {
            self.build_from_save(&checked);
            return;
        }
        let (region, start) = self.source.start.clone();
        let regions = self.new_world(&region, start);
        self.focus = Focus::Player;
        self.bound.arrived(start);
        self.load_around(regions, start);
    }

    /// A new game's world in `region`, with the player at `start` and nothing loaded yet.
    fn new_world(&mut self, region: &str, start: Vec3) -> Regions {
        // A new game starts a new playthrough (ENG-SAVE-051).
        self.playthrough = new_playthrough();
        self.counter = PLAYER_ID + 1;
        // A new game's clock starts where the game set it (ENG-SIM, In-game clock).
        mudwright_world::reset_clock(&self.world);
        self.world.insert_resource(self.source.conditions.clone());
        let mut regions = Regions::new(self.source.tables.clone(), region);
        regions
            .streaming_mut()
            .set_definitions(self.source.definitions.clone());
        regions.streaming_mut().set_counter(self.counter);
        if let Some(table) = self.source.tables.get(region) {
            let active = Self::active_areas(&self.world, table);
            regions.streaming_mut().set_active(active);
        }
        let player = regions.streaming_mut().spawn_player(
            &mut self.world,
            PLAYER_ID,
            Transform::from_translation(start),
        );
        // The game's player entry, with its components and starting items (ENG-ENT-055).
        if let Some(id) = self.source.definitions.player() {
            let entry = mudwright_core::serial::EntryRef {
                kind: mudwright_world::CHARACTER_KIND.to_owned(),
                id: id.to_owned(),
            };
            regions
                .streaming_mut()
                .define_spawned(&mut self.world, PLAYER_ID, &entry);
        }
        self.player = Some(player);
        regions
    }

    /// Makes `regions` the loaded world, its load set computed from `focus`, so required and
    /// always-loaded areas load without a tick, at urgent priority (ENG-WORLD-035).
    fn load_around(&mut self, mut regions: Regions, focus: Vec3) {
        regions.update(focus, &mut self.assets, &mut self.pool, &self.source.places);
        regions.streaming_mut().raise_required(&mut self.assets);
        self.regions = Some(regions);
    }

    /// Installs a checked save (ENG-SAVE, Save check and loading): its state, then the
    /// player and the region-held entities, then the load set at the player's position. The
    /// load continues the save's playthrough.
    fn build_from_save(&mut self, checked: &CheckedSave) {
        self.playthrough = checked.listing().playthrough;
        if let Some((_, writer)) = self.saves.as_mut()
            && let Some(w) = writer.size_check(checked.world_size())
        {
            self.reports.push(w);
        }
        let regions = self.install_state(checked.state(), false);
        self.focus = Focus::Player;
        let at = self.focus_position();
        self.bound.arrived(at);
        self.load_around(regions, at);
    }

    /// Installs a world state into the unloaded world: its resources and records, then the
    /// player and the region-held entities. With `placed`, entities spawn at their placed
    /// positions, as in Edit. Returns the regions, with nothing loaded yet.
    fn install_state(&mut self, state: &mudwright_world::WorldState, placed: bool) -> Regions {
        self.counter = state.counter;
        self.world.insert_resource(self.source.conditions.clone());
        let mut regions = Regions::new(self.source.tables.clone(), &state.region);
        let table = self
            .source
            .tables
            .get(&state.region)
            .cloned()
            .unwrap_or_default();
        let index = self
            .source
            .tables
            .values()
            .flat_map(|t| t.placed.keys().copied())
            .collect();
        let streaming = regions.streaming_mut();
        streaming.set_definitions(self.source.definitions.clone());
        streaming.set_placed_index(index);
        streaming.set_counter(state.counter);
        streaming.set_placed_positions(placed);
        for w in install(state, &mut self.world, streaming, &table) {
            log::warn!("{w}");
            self.reports.push(w);
        }
        let active = Self::active_areas(&self.world, &table);
        regions.streaming_mut().set_active(active);
        self.player = regions.streaming().player_entity();
        regions
    }

    /// Enables saving.
    pub fn enable_saves(&mut self, setup: SaveSetup) {
        let writer = SaveWriter::new(
            setup.store.clone(),
            &setup.build.game_id,
            setup.build.save_version,
        );
        self.saves = Some((setup, writer));
    }

    /// The save writer, for its test hooks and settings.
    pub fn writer_mut(&mut self) -> Option<&mut SaveWriter> {
        self.saves.as_mut().map(|(_, w)| w)
    }

    /// The current playthrough.
    pub fn playthrough(&self) -> Playthrough {
        self.playthrough
    }

    /// A save request from the game (ENG-LOOP, Save point): rejected with no world present,
    /// in Edit, or after Exit is entered; otherwise pending at once, one per slot, a later
    /// request for a slot replacing the pending one.
    pub fn request_save(&mut self, slot: Slot, states: &States) -> Result<(), String> {
        let state = states.current();
        if self.regions.is_none() || self.pending_load {
            return Err("the save was rejected: no world is present".to_owned());
        }
        if state == StateId::EDIT {
            return Err("the save was rejected: saves aren't made in Edit".to_owned());
        }
        if state == StateId::EXIT || self.exiting {
            return Err("the save was rejected: the game is exiting".to_owned());
        }
        if self.saves.is_none() {
            return Err("the save was rejected: saving isn't enabled".to_owned());
        }
        self.pending.retain(|s| *s != slot);
        self.pending.push(slot);
        Ok(())
    }

    /// A GPU failure render reported: a lost device, or a failed allocation other than for a
    /// texture detail part (ENG-REN, Failures). In Play, and in Paused entered from Play, an
    /// autosave of the current state is serialized now; in every other state none is, and the
    /// last save stands. Returns the request that enters Exit with `problem` as its fatal
    /// error; Exit waits for the autosave's write (ENG-LOOP, Exit).
    pub fn gpu_failed(&mut self, problem: &str, states: &States) -> Request {
        log::error!("{problem}");
        let state = states.current();
        let in_play = state == StateId::PLAY
            || (state == StateId::PAUSED && states.resume_target() == Some(StateId::PLAY));
        if in_play && self.regions.is_some() && !self.pending_load && !self.exiting {
            // Pending saves are serialized first, so the autosave is the newest.
            for slot in std::mem::take(&mut self.pending) {
                self.serialize(slot);
            }
            self.serialize(Slot::Auto);
            self.pump_writes();
        }
        crate::app::fatal(crate::exit::gpu_failure(problem))
    }

    /// Saves requested and not yet serialized.
    pub fn pending_saves(&self) -> &[Slot] {
        &self.pending
    }

    /// Whether any save is pending or being written: Exit waits for none.
    pub fn saves_pending(&self) -> bool {
        !self.pending.is_empty() || self.saves.as_ref().is_some_and(|(_, w)| w.pending() > 0)
    }

    /// What became of requested saves since the last call.
    pub fn take_save_outcomes(&mut self) -> Vec<SaveOutcome> {
        std::mem::take(&mut self.outcomes)
    }

    fn held_back(&self, states: &States) -> bool {
        let state = states.current();
        !self.surroundings_loaded()
            || [StateId::LOADING, StateId::HOLD].contains(&state)
            || (state == StateId::PAUSED && states.resume_target() == Some(StateId::HOLD))
    }

    fn serialize(&mut self, slot: Slot) {
        let (Some(regions), Some((setup, writer))) = (self.regions.as_ref(), self.saves.as_mut())
        else {
            return;
        };
        let start = std::time::Instant::now();
        let state = capture_shared(
            &self.world,
            regions.streaming(),
            regions.region(),
            regions.streaming().counter(),
        );
        let kind = match slot {
            Slot::Quick => SaveKind::Quick,
            Slot::Auto => SaveKind::Auto,
            _ => SaveKind::Manual,
        };
        let made_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let c = Capture {
            slot: slot.clone(),
            state,
            schema: schema_of(&self.world),
            listing: Listing {
                playthrough: self.playthrough,
                kind,
                sequence: 0,
                made_at,
                played: self.clock.as_secs(),
                build: format!(
                    "{} save version {}",
                    setup.build.game_id, setup.build.save_version
                ),
                game_value: Vec::new(),
                thumbnail: None,
            },
            mods: setup.mods.clone(),
            capture_time: start.elapsed(),
            // The frame the save is serialized in draws after the save point.
            thumbnail: self.thumbnails.as_ref().map(ThumbnailRequests::request),
        };
        if let Err(e) = writer.queue(c) {
            self.outcomes.push(SaveOutcome {
                slot,
                result: Err(e),
            });
        }
    }

    /// The save point, between step 3 and step 4: pending saves are serialized, in request
    /// order, while the surroundings are loaded and, unless the simulation is `frozen`, no UI
    /// command waits to be applied; otherwise they are held back. Then writes progress.
    pub fn save_point(&mut self, states: &States, frozen: bool) {
        let waiting = !frozen && ui_commands_queued(&self.world) > 0;
        if !waiting && !self.held_back(states) {
            for slot in std::mem::take(&mut self.pending) {
                self.serialize(slot);
            }
            self.serialize_bundle();
        }
        self.pump_writes();
    }

    /// Starts the next write and collects finished ones; runs in Exit too.
    pub fn pump_writes(&mut self) {
        if let Some((_, writer)) = self.saves.as_mut() {
            writer.pump(&mut self.pool);
            for r in writer.take_reports() {
                self.outcomes.push(SaveOutcome {
                    slot: r.slot,
                    result: r.result,
                });
            }
        }
    }

    /// Before the world unloads: a pending save is serialized if the surroundings are
    /// loaded, and otherwise dropped and reported as not written.
    fn before_unload(&mut self) {
        let loaded = self.surroundings_loaded();
        for slot in std::mem::take(&mut self.pending) {
            if loaded {
                self.serialize(slot);
            } else {
                let e = format!(
                    "the save {slot:?} wasn't written: the surroundings weren't loaded before the world unloaded"
                );
                log::warn!("{e}");
                self.outcomes.push(SaveOutcome {
                    slot,
                    result: Err(e),
                });
            }
        }
        self.bundle_before_unload(loaded);
        self.pump_writes();
    }

    /// An edit-mode snapshot (ENG-SAVE, Edit-mode snapshots): the same capture as a save,
    /// kept in memory, with no file and nothing in the save list.
    pub fn snapshot(&self) -> Option<mudwright_world::WorldState> {
        let regions = self.regions.as_ref()?;
        Some(capture(
            &self.world,
            regions.streaming(),
            regions.region(),
            regions.streaming().counter(),
        ))
    }

    /// The save check (ENG-SAVE, Save check and loading): everything that can fail on the
    /// save's own data, before the world is unloaded.
    pub fn check(&self, bytes: &[u8]) -> Result<CheckedSave, SaveError> {
        let Some((setup, _)) = self.saves.as_ref() else {
            return Err(SaveError::new(
                SaveProblem::Internal,
                "saving isn't enabled",
            ));
        };
        let schema = schema_of(&self.world);
        check_save(
            bytes,
            &Current {
                build: &setup.build,
                schema: &schema,
                tables: &self.source.tables,
                entry_exists: setup.entry_exists.as_ref(),
                variables: &setup.variables,
                mods: &setup.mods,
                migrations: &setup.migrations,
                lazy: !cfg!(debug_assertions),
            },
        )
    }

    /// Sets whether the player stands on the ground, for a player without a capsule: with
    /// one, physics' movement mode says it. The safe position is sampled only then.
    pub fn set_on_ground(&mut self, on_ground: bool) {
        self.on_ground = on_ground;
    }

    /// The bound check, for a game's out-of-bounds hook.
    pub fn bound_mut(&mut self) -> &mut BoundCheck {
        &mut self.bound
    }

    /// The end of step 4: the UI update's commands are queued for the next tick in a state
    /// that runs ticks; in one that runs none, they are applied now, after those still queued
    /// when ticks stopped (ENG-LOOP, Pre-tick queue).
    pub fn ui_commands(&mut self, commands: Vec<UiCommand>, runs_ticks: bool) {
        queue_ui_commands(&mut self.world, commands);
        if !runs_ticks {
            self.with_world(apply_ui_commands);
        }
    }

    /// Runs `f` on the world with the streaming state lent, as a tick sees it, so screens
    /// and UI commands find carriers and items through it.
    pub fn with_world<R>(&mut self, f: impl FnOnce(&mut World) -> R) -> R {
        match self.regions.as_mut() {
            Some(r) => lend(&mut self.world, r.streaming_mut(), f),
            None => f(&mut self.world),
        }
    }

    /// The engine's work when the world unloads: on entering Main menu, or Loading again,
    /// before the game's hooks run (ENG-LOOP-060). The queued UI commands are applied
    /// first and a pending save handled, then the deferred effects and UI commands are
    /// cleared (ENG-LOOP, Unloading the world).
    pub fn unload(&mut self) {
        if self.regions.is_some() {
            self.with_world(apply_ui_commands);
            self.before_unload();
        }
        clear_queues(&self.world);
        #[cfg(feature = "editor")]
        self.close_editor();
        self.regions = None;
        self.player = None;
        self.world.replace();
    }

    /// Entering Exit cancels queued loading jobs, and none starts afterward (ENG-LOOP-037).
    pub fn exit(&mut self) {
        self.exiting = true;
        // Closing the window in Edit ends the editor session without unloading the world.
        #[cfg(feature = "editor")]
        self.store_editor_state();
        self.pool.shutdown();
        // A save held back now won't see its surroundings loaded before the process ends:
        // it is dropped and reported as not written (ENG-LOOP-019).
        if !self.surroundings_loaded() {
            for slot in std::mem::take(&mut self.pending) {
                let e = format!(
                    "the save {slot:?} wasn't written: the game exited while it was held back"
                );
                log::warn!("{e}");
                self.outcomes.push(SaveOutcome {
                    slot,
                    result: Err(e),
                });
            }
            self.bundle_dropped("the game exited while the save was held back");
        }
    }

    /// Step 2: asset results, then spawning and unloading within the state's slice, the
    /// terrain's height field, and navigation. Returns a load failure, if one happened.
    pub fn step2(&mut self, state: StateId) -> Option<String> {
        if self.exiting {
            // Only save writes and the log writer still run; their results still apply.
            self.pool.apply_results(&mut self.assets, || true);
        } else {
            step2(&mut self.pool, &mut self.assets);
        }
        let regions = self.regions.as_mut()?;
        let slice = if [StateId::PLAY, StateId::PAUSED].contains(&state) {
            Slice::Budget(PLAY_SLICE)
        } else {
            Slice::Unlimited
        };
        regions
            .streaming_mut()
            .step(&mut self.world, &self.assets, slice);
        regions
            .streaming_mut()
            .step_terrain(&mut self.world, &mut self.assets, &mut self.pool);
        mudwright_world::step_navigation(
            &mut self.world,
            regions.streaming(),
            &mut self.pool,
            slice,
        );
        regions
            .streaming_mut()
            .take_load_failures()
            .into_iter()
            .next()
    }

    fn update(&mut self) {
        let focus = self.focus_position();
        if let Some(r) = self.regions.as_mut() {
            r.update(focus, &mut self.assets, &mut self.pool, &self.source.places);
        }
    }

    /// Whether the surroundings the player needs are loaded.
    pub fn surroundings_loaded(&self) -> bool {
        let focus = self.focus_position();
        self.regions
            .as_ref()
            .is_none_or(|r| r.streaming().surroundings_loaded_at(focus))
    }

    /// After step 2 in a state that runs no ticks: Loading, Hold, and Edit update the load
    /// set every frame; Loading enters Play once the surroundings are loaded and every gate
    /// has passed, and Hold ends at the next step 0. Returns the requests to make, and
    /// whether Hold ends.
    pub fn after_step2(&mut self, states: &States, frame_time: Duration) -> (Vec<Request>, bool) {
        self.clock += frame_time;
        let state = states.current();
        let mut requests = Vec::new();
        if self.pending_load && [StateId::LOADING, StateId::EDIT].contains(&state) {
            self.build_world();
        }
        if ![StateId::LOADING, StateId::HOLD, StateId::EDIT].contains(&state)
            || self.regions.is_none()
        {
            return (requests, false);
        }
        self.update();
        #[cfg(feature = "editor")]
        if state == StateId::EDIT {
            requests.extend(self.poll_play_test());
        }
        if state == StateId::HOLD
            && let Some(r) = self.regions.as_mut()
        {
            r.streaming_mut().raise_required(&mut self.assets);
        }
        let loaded = self.surroundings_loaded();
        // A gate that has passed stays passed for the rest of this Loading (ENG-LOOP-027).
        for (gate, passed) in &mut self.gates {
            if !*passed && (gate.check)(&self.world) {
                *passed = true;
            }
        }
        if state == StateId::LOADING && loaded {
            let since = *self.loaded_at.get_or_insert(self.clock);
            let blocking: Vec<String> = self
                .gates
                .iter()
                .filter(|(_, p)| !p)
                .map(|(g, _)| g.name.clone())
                .collect();
            if blocking.is_empty() {
                requests.push(Request::to(StateId::PLAY, "loading").0);
            } else if self.clock - since >= GATE_WARNING {
                for name in blocking {
                    if self.warned.insert(name.clone()) {
                        let w = format!(
                            "the ready gate `{name}` still blocks Loading {} s after the surroundings loaded",
                            GATE_WARNING.as_secs()
                        );
                        log::warn!("{w}");
                        self.reports.push(w);
                    }
                }
            }
        }
        (requests, state == StateId::HOLD && loaded)
    }

    /// Post-tick: the refresh effect if one ran, the return of a stuck player to their last
    /// safe position, the bound check, the once-a-second safe position sample and holder check, the load set every 15 ticks and after a teleport,
    /// then the Hold check, which returns a request for Hold if a required area isn't
    /// loaded (ENG-WORLD-016).
    pub fn post_tick(&mut self) -> Option<Request> {
        self.regions.as_ref()?;
        self.ticks += 1;
        let refresh = self
            .world
            .try_resource_mut::<RefreshRequested>()
            .is_some_and(|mut r| std::mem::take(&mut r.0));
        if refresh {
            self.refresh();
        }
        let stuck = self
            .world
            .try_resource_mut::<PlayerStuck>()
            .is_some_and(|mut s| std::mem::take(&mut s.0));
        if stuck && let Some(player) = self.player {
            // ENG-PHYS, Overlap and push-out: no navmesh point was near the stuck capsule.
            let s = self.bound.last_safe();
            self.world.teleport(player, Transform::from_translation(s));
            self.teleported = true;
            let w = format!(
                "the player couldn't get free of an overlap within 2 s and, with no navmesh within 10 m, returns to ({:.1}, {:.1}, {:.1})",
                s.x, s.y, s.z
            );
            log::warn!("{w}");
            self.reports.push(w);
        }
        if let (Some(player), Some(regions)) = (self.player, self.regions.as_mut()) {
            let warnings = self
                .bound
                .check(&mut self.world, regions.streaming_mut(), player);
            self.reports.extend(warnings);
            if self.ticks.is_multiple_of(SECOND_TICKS) {
                let p = self.world.get::<Transform>(player).map(|t| t.translation);
                // Physics reports it through the movement mode while the player has a capsule.
                let on_ground = self
                    .world
                    .get::<CharacterMotion>(player)
                    .map_or(self.on_ground, |m| m.mode() == MovementMode::Grounded);
                if let Some(p) = p {
                    self.bound.sample(p, on_ground);
                }
                regions.streaming_mut().check_holders(&mut self.world);
            }
        }
        if self.teleported || self.ticks.is_multiple_of(LOAD_SET_TICKS) {
            self.teleported = false;
            self.update();
        }
        self.hold_check()
    }

    /// The refresh effect's work: the conditions are checked again, and the load set
    /// follows at once (ENG-WORLD-022).
    pub fn refresh(&mut self) {
        let Some(regions) = self.regions.as_mut() else {
            return;
        };
        let fns = self
            .world
            .try_resource::<LogicFns>()
            .map(|f| f.clone())
            .unwrap_or_default();
        let world = &self.world;
        let holds = |c: &mudwright_content::CompiledCondition| condition_holds(world, &fns, c);
        regions.streaming_mut().refresh(
            &holds,
            &mut self.assets,
            &mut self.pool,
            &self.source.places,
        );
    }

    /// The Hold check, also run at the start of render-extract outside Edit.
    pub fn hold_check(&mut self) -> Option<Request> {
        if self.surroundings_loaded() {
            return None;
        }
        if let Some(r) = self.regions.as_mut() {
            r.streaming_mut().raise_required(&mut self.assets);
        }
        Some(
            Request::new(
                Target::State(StateId::HOLD),
                RequestKind::Hold,
                "surroundings",
            )
            .0,
        )
    }

    /// Teleports the player; the load set updates at once.
    pub fn teleport(&mut self, to: Vec3) {
        if let Some(e) = self.player {
            self.world.teleport(e, Transform::from_translation(to));
        }
        self.bound.arrived(to);
        self.teleported = true;
        self.update();
    }

    /// Moves the streaming focus: the load set updates from it at once, and the returned
    /// request enters Hold if its required areas aren't loaded (ENG-WORLD-045).
    pub fn set_focus(&mut self, focus: Focus) -> Option<Request> {
        self.focus = focus;
        self.update();
        self.hold_check()
    }

    /// Crosses the transition point placed as `entity` (`<place>#<name>`): the old region
    /// unloads, the target becomes active, and the returned request enters Hold, not
    /// Loading, until the target's surroundings are loaded (ENG-WORLD-002).
    pub fn cross(&mut self, entity: &str) -> Option<Request> {
        let regions = self.regions.as_mut()?;
        let point = regions
            .streaming()
            .table()
            .transitions
            .iter()
            .find(|t| t.entity == entity)?
            .clone();
        // Entering a region checks its areas' conditions.
        let world_vars = self
            .world
            .try_resource::<LogicFns>()
            .map(|f| f.clone())
            .unwrap_or_default();
        let snapshot: BTreeMap<String, BTreeSet<String>> = self
            .source
            .tables
            .iter()
            .map(|(r, t)| {
                let active = t
                    .areas
                    .values()
                    .filter(|a| {
                        a.condition
                            .as_ref()
                            .is_none_or(|c| condition_holds(&self.world, &world_vars, c))
                    })
                    .map(|a| a.id.clone())
                    .collect();
                (r.clone(), active)
            })
            .collect();
        let active = |t: &AreaTable| snapshot.get(&t.region).cloned().unwrap_or_default();
        regions.cross(
            &point,
            &mut self.world,
            &mut self.assets,
            &mut self.pool,
            &self.source.places,
            &active,
        );
        self.bound.arrived(point.target_position);
        self.teleported = true;
        self.hold_check()
    }

    /// The request a load failure makes: Main menu with the error (ENG-LOOP-009).
    pub fn load_failure(error: String) -> Request {
        Request::new(
            Target::State(StateId::MAIN_MENU),
            RequestKind::LoadFailure,
            "loading",
        )
        .0
        .with_payload(ShownError(error))
    }
}

#[cfg(test)]
mod tests;
