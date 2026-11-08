use std::cell::RefCell;
use std::sync::Mutex;

use super::*;

/// A logger keeping every line with its level, for checking what the state machine logs.
struct Capture(Mutex<Vec<(log::Level, String)>>);

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        self.0
            .lock()
            .unwrap()
            .push((record.level(), record.args().to_string()));
    }
    fn flush(&self) {}
}

static LOG: Capture = Capture(Mutex::new(Vec::new()));

/// Starts capturing and returns a closure counting new lines at a level that contain a
/// text. Tests run in their own processes under nextest, so the log is theirs.
fn capture() -> usize {
    let _ = log::set_logger(&LOG);
    log::set_max_level(log::LevelFilter::Trace);
    LOG.0.lock().unwrap().len()
}

fn logged_since(start: usize, level: log::Level, part: &str) -> usize {
    LOG.0.lock().unwrap()[start..]
        .iter()
        .filter(|(l, t)| *l == level && t.contains(part))
        .count()
}

fn warnings_since(start: usize) -> usize {
    LOG.0.lock().unwrap()[start..]
        .iter()
        .filter(|(l, _)| *l == log::Level::Warn)
        .count()
}

fn go(s: &mut States, to: StateId) -> Ticket {
    let (r, t) = Request::to(to, "test");
    s.resolve(vec![r]);
    t
}

fn resume(s: &mut States) -> Ticket {
    let (r, t) = Request::resume("test");
    s.resolve(vec![r]);
    t
}

/// Boot, Main menu, Loading a new game, then Play.
fn in_play(s: &mut States) {
    if s.current() != StateId::MAIN_MENU {
        go(s, StateId::MAIN_MENU);
    }
    let (r, _) = Request::to(StateId::LOADING, "test");
    s.resolve(vec![r.with_payload(LoadTarget::NewGame)]);
    go(s, StateId::PLAY);
    assert_eq!(s.current(), StateId::PLAY);
}

/// A resumable cutscene state that runs ticks, entered from Play.
fn with_cutscene(s: &mut States) -> StateId {
    let mut d = StateDecl::new("cutscene", true);
    d.world_required = true;
    d.resumable = true;
    let id = s.register(d);
    s.allow("play", "cutscene");
    s.allow("cutscene", "paused");
    s.allow("loading", "cutscene");
    s.allow("boot", "cutscene");
    s.allow("edit", "cutscene");
    id
}

// req: ENG-ARCH-028
#[test]
fn games_register_states_declaring_whether_ticks_run() {
    let mut s = States::new();
    let cutscene = with_cutscene(&mut s);
    let credits = s.register(StateDecl::new("credits", false));
    assert!(s.decl(cutscene).runs_ticks);
    assert!(!s.decl(credits).runs_ticks);
    assert!(!s.decl(StateId::PAUSED).runs_ticks && s.decl(StateId::PLAY).runs_ticks);
    in_play(&mut s);
    let applied = s.resolve(vec![Request::to(cutscene, "test").0]).unwrap();
    assert!(
        applied.entry_frame,
        "entering a state that runs ticks is an entry frame"
    );
    assert!(s.runs_ticks());
}

// req: ENG-LOOP-002
#[test]
fn a_resume_returns_to_where_the_state_was_entered_from() {
    let mut s = States::new();
    let cutscene = with_cutscene(&mut s);
    in_play(&mut s);
    go(&mut s, cutscene);
    go(&mut s, StateId::PAUSED);
    resume(&mut s);
    assert_eq!(s.current(), cutscene);
    resume(&mut s);
    assert_eq!(s.current(), StateId::PLAY);

    // Hold → Paused → resume enters Hold.
    let (r, _) = Request::new(Target::State(StateId::HOLD), RequestKind::Hold, "facade");
    s.resolve(vec![r]);
    assert_eq!(s.current(), StateId::HOLD);
    go(&mut s, StateId::PAUSED);
    resume(&mut s);
    assert_eq!(s.current(), StateId::HOLD);
}

