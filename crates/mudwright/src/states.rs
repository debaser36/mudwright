//! The application states and their transitions (ENG-LOOP, State model; Transitions).
//! The facade owns this state machine; requests reach it in batches at the two
//! application points of the frame sequence.

use std::any::{Any, TypeId};
use std::cell::Cell;
use std::collections::HashSet;
use std::fmt;
use std::panic::Location;
use std::rc::Rc;

use mudwright_platform::ActionSetId;

/// A registered application state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StateId(u32);

impl StateId {
    /// Boot: startup work until the main menu.
    pub const BOOT: Self = Self(0);
    /// Main menu.
    pub const MAIN_MENU: Self = Self(1);
    /// Loading a new game or a save.
    pub const LOADING: Self = Self(2);
    /// Play: the one built-in state that runs ticks.
    pub const PLAY: Self = Self(3);
    /// Paused.
    pub const PAUSED: Self = Self(4);
    /// Hold: waiting for the surroundings the player needs.
    pub const HOLD: Self = Self(5);
    /// Edit mode (development builds).
    pub const EDIT: Self = Self(6);
    /// Exit: waits for a save being written, then shuts down.
    pub const EXIT: Self = Self(7);

    fn index(self) -> usize {
        self.0 as usize
    }
}

/// The payload a request for Loading carries: what to load.
#[derive(Debug, Clone, PartialEq)]
pub enum LoadTarget {
    /// A new game.
    NewGame,
    /// A checked save, which only the save check creates (ENG-LOOP-024).
    Save(std::rc::Rc<mudwright_world::CheckedSave>),
}

/// The optional payload of a request for Main menu or Edit: an error to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownError(pub String);

/// The optional payload of an Exit request: a fatal error, shown after any pending save. It
/// holds a message by text key (ENG-LOC-001), shown from the `engine` root if that root has
/// the key, else from the active content, and the text values the message passes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FatalError {
    /// The message's text key, such as `text.save_disk_full`.
    pub key: String,
    /// The values passed to the message, by name.
    pub values: Vec<(String, String)>,
}

impl FatalError {
    /// The message `key`, without values.
    pub fn new(key: &str) -> Self {
        Self {
            key: key.to_owned(),
            values: Vec::new(),
        }
    }

    /// Passes `value` as the message's value `name`.
    #[must_use]
    pub fn with(mut self, name: &str, value: &str) -> Self {
        self.values.push((name.to_owned(), value.to_owned()));
        self
    }
}

/// The payload a state declares for requests that enter it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PayloadDecl {
    type_id: TypeId,
    type_name: &'static str,
    required: bool,
}

impl PayloadDecl {
    /// A payload of type `T`, required or optional.
    pub fn of<T: Any>(required: bool) -> Self {
        Self {
            type_id: TypeId::of::<T>(),
            type_name: std::any::type_name::<T>(),
            required,
        }
    }
}

/// What a hook receives.
pub struct HookCx<'a> {
    /// Whether the transition is a resume.
    pub resume: bool,
    /// Whether a world is present; the hook receives the world itself once the facade
    /// holds one.
    pub world_present: bool,
    /// The request's payload, of the declared type; a resume carries none.
    pub payload: Option<&'a dyn Any>,
    /// Requests made here; they form part of the next batch (ENG-LOOP-006).
    pub requests: &'a mut Vec<Request>,
    /// What the transition does to a play test: Edit's on-enter work restores the snapshot
    /// when it stops one, and Play's serializes it when it starts one (ENG-LOOP, Edit).
    pub play_test: PlayTestChange,
}

/// What a transition does to a play test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlayTestChange {
    /// Nothing.
    #[default]
    None,
    /// It starts one: Edit to Play.
    Starts,
    /// It stops one: Edit entered during a play test.
    Stops,
}

