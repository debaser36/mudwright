//! The world session: the ECS world, assets, and regions of a loaded world, driven by the
//! application states (ENG-LOOP, Loading and Hold; ENG-WORLD, Load set; Surroundings the
//! player needs).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use mudwright_assets::{Assets, step2};
use mudwright_core::WorkerPool;
use mudwright_core::math::Vec3;
use mudwright_ecs::{Entity, Transform, World};
use mudwright_world::{
    AreaTable, BoundCheck, LogicFns, Places, RefreshRequested, Regions, Slice, condition_holds,
};

use crate::states::{Request, RequestKind, ShownError, StateId, States, Target};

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
        }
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
        self.unload();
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

    /// Builds the new game at its start position. The load set is computed from the start,
    /// so required and always-loaded areas load without a tick, at urgent priority
    /// (ENG-WORLD-035).
    fn build_world(&mut self) {
        self.pending_load = false;
        let (region, start) = self.source.start.clone();
        let mut regions = Regions::new(self.source.tables.clone(), &region);
        if let Some(table) = self.source.tables.get(&region) {
            let active = Self::active_areas(&self.world, table);
            regions.streaming_mut().set_active(active);
        }
        let player = regions.streaming_mut().spawn_player(
            &mut self.world,
            PLAYER_ID,
            Transform::from_translation(start),
        );
        self.player = Some(player);
        self.focus = Focus::Player;
        self.bound.arrived(start);
        regions.update(start, &mut self.assets, &mut self.pool, &self.source.places);
        regions.streaming_mut().raise_required(&mut self.assets);
        self.regions = Some(regions);
    }

    /// Sets whether the player stands on the ground, as physics reports it; the safe
    /// position is sampled only then.
    pub fn set_on_ground(&mut self, on_ground: bool) {
        self.on_ground = on_ground;
    }

    /// The bound check, for a game's out-of-bounds hook.
    pub fn bound_mut(&mut self) -> &mut BoundCheck {
        &mut self.bound
    }

    /// The engine's work when the world unloads: on entering Main menu, or Loading again,
    /// before the game's hooks run (ENG-LOOP-060).
    pub fn unload(&mut self) {
        self.regions = None;
        self.player = None;
        self.world.replace();
    }

    /// Entering Exit cancels queued loading jobs, and none starts afterward (ENG-LOOP-037).
    pub fn exit(&mut self) {
        self.exiting = true;
        self.pool.shutdown();
    }

    /// Step 2: asset results, then spawning and unloading within the state's slice. Returns
    /// a load failure, if one happened.
    pub fn step2(&mut self, state: StateId) -> Option<String> {
        if !self.exiting {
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
        if self.pending_load && state == StateId::LOADING {
            self.build_world();
        }
        if ![StateId::LOADING, StateId::HOLD, StateId::EDIT].contains(&state)
            || self.regions.is_none()
        {
            return (requests, false);
        }
        self.update();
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

    /// Post-tick: the refresh effect if one ran, the bound check, the once-a-second safe
    /// position sample and holder check, the load set every 15 ticks and after a teleport,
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
        if let (Some(player), Some(regions)) = (self.player, self.regions.as_mut()) {
            let warnings = self
                .bound
                .check(&mut self.world, regions.streaming_mut(), player);
            self.reports.extend(warnings);
            if self.ticks.is_multiple_of(SECOND_TICKS) {
                let p = self.world.get::<Transform>(player).map(|t| t.translation);
                if let Some(p) = p {
                    self.bound.sample(p, self.on_ground);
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