// req: ENG-LOOP-003
#[test]
fn a_batch_with_an_exit_request_enters_exit() {
    let mut s = States::new();
    in_play(&mut s);
    let entered = Rc::new(Cell::new(false));
    let e = entered.clone();
    s.on_enter(StateId::PAUSED, Box::new(move |_| e.set(true)));
    let (paused, pt) = Request::to(StateId::PAUSED, "test");
    let (exit, et) = Request::to(StateId::EXIT, "test");
    s.resolve(vec![paused, exit]);
    assert_eq!(s.current(), StateId::EXIT);
    assert!(!entered.get());
    assert_eq!(
        (pt.status(), et.status()),
        (RequestStatus::Superseded, RequestStatus::Applied)
    );
}

// req: ENG-LOOP-004
#[test]
fn only_the_first_valid_request_is_applied() {
    let start = capture();
    let mut s = States::new();
    let cutscene = with_cutscene(&mut s);
    in_play(&mut s);
    let (c, _) = Request::to(cutscene, "tick");
    let (p, pt) = Request::to(StateId::PAUSED, "tick");
    s.resolve(vec![c, p]);
    assert_eq!(s.current(), cutscene);
    assert_eq!(pt.status(), RequestStatus::Superseded);
    assert_eq!(
        logged_since(start, log::Level::Info, "for paused superseded"),
        1
    );
}

// req: ENG-LOOP-005
#[test]
fn an_invalid_request_leaves_the_state_and_logs_one_warning() {
    let start = capture();
    let mut s = States::new();
    let mut needs_world = StateDecl::new("dungeon", false);
    needs_world.world_required = true;
    let dungeon = s.register(needs_world);
    s.allow("boot", "dungeon");
    // A resume in Boot.
    let t = resume(&mut s);
    assert_eq!(
        (s.current(), t.status()),
        (StateId::BOOT, RequestStatus::Invalid)
    );
    assert_eq!(warnings_since(start), 1);
    assert_eq!(
        logged_since(start, log::Level::Warn, "for resume in boot"),
        1
    );
    // A state that requires a world, with none present.
    let t = go(&mut s, dungeon);
    assert_eq!(
        (s.current(), t.status()),
        (StateId::BOOT, RequestStatus::Invalid)
    );
    assert_eq!(warnings_since(start), 2);
    assert_eq!(
        logged_since(start, log::Level::Warn, "for dungeon in boot"),
        1
    );
    // A payload of the wrong type.
    go(&mut s, StateId::MAIN_MENU);
    let (r, t) = Request::to(StateId::LOADING, "test");
    s.resolve(vec![r.with_payload(42_u32)]);
    assert_eq!(
        (s.current(), t.status()),
        (StateId::MAIN_MENU, RequestStatus::Invalid)
    );
    assert_eq!(warnings_since(start), 3);
    // An Exit request in Exit without a fatal error is logged at debug level only.
    go(&mut s, StateId::EXIT);
    let t = go(&mut s, StateId::EXIT);
    assert_eq!(t.status(), RequestStatus::Superseded);
    assert_eq!(warnings_since(start), 3);
    assert_eq!(logged_since(start, log::Level::Debug, "ignored in Exit"), 1);
}

// req: ENG-LOOP-006
#[test]
fn a_request_from_a_hook_waits_for_the_next_application_point() {
    let mut s = States::new();
    s.on_enter(
        StateId::MAIN_MENU,
        Box::new(|cx| cx.requests.push(Request::to(StateId::EDIT, "hook").0)),
    );
    go(&mut s, StateId::MAIN_MENU);
    assert_eq!(s.current(), StateId::MAIN_MENU);
    // The next frame's step 0 applies it.
    s.resolve(Vec::new());
    assert_eq!(s.current(), StateId::EDIT);
}