/// An on-enter or on-exit hook.
pub type Hook = Box<dyn FnMut(&mut HookCx<'_>)>;

/// The declaration of an application state (ENG-LOOP, State model).
pub struct StateDecl {
    /// The unique name.
    pub name: String,
    /// Whether step 3 runs.
    pub runs_ticks: bool,
    /// Whether the state may be entered only with a world present.
    pub world_required: bool,
    /// The action sets the state enables, in priority order.
    pub action_sets: Vec<ActionSetId>,
    /// The screens active in the state, the bottom of the screen stack first (ENG-UI,
    /// Screens and focus).
    pub screens: Vec<String>,
    /// Whether the state can be left by a resume.
    pub resumable: bool,
    /// The payload of requests for this state.
    pub payload: Option<PayloadDecl>,
    /// Run when the state is entered, after the engine's own work for a built-in state.
    pub on_enter: Option<Hook>,
    /// Run when the state is left, before the engine's own work for a built-in state.
    pub on_exit: Option<Hook>,
}

impl StateDecl {
    /// A state with the given name and tick setting, requiring no world, not resumable,
    /// without payload or hooks.
    pub fn new(name: &str, runs_ticks: bool) -> Self {
        Self {
            name: name.to_owned(),
            runs_ticks,
            world_required: false,
            action_sets: Vec::new(),
            screens: Vec::new(),
            resumable: false,
            payload: None,
            on_enter: None,
            on_exit: None,
        }
    }
}

impl fmt::Debug for StateDecl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StateDecl")
            .field("name", &self.name)
            .field("runs_ticks", &self.runs_ticks)
            .field("world_required", &self.world_required)
            .field("resumable", &self.resumable)
            .finish_non_exhaustive()
    }
}

/// A request's target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A named state.
    State(StateId),
    /// The current state's resume target.
    Resume,
}

/// A request's kind; only the facade makes hold and load-failure requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestKind {
    Normal,
    Hold,
    LoadFailure,
}

/// The status of a request, read through its ticket (ENG-LOOP-057).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestStatus {
    /// Not resolved yet, or carried by Hold.
    Pending,
    Applied,
    Invalid,
    Superseded,
}

/// The requester's view of a request's status.
#[derive(Debug, Clone)]
pub struct Ticket(Rc<Cell<RequestStatus>>);

impl Ticket {
    /// The request's status.
    pub fn status(&self) -> RequestStatus {
        self.0.get()
    }
}

/// A transition request.
pub struct Request {
    target: Target,
    kind: RequestKind,
    source: String,
    payload: Option<Box<dyn Any>>,
    status: Rc<Cell<RequestStatus>>,
    /// For a hold request converted from another: the request Hold applies when the
    /// surroundings are loaded.
    carried: Option<Box<Request>>,
    /// For a carried request: its destination and the state it was made in.
    carried_from: Option<(StateId, StateId)>,
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("target", &self.target)
            .field("kind", &self.kind)
            .field("source", &self.source)
            .field("status", &self.status.get())
            .finish_non_exhaustive()
    }
}

impl Request {
    /// A request for a state, with its ticket.
    pub fn to(target: StateId, source: &str) -> (Self, Ticket) {
        Self::new(Target::State(target), RequestKind::Normal, source)
    }

    /// A resume, with its ticket.
    pub fn resume(source: &str) -> (Self, Ticket) {
        Self::new(Target::Resume, RequestKind::Normal, source)
    }

    /// A request of any kind; the facade makes hold and load-failure requests.
    pub fn new(target: Target, kind: RequestKind, source: &str) -> (Self, Ticket) {
        let status = Rc::new(Cell::new(RequestStatus::Pending));
        let ticket = Ticket(status.clone());
        (
            Self {
                target,
                kind,
                source: source.to_owned(),
                payload: None,
                status,
                carried: None,
                carried_from: None,
            },
            ticket,
        )
    }

    /// The same request carrying a payload.
    pub fn with_payload(mut self, payload: impl Any) -> Self {
        self.payload = Some(Box::new(payload));
        self
    }

    /// The target.
    pub fn target(&self) -> Target {
        self.target
    }

    /// The kind.
    pub fn kind(&self) -> RequestKind {
        self.kind
    }

    fn set(&self, status: RequestStatus) {
        self.status.set(status);
        if let Some(c) = &self.carried {
            c.set(status);
        }
    }