// req: ENG-LOOP-015
#[test]
fn a_duplicate_state_name_panics_naming_both_registrations() {
    let message = std::panic::catch_unwind(|| {
        let mut s = States::new();
        s.register(StateDecl::new("cutscene", true));
        s.register(StateDecl::new("cutscene", false));
    })
    .unwrap_err()
    .downcast::<String>()
    .map(|s| *s)
    .unwrap();
    let file = file!();
    assert_eq!(message.matches(file).count(), 2, "{message}");
    let message = std::panic::catch_unwind(|| {
        let mut s = States::new();
        s.allow("play", "credits");
    })
    .unwrap_err()
    .downcast::<String>()
    .map(|s| *s)
    .unwrap();
    assert!(message.contains("`credits`"), "{message}");
}

// req: ENG-LOOP-029
#[test]
fn a_load_failure_outranks_everything_but_exit() {
    let mut s = States::new();
    let cutscene = with_cutscene(&mut s);
    in_play(&mut s);
    let failure = || {
        Request::new(
            Target::State(StateId::MAIN_MENU),
            RequestKind::LoadFailure,
            "loading",
        )
        .0
        .with_payload(ShownError("the save is damaged".to_owned()))
    };
    s.resolve(vec![Request::to(cutscene, "game").0, failure()]);
    assert_eq!(s.current(), StateId::MAIN_MENU);
    in_play(&mut s);
    s.resolve(vec![
        Request::to(cutscene, "game").0,
        failure(),
        Request::to(StateId::EXIT, "quit").0,
    ]);
    assert_eq!(s.current(), StateId::EXIT);
}

// req: ENG-LOOP-035
#[test]
fn the_on_exit_hook_runs_before_the_on_enter_hook() {
    let calls: Rc<RefCell<Vec<&'static str>>> = Rc::default();
    let mut s = States::new();
    for (state, enter, exit) in [
        (StateId::PLAY, "enter play", "exit play"),
        (StateId::PAUSED, "enter paused", "exit paused"),
    ] {
        let c = calls.clone();
        s.on_enter(state, Box::new(move |_| c.borrow_mut().push(enter)));
        let c = calls.clone();
        s.on_exit(state, Box::new(move |_| c.borrow_mut().push(exit)));
    }
    in_play(&mut s);
    go(&mut s, StateId::PAUSED);
    go(&mut s, StateId::PLAY);
    assert_eq!(
        *calls.borrow(),
        [
            "enter play",
            "exit play",
            "enter paused",
            "exit paused",
            "enter play"
        ]
    );
}

// req: ENG-LOOP-046
#[test]
fn a_hold_request_outranks_all_but_exit_and_a_load_failure() {
    let mut s = States::new();
    let cutscene = with_cutscene(&mut s);
    let next = {
        let mut d = StateDecl::new("next_scene", true);
        d.world_required = true;
        s.register(d)
    };
    s.allow("cutscene", "next_scene");
    in_play(&mut s);
    go(&mut s, cutscene);
    // A tick requests the next scene, then teleports into an unloaded area: the Hold check
    // adds a hold request, and the next scene's request is converted too.
    s.set_surroundings_missing(true);
    let (r, ticket) = Request::to(next, "cutscene");
    let (hold, _) = Request::new(Target::State(StateId::HOLD), RequestKind::Hold, "facade");
    s.resolve(vec![r, hold]);
    assert_eq!(s.current(), StateId::HOLD);
    assert_eq!(ticket.status(), RequestStatus::Pending);
    // Once the area is loaded, the next state is the other registered state.
    s.end_hold();
    assert_eq!(s.current(), next);
    assert_eq!(ticket.status(), RequestStatus::Applied);
    // The carried request records the state it was made in as its resume target.
    assert_eq!(s.resume_target(), Some(cutscene));
}

// req: ENG-LOOP-049
#[test]
fn a_resume_is_invalid_in_a_state_that_isnt_resumable() {
    let start = capture();
    let mut s = States::new();
    let cutscene = with_cutscene(&mut s);
    go(&mut s, StateId::MAIN_MENU);
    assert_eq!(resume(&mut s).status(), RequestStatus::Invalid);
    in_play(&mut s);
    assert_eq!(resume(&mut s).status(), RequestStatus::Invalid);
    assert_eq!(s.current(), StateId::PLAY);
    assert_eq!(warnings_since(start), 2);
    // A resumable cutscene returns to where it was entered from, without a payload.
    let payload_seen = Rc::new(Cell::new(true));
    let p = payload_seen.clone();
    s.on_enter(
        StateId::PLAY,
        Box::new(move |cx| p.set(cx.payload.is_some())),
    );
    go(&mut s, cutscene);
    assert_eq!(resume(&mut s).status(), RequestStatus::Applied);
    assert_eq!(s.current(), StateId::PLAY);
    assert!(!payload_seen.get());
}

// req: ENG-LOOP-061
#[test]
fn a_resume_into_boot_loading_or_edit_is_invalid() {
    for from in ["boot", "loading", "edit"] {
        let start = capture();
        let mut s = States::new();
        let cutscene = with_cutscene(&mut s);
        match from {
            "boot" => s.set_world_present(true),
            "loading" => {
                go(&mut s, StateId::MAIN_MENU);
                let (r, _) = Request::to(StateId::LOADING, "test");
                s.resolve(vec![r.with_payload(LoadTarget::NewGame)]);
            }
            _ => {
                go(&mut s, StateId::EDIT);
            }
        }
        go(&mut s, cutscene);
        assert_eq!(s.current(), cutscene, "from {from}");
        let t = resume(&mut s);
        assert_eq!(t.status(), RequestStatus::Invalid, "from {from}");
        assert_eq!(s.current(), cutscene);
        assert_eq!(
            logged_since(
                start,
                log::Level::Warn,
                &format!("for resume to {from} in cutscene")
            ),
            1,
            "from {from}"
        );
    }
}

// req: ENG-LOOP-050
#[test]
fn a_fatal_error_is_never_lost_to_another_exit_request() {
    let mut s = States::new();
    in_play(&mut s);
    let fatal = |text: &str| {
        Request::to(StateId::EXIT, "test")
            .0
            .with_payload(FatalError(text.to_owned()))
    };
    s.resolve(vec![
        Request::to(StateId::EXIT, "quit").0,
        fatal("disk full"),
    ]);
    assert_eq!(s.current(), StateId::EXIT);
    assert_eq!(s.exit_errors(), [FatalError("disk full".to_owned())]);
    // One made in Exit is added.
    let (r, t) = Request::to(StateId::EXIT, "test");
    s.resolve(vec![r.with_payload(FatalError("device lost".to_owned()))]);
    assert_eq!(t.status(), RequestStatus::Applied);
    assert_eq!(s.exit_errors().len(), 2);
    // Two in one batch are kept in request order.
    let mut s = States::new();
    s.resolve(vec![fatal("first"), fatal("second")]);
    assert_eq!(
        s.exit_errors(),
        [
            FatalError("first".to_owned()),
            FatalError("second".to_owned())
        ]
    );
}