    fn fatal_error(&self) -> Option<&FatalError> {
        self.payload.as_ref()?.downcast_ref::<FatalError>()
    }
}

/// What applying a transition did, for the frame sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    /// The state left.
    pub from: StateId,
    /// The state entered.
    pub to: StateId,
    /// Whether it was a resume.
    pub resume: bool,
    /// Whether the frame is an entry frame: the target runs ticks.
    pub entry_frame: bool,
    /// Whether the transition unloaded the world.
    pub unloads_world: bool,
    /// Whether it started a play test.
    pub starts_play_test: bool,
}

struct State {
    decl: StateDecl,
    registered_at: &'static Location<'static>,
    /// The game's hooks for a built-in state, run after the engine's work on enter and
    /// before it on exit.
    game_enter: Option<Hook>,
    game_exit: Option<Hook>,
}

/// The state machine.
pub struct States {
    states: Vec<State>,
    allowed: HashSet<(StateId, StateId)>,
    current: StateId,
    resume_targets: Vec<Option<StateId>>,
    world_present: bool,
    surroundings_missing: bool,
    play_test: bool,
    /// What the transition being applied does to a play test, for its hooks.
    play_test_change: PlayTestChange,
    /// The request Hold applies when it ends, if Hold was entered by a converted one.
    held: Option<Request>,
    /// The fatal errors Exit received, in request order.
    exit_errors: Vec<FatalError>,
    /// Requests the hooks made, for the next batch.
    next_batch: Vec<Request>,
    /// What each state's engine on-enter work did, in order, for tests and the log.
    pub(crate) work_log: Vec<String>,
}

impl fmt::Debug for States {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("States")
            .field("current", &self.name(self.current))
            .field("world_present", &self.world_present)
            .field("play_test", &self.play_test)
            .finish_non_exhaustive()
    }
}

impl Default for States {
    fn default() -> Self {
        Self::new()
    }
}

impl States {
    /// The built-in states and transitions, in Boot. Edit is entered only in a build with
    /// the editor (ENG-GOAL-017).
    #[track_caller]
    pub fn new() -> Self {
        Self::with_editor(crate::edit_entry::EDITOR_BUILT)
    }

    /// The built-in states and transitions, with those into Edit only if `editor`.
    #[track_caller]
    pub(crate) fn with_editor(editor: bool) -> Self {
        let mut s = Self {
            states: Vec::new(),
            allowed: HashSet::new(),
            current: StateId::BOOT,
            resume_targets: Vec::new(),
            world_present: false,
            surroundings_missing: false,
            play_test: false,
            play_test_change: PlayTestChange::None,
            held: None,
            exit_errors: Vec::new(),
            next_batch: Vec::new(),
            work_log: Vec::new(),
        };
        let built_in = |name: &str, ticks: bool, world: bool, resumable: bool| {
            let mut d = StateDecl::new(name, ticks);
            d.world_required = world;
            d.resumable = resumable;
            d
        };
        let mut main_menu = built_in("main_menu", false, false, false);
        main_menu.payload = Some(PayloadDecl::of::<ShownError>(false));
        let mut loading = built_in("loading", false, false, false);
        loading.payload = Some(PayloadDecl::of::<LoadTarget>(true));
        let mut edit = built_in("edit", false, false, false);
        edit.payload = Some(PayloadDecl::of::<ShownError>(false));
        let mut exit = built_in("exit", false, false, false);
        exit.payload = Some(PayloadDecl::of::<FatalError>(false));
        for decl in [
            built_in("boot", false, false, false),
            main_menu,
            loading,
            built_in("play", true, true, false),
            built_in("paused", false, true, true),
            built_in("hold", false, true, true),
            edit,
            exit,
        ] {
            s.register(decl);
        }
        use StateId as S;
        if editor {
            s.allowed.insert((S::BOOT, S::EDIT));
            s.allowed.insert((S::MAIN_MENU, S::EDIT));
        }
        for (from, to) in [
            (S::BOOT, S::MAIN_MENU),
            (S::MAIN_MENU, S::LOADING),
            (S::PLAY, S::LOADING),
            (S::PAUSED, S::LOADING),
            (S::LOADING, S::PLAY),
            (S::PLAY, S::PAUSED),
            (S::PAUSED, S::PLAY),
            (S::HOLD, S::PAUSED),
            (S::PAUSED, S::MAIN_MENU),
            (S::HOLD, S::MAIN_MENU),
            (S::EDIT, S::PLAY),
            (S::EDIT, S::MAIN_MENU),
        ] {
            s.allowed.insert((from, to));
        }
        s
    }