// req: ENG-LOOP-057
#[test]
fn the_requester_reads_its_requests_status() {
    let mut s = States::new();
    in_play(&mut s);
    // Paused in the same tick as a teleport into an unloaded area: superseded by Hold.
    let (p, t) = Request::to(StateId::PAUSED, "screen");
    assert_eq!(t.status(), RequestStatus::Pending);
    s.set_surroundings_missing(true);
    let (hold, _) = Request::new(Target::State(StateId::HOLD), RequestKind::Hold, "facade");
    let start = capture();
    s.resolve(vec![p, hold]);
    assert_eq!(t.status(), RequestStatus::Superseded);
    assert_eq!(
        logged_since(start, log::Level::Info, "from screen for paused superseded"),
        1
    );
    // An unregistered state is invalid.
    let (bogus, t) = Request::new(Target::State(StateId(99)), RequestKind::Normal, "screen");
    s.resolve(vec![bogus]);
    assert_eq!(t.status(), RequestStatus::Invalid);
    // Play from Paused while the surroundings are missing: pending while Hold carries it,
    // applied once Hold ends in Play.
    go(&mut s, StateId::PAUSED);
    let t = go(&mut s, StateId::PLAY);
    assert_eq!(s.current(), StateId::HOLD);
    assert_eq!(t.status(), RequestStatus::Pending);
    s.end_hold();
    assert_eq!(
        (s.current(), t.status()),
        (StateId::PLAY, RequestStatus::Applied)
    );
    // The same request reads superseded when a load failure ends that Hold.
    s.set_surroundings_missing(true);
    go(&mut s, StateId::PAUSED);
    let t = go(&mut s, StateId::PLAY);
    assert_eq!(t.status(), RequestStatus::Pending);
    let (failure, _) = Request::new(
        Target::State(StateId::MAIN_MENU),
        RequestKind::LoadFailure,
        "loading",
    );
    s.resolve(vec![failure]);
    assert_eq!(s.current(), StateId::MAIN_MENU);
    assert_eq!(t.status(), RequestStatus::Superseded);
}

// req: ENG-LOOP-060
#[test]
fn the_engines_on_enter_work_runs_before_the_games_hook() {
    let mut s = States::new();
    let seen: Rc<RefCell<Vec<bool>>> = Rc::default();
    let w = seen.clone();
    s.on_enter(
        StateId::MAIN_MENU,
        Box::new(move |cx| w.borrow_mut().push(cx.world_present)),
    );
    in_play(&mut s);
    go(&mut s, StateId::PAUSED);
    go(&mut s, StateId::MAIN_MENU);
    // The engine unloaded the world before the game's hook ran.
    assert!(!s.world_present());
    assert_eq!(
        s.work_log.last().map(String::as_str),
        Some("main_menu: unloaded the world")
    );
    // Entered from Boot and from Paused: neither hook finds a world.
    assert_eq!(*seen.borrow(), [false, false]);
    // Loading entered from Play finds the old world unloaded before it starts loading.
    let mut s = States::new();
    in_play(&mut s);
    let (r, _) = Request::to(StateId::LOADING, "test");
    s.resolve(vec![r.with_payload(LoadTarget::Save("slot1".to_owned()))]);
    let n = s.work_log.len();
    assert_eq!(
        s.work_log[n - 2..],
        ["loading: unloaded the world", "loading: started loading"]
    );
}

// req: ENG-LOOP-042
#[test]
fn during_a_play_test_main_menu_becomes_edit_keeping_its_error() {
    let mut s = States::new();
    go(&mut s, StateId::EDIT);
    let applied = s
        .resolve(vec![Request::to(StateId::PLAY, "editor").0])
        .unwrap();
    assert!(applied.starts_play_test && s.play_test());
    go(&mut s, StateId::PAUSED);
    let error = Rc::new(RefCell::new(None));
    let e = error.clone();
    s.on_enter(
        StateId::EDIT,
        Box::new(move |cx| {
            *e.borrow_mut() = cx
                .payload
                .and_then(|p| p.downcast_ref::<ShownError>())
                .cloned();
        }),
    );
    go(&mut s, StateId::MAIN_MENU);
    assert_eq!(s.current(), StateId::EDIT);
    assert!(!s.play_test());
    // A load failure in Hold during a play test enters Edit and shows the error.
    s.resolve(vec![Request::to(StateId::PLAY, "editor").0]);
    let (hold, _) = Request::new(Target::State(StateId::HOLD), RequestKind::Hold, "facade");
    s.resolve(vec![hold]);
    assert_eq!(s.current(), StateId::HOLD);
    let (failure, _) = Request::new(
        Target::State(StateId::MAIN_MENU),
        RequestKind::LoadFailure,
        "loading",
    );
    s.resolve(vec![
        failure.with_payload(ShownError("area missing".to_owned())),
    ]);
    assert_eq!(s.current(), StateId::EDIT);
    assert_eq!(*error.borrow(), Some(ShownError("area missing".to_owned())));
}