    /// Registers a game state. A duplicate name is a bug and panics, naming both
    /// registrations (ENG-LOOP-015).
    #[track_caller]
    pub fn register(&mut self, decl: StateDecl) -> StateId {
        let here = Location::caller();
        if let Some(first) = self.states.iter().find(|s| s.decl.name == decl.name) {
            panic!(
                "application state `{}` registered twice: at {} and at {}",
                decl.name, first.registered_at, here
            );
        }
        let id = StateId(u32::try_from(self.states.len()).expect("too many states"));
        self.states.push(State {
            decl,
            registered_at: here,
            game_enter: None,
            game_exit: None,
        });
        self.resume_targets.push(None);
        id
    }

    /// The state registered under `name`.
    pub fn id(&self, name: &str) -> Option<StateId> {
        self.states
            .iter()
            .position(|s| s.decl.name == name)
            .map(|i| StateId(i as u32))
    }

    /// Allows a transition to or from a game state. Naming a state that isn't registered
    /// is a bug and panics, naming it.
    pub fn allow(&mut self, from: &str, to: &str) {
        let find = |name: &str| {
            self.id(name)
                .unwrap_or_else(|| panic!("transition names unregistered state `{name}`"))
        };
        let (from, to) = (find(from), find(to));
        self.allowed.insert((from, to));
    }

    /// Sets the action sets a state enables, in priority order; the game supplies them for
    /// the built-in states.
    pub fn set_action_sets(&mut self, state: StateId, sets: Vec<ActionSetId>) {
        self.states[state.index()].decl.action_sets = sets;
    }

    /// Sets the screens a state shows, as a game does for the built-in states.
    pub fn set_screens(&mut self, state: StateId, screens: &[&str]) {
        self.states[state.index()].decl.screens = screens.iter().map(|&s| s.to_owned()).collect();
    }

    /// Sets the engine's own on-enter work for a built-in state, which runs before the
    /// game's hook (ENG-LOOP-060).
    pub fn engine_on_enter(&mut self, state: StateId, hook: Hook) {
        self.states[state.index()].decl.on_enter = Some(hook);
    }

    /// Adds the game's on-enter hook to a built-in state; it runs after the engine's work.
    pub fn on_enter(&mut self, state: StateId, hook: Hook) {
        self.states[state.index()].game_enter = Some(hook);
    }

    /// Adds the game's on-exit hook to a built-in state; it runs before the engine's work.
    pub fn on_exit(&mut self, state: StateId, hook: Hook) {
        self.states[state.index()].game_exit = Some(hook);
    }

    /// The current state.
    pub fn current(&self) -> StateId {
        self.current
    }

    /// A state's name.
    pub fn name(&self, state: StateId) -> &str {
        &self.states[state.index()].decl.name
    }

    /// A state's declaration.
    pub fn decl(&self, state: StateId) -> &StateDecl {
        &self.states[state.index()].decl
    }

    /// Whether the current state runs ticks.
    pub fn runs_ticks(&self) -> bool {
        self.decl(self.current).runs_ticks
    }

    /// Whether a world is present.
    pub fn world_present(&self) -> bool {
        self.world_present
    }

    /// Sets whether a world is present; the facade's loading and unloading report it.
    pub fn set_world_present(&mut self, present: bool) {
        self.world_present = present;
    }

    /// Sets the most recent surroundings reading: whether the surroundings the player
    /// needs are missing (ENG-LOOP, Hold).
    pub fn set_surroundings_missing(&mut self, missing: bool) {
        self.surroundings_missing = missing;
    }

    /// Whether a play test runs.
    pub fn play_test(&self) -> bool {
        self.play_test
    }

    /// The current state's resume target.
    pub fn resume_target(&self) -> Option<StateId> {
        self.resume_targets[self.current.index()]
    }

    /// The fatal errors Exit received, in request order.
    pub fn exit_errors(&self) -> &[FatalError] {
        &self.exit_errors
    }

    /// The request Hold carries, if Hold was entered in place of another request.
    pub fn held_request(&self) -> Option<&Request> {
        self.held.as_ref()
    }

    /// Where a resume from the current state goes, if valid (ENG-LOOP, Resume).
    fn resume_destination(&self) -> Option<StateId> {
        if !self.decl(self.current).resumable {
            return None;
        }
        let target = self.resume_target()?;
        let never = [
            StateId::BOOT,
            StateId::LOADING,
            StateId::EDIT,
            StateId::EXIT,
        ];
        if never.contains(&target) {
            return None;
        }
        (!self.decl(target).world_required || self.world_present).then_some(target)
    }

    /// Whether a request is valid against the current state; `Err` names why not.
    fn check(&self, r: &Request) -> Result<StateId, String> {
        if self.current == StateId::EXIT {
            return Err("no transition leaves Exit".to_owned());
        }
        let to = match r.target {
            Target::Resume => {
                return self
                    .resume_destination()
                    .ok_or_else(|| "the current state can't be resumed from".to_owned());
            }
            Target::State(to) => to,
        };
        if to.index() >= self.states.len() {
            return Err("the target isn't registered".to_owned());
        }
        let ticks_here = self.runs_ticks();
        let allowed = self.allowed.contains(&(self.current, to))
            || to == StateId::EXIT
            || (r.kind == RequestKind::LoadFailure)
            || (r.kind == RequestKind::Hold
                && to == StateId::HOLD
                && (ticks_here || r.carried.is_some()))
            || (self.play_test && to == StateId::EDIT);
        if !allowed {
            return Err("the transition isn't allowed".to_owned());
        }
        let decl = self.decl(to);
        if decl.world_required && !self.world_present {
            return Err("the target requires a world and none is present".to_owned());
        }
        match (decl.payload, &r.payload) {
            (Some(p), None) if p.required => {
                return Err(format!(
                    "the target requires a payload of type {}",
                    p.type_name
                ));
            }
            (Some(p), Some(payload)) if (**payload).type_id() != p.type_id => {
                return Err(format!("the payload isn't of type {}", p.type_name));
            }
            (None, Some(_)) => return Err("the target takes no payload".to_owned()),
            _ => {}
        }
        Ok(to)
    }