// req: ENG-LOOP-032
#[test]
fn hold_ends_by_a_resume_or_the_carried_request_once_loaded() {
    let mut s = States::new();
    let cutscene = with_cutscene(&mut s);
    in_play(&mut s);
    go(&mut s, cutscene);
    // A teleport from the cutscene: the facade's hold request.
    s.set_surroundings_missing(true);
    s.resolve(vec![
        Request::new(Target::State(StateId::HOLD), RequestKind::Hold, "facade").0,
    ]);
    assert_eq!(s.current(), StateId::HOLD);
    // Loaded in step 2 of frame N: the next step 0 returns to the cutscene.
    s.set_surroundings_missing(false);
    s.end_hold();
    assert_eq!(s.current(), cutscene);
    // Paused during Hold stays current once the area has loaded.
    s.set_surroundings_missing(true);
    s.resolve(vec![
        Request::new(Target::State(StateId::HOLD), RequestKind::Hold, "facade").0,
    ]);
    go(&mut s, StateId::PAUSED);
    s.set_surroundings_missing(false);
    assert_eq!(s.end_hold(), None);
    assert_eq!(s.current(), StateId::PAUSED);
}

// req: ENG-LOOP-051
#[test]
fn a_ticking_request_while_the_surroundings_are_missing_goes_through_hold() {
    let mut s = States::new();
    in_play(&mut s);
    // In Paused, a teleport into an unloaded area, then a resume: Hold, then Play.
    go(&mut s, StateId::PAUSED);
    s.set_surroundings_missing(true);
    resume(&mut s);
    assert_eq!(s.current(), StateId::HOLD);
    assert!(!s.runs_ticks());
    s.end_hold();
    assert_eq!(s.current(), StateId::PLAY);

    // From Play, a request for a state that requires a payload, in the tick of a teleport.
    #[derive(Debug, Clone, PartialEq)]
    struct Scene(&'static str);
    let mut d = StateDecl::new("scene", true);
    d.world_required = true;
    d.resumable = true;
    d.payload = Some(PayloadDecl::of::<Scene>(true));
    type Entries = Rc<RefCell<Vec<(Option<Scene>, bool)>>>;
    let received: Entries = Rc::default();
    let r = received.clone();
    d.on_enter = Some(Box::new(move |cx| {
        let scene = cx.payload.and_then(|p| p.downcast_ref::<Scene>()).cloned();
        r.borrow_mut().push((scene, cx.resume));
    }));
    let scene = s.register(d);
    s.allow("play", "scene");
    s.allow("scene", "paused");
    for pause_during_hold in [false, true] {
        s.set_surroundings_missing(true);
        let (req, _) = Request::to(scene, "tick");
        s.resolve(vec![
            req.with_payload(Scene("ambush")),
            Request::new(Target::State(StateId::HOLD), RequestKind::Hold, "facade").0,
        ]);
        assert_eq!(s.current(), StateId::HOLD);
        if pause_during_hold {
            go(&mut s, StateId::PAUSED);
            resume(&mut s);
            assert_eq!(s.current(), StateId::HOLD);
        }
        s.end_hold();
        assert_eq!(s.current(), scene);
        assert_eq!(
            received.borrow().last(),
            Some(&(Some(Scene("ambush")), false)),
            "a fresh entry with its payload"
        );
        resume(&mut s);
        assert_eq!(s.current(), StateId::PLAY);
    }
}