    /// Resolves the batch of one application point and applies at most one transition
    /// (ENG-LOOP, Resolving a batch). Requests the hooks of an earlier transition made come
    /// first in the batch.
    pub fn resolve(&mut self, batch: Vec<Request>) -> Option<Applied> {
        let mut batch: Vec<Request> = std::mem::take(&mut self.next_batch)
            .into_iter()
            .chain(batch)
            .collect();
        // 1. During a play test, Main menu becomes Edit.
        if self.play_test {
            for r in &mut batch {
                if r.target == Target::State(StateId::MAIN_MENU) {
                    r.target = Target::State(StateId::EDIT);
                }
            }
        }
        // A plain Hold request is the post-tick check finding the surroundings missing in this
        // tick: the batch's other requests convert as if the reading were already in.
        if batch
            .iter()
            .any(|r| r.kind == RequestKind::Hold && r.carried.is_none())
        {
            self.surroundings_missing = true;
        }
        // In Exit: Exit requests are ignored, or add their fatal error.
        if self.current == StateId::EXIT {
            for r in batch {
                if r.target == Target::State(StateId::EXIT) {
                    if let Some(e) = r.fatal_error() {
                        self.exit_errors.push(e.clone());
                        r.set(RequestStatus::Applied);
                    } else {
                        log::debug!("exit request from {} ignored in Exit", r.source);
                        r.set(RequestStatus::Superseded);
                    }
                } else {
                    log::warn!(
                        "invalid transition request from {} for {:?} in exit: no transition leaves Exit",
                        r.source,
                        self.target_name(r.target)
                    );
                    r.set(RequestStatus::Invalid);
                }
            }
            return None;
        }
        // 2. Validity.
        let mut valid: Vec<(Request, StateId)> = Vec::new();
        for r in batch {
            match self.check(&r) {
                Ok(to) => valid.push((r, to)),
                Err(why) => {
                    log::warn!(
                        "invalid transition request from {} for {} in {}: {why}",
                        r.source,
                        self.target_name(r.target),
                        self.name(self.current)
                    );
                    r.set(RequestStatus::Invalid);
                }
            }
        }
        // 3. Conversion to hold requests while the surroundings are missing.
        let converting = self.world_present
            && self.surroundings_missing
            && ![StateId::HOLD, StateId::LOADING].contains(&self.current);
        if converting {
            for entry in &mut valid {
                let (r, to) = entry;
                let starts_play_test = self.current == StateId::EDIT && *to == StateId::PLAY;
                if r.kind == RequestKind::Normal && self.decl(*to).runs_ticks && !starts_play_test {
                    let (mut hold, _) =
                        Request::new(Target::State(StateId::HOLD), RequestKind::Hold, &r.source);
                    hold.status = r.status.clone();
                    let (placeholder, _) = Request::to(*to, "");
                    let mut original = std::mem::replace(r, placeholder);
                    original.carried_from = Some((*to, self.current));
                    hold.carried = Some(Box::new(original));
                    *r = hold;
                    *to = StateId::HOLD;
                }
            }
        }
        // 4. One request is applied.
        let pick = valid
            .iter()
            .position(|(_, to)| *to == StateId::EXIT)
            .map(|first_exit| {
                valid
                    .iter()
                    .position(|(r, to)| *to == StateId::EXIT && r.fatal_error().is_some())
                    .unwrap_or(first_exit)
            })
            .or_else(|| {
                valid
                    .iter()
                    .position(|(r, _)| r.kind == RequestKind::LoadFailure)
            })
            .or_else(|| {
                valid
                    .iter()
                    .position(|(r, _)| r.kind == RequestKind::Hold && r.carried.is_some())
                    .or_else(|| valid.iter().position(|(r, _)| r.kind == RequestKind::Hold))
            })
            .or(if valid.is_empty() { None } else { Some(0) })?;
        // An applied Exit keeps every fatal error of the batch's Exit requests, in
        // request order.
        let fatal: Vec<FatalError> = valid
            .iter()
            .filter(|(_, to)| *to == StateId::EXIT)
            .filter_map(|(r, _)| r.fatal_error().cloned())
            .collect();
        let (chosen, to) = valid.remove(pick);
        // 5. The others are superseded.
        for (r, _) in valid {
            log::info!(
                "transition request from {} for {} superseded",
                r.source,
                self.target_name(r.target)
            );
            r.set(RequestStatus::Superseded);
        }
        if to == StateId::EXIT {
            self.exit_errors.extend(fatal);
        }
        Some(self.apply(chosen, to))
    }

    fn target_name(&self, target: Target) -> String {
        match target {
            Target::Resume => match self.resume_target() {
                Some(to) => format!("resume to {}", self.name(to)),
                None => "resume".to_owned(),
            },
            Target::State(s) if s.index() < self.states.len() => self.name(s).to_owned(),
            Target::State(s) => format!("unregistered state {}", s.0),
        }
    }

    /// Runs Exit's on-exit hooks, the ones that run at shutdown rather than on a
    /// transition: the game's, then the engine's.
    pub fn run_exit_hooks(&mut self) {
        self.run_hook(StateId::EXIT, false, false, None);
    }

    /// Ends Hold once the surroundings are loaded: by applying the carried request, or
    /// by a resume (ENG-LOOP-032).
    pub fn end_hold(&mut self) -> Option<Applied> {
        if self.current != StateId::HOLD {
            return None;
        }
        self.surroundings_missing = false;
        match self.held.take() {
            Some(r) => {
                let (to, made_in) = r.carried_from.unwrap_or((StateId::PLAY, StateId::HOLD));
                Some(self.apply_from(r, to, made_in))
            }
            None => {
                let to = self.resume_destination()?;
                let (r, _) = Request::resume("hold");
                Some(self.apply(r, to))
            }
        }
    }

    fn run_hook(&mut self, state: StateId, enter: bool, resume: bool, payload: Option<&dyn Any>) {
        let mut requests = Vec::new();
        let world_present = self.world_present;
        let change = self.play_test_change;
        let s = &mut self.states[state.index()];
        let (decl_hook, game_hook) = if enter {
            (&mut s.decl.on_enter, &mut s.game_enter)
        } else {
            (&mut s.decl.on_exit, &mut s.game_exit)
        };
        for hook in [decl_hook, game_hook].into_iter().flatten() {
            let mut cx = HookCx {
                resume,
                world_present,
                payload,
                requests: &mut requests,
                play_test: change,
            };
            hook(&mut cx);
        }
        self.next_batch.extend(requests);
    }

    /// The engine's on-enter work for a built-in state, as far as the state machine
    /// models it; it runs before the game's hook (ENG-LOOP-060).
    fn engine_enter(&mut self, to: StateId, unloads_world: bool) {
        if unloads_world {
            self.world_present = false;
            self.drop_held();
            self.work_log
                .push(format!("{}: unloaded the world", self.name(to)));
        }
        match to {
            StateId::LOADING => {
                self.world_present = true;
                self.work_log.push("loading: started loading".to_owned());
            }
            StateId::EDIT => {
                self.world_present = true;
                self.work_log
                    .push("edit: loaded the world to edit".to_owned());
            }
            StateId::EXIT => self.drop_held(),
            _ => {}
        }
    }

    /// Drops the request Hold carries, which then reads superseded.
    fn drop_held(&mut self) {
        if let Some(r) = self.held.take() {
            r.set(RequestStatus::Superseded);
        }
    }

    fn apply(&mut self, chosen: Request, to: StateId) -> Applied {
        let from = self.current;
        self.apply_from(chosen, to, from)
    }

    /// Applies a transition; `made_in` is the state recorded as the resume target, which
    /// for a request Hold carried is the state the request was made in.
    fn apply_from(&mut self, chosen: Request, to: StateId, made_in: StateId) -> Applied {
        let from = self.current;
        let resume = chosen.target == Target::Resume;
        let unloads_world = self.world_present
            && [StateId::MAIN_MENU, StateId::LOADING, StateId::EDIT].contains(&to)
            && !(from == StateId::LOADING && to == StateId::LOADING);
        let starts_play_test = from == StateId::EDIT && to == StateId::PLAY;
        self.play_test_change = if starts_play_test {
            PlayTestChange::Starts
        } else if self.play_test && to == StateId::EDIT {
            PlayTestChange::Stops
        } else {
            PlayTestChange::None
        };
        // The current state's on-exit hook.
        self.run_hook(from, false, resume, None);
        if !resume {
            self.resume_targets[to.index()] = Some(made_in);
        }
        self.current = to;
        if to == StateId::EDIT {
            self.play_test = false;
        }
        if starts_play_test {
            self.play_test = true;
        }
        let entry_frame = self.decl(to).runs_ticks;
        // The engine's work, then the target's on-enter hooks.
        self.engine_enter(to, unloads_world);
        let mut chosen = chosen;
        let payload = chosen.payload.take();
        if to == StateId::HOLD && chosen.carried.is_some() {
            let carried = chosen.carried.take().map(|b| *b);
            chosen.status.set(RequestStatus::Pending);
            self.held = carried;
        } else {
            chosen.set(RequestStatus::Applied);
        }
        self.run_hook(to, true, resume, payload.as_deref());
        self.play_test_change = PlayTestChange::None;
        log::info!(
            "application state: {} -> {}{}",
            self.name(from),
            self.name(to),
            if resume { " (resume)" } else { "" }
        );
        Applied {
            from,
            to,
            resume,
            entry_frame,
            unloads_world,
            starts_play_test,
        }
    }
}

#[cfg(test)]
mod tests;
