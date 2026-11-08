use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use mudwright_assets::{
    AssetId, AssetKind, CookOutput, CookedAsset, KindId, KindRegistry as AssetKinds, Package,
    PackageStack, write_package,
};
use mudwright_content::{Checked, KindRegistry, LogicRegistry, validate};
use mudwright_platform::{ActionRegistry, InputMapper};
use mudwright_world::{
    AreaStage, NoBounds, area_tables, register_components, register_world_kinds,
};

use super::*;
use crate::runner::{FrameReport, FrameSteps, Runner, TickCx};
use crate::states::States;
use crate::timing::TickSettings;

const TICK: Duration = Duration::from_nanos(16_666_667);

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-session-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn asset_kinds() -> AssetKinds {
    let mut kinds = AssetKinds::new();
    for (name, placeholder) in [("texture", true), ("collision", false)] {
        kinds.register(AssetKind {
            name: name.to_owned(),
            extensions: vec![name.to_owned()],
            cook_version: 1,
            settings: Default::default(),
            cook: Box::new(|_, _| Ok(CookOutput::default())),
            load: Some(Arc::new(|_, bytes| {
                Ok(Arc::new(bytes) as mudwright_assets::Value)
            })),
            placeholder,
        });
    }
    kinds
}

const ASSETS: [(&str, &str); 4] = [
    ("tex/a", "texture"),
    ("tex/b", "texture"),
    ("col/a", "collision"),
    ("col/b", "collision"),
];

/// Place entries that fail to read, as a corrupted package would, and that count their
/// reads and can take a while, as a slow disk would.
struct Places {
    entries: BTreeMap<String, Checked>,
    broken: BTreeSet<String>,
    reads: Arc<std::sync::atomic::AtomicUsize>,
    delay: Duration,
}

impl mudwright_world::PlaceReader for Places {
    fn read(&self, id: &str) -> Result<Checked, String> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(self.delay);
        if self.broken.contains(id) {
            return Err(format!(
                "checksum error in `place:{id}` in the package content.mwpk"
            ));
        }
        self.entries
            .get(id)
            .cloned()
            .ok_or_else(|| format!("no place `{id}`"))
    }
}

struct Harness {
    _dir: Dir,
    runner: Runner,
    session: Rc<RefCell<Session>>,
    /// Place entry reads started.
    reads: Arc<std::sync::atomic::AtomicUsize>,
    /// The error Main menu was last entered with.
    shown: Rc<RefCell<Option<String>>>,
}

struct Steps<'a> {
    session: &'a RefCell<Session>,
    failure: Option<String>,
    tick: &'a mut dyn FnMut(&mut Session, &mut TickCx<'_>),
}

impl FrameSteps for Steps<'_> {
    fn input(&mut self, _: &mut InputMapper) {}
    fn results(&mut self) {}
    fn tick(&mut self, cx: &mut TickCx<'_>) {
        let mut s = self.session.borrow_mut();
        (self.tick)(&mut s, cx);
        if let Some(r) = s.post_tick() {
            cx.requests.push(r);
        }
    }
}

fn place(id: &str, x: f32, extra: &str, asset: &str, entities: &str) -> String {
    format!(
        "[[place]]\nid = \"{id}\"\nregion = \"vale\"\n{extra}scenery = [{{ position = [{x}, 0, 0], asset = \"{asset}\" }}]\nentities = [{entities}]\n\n"
    )
}

impl Harness {
    fn new(places: &str, start: f32, broken: &[&str], corrupt: &[&str]) -> Self {
        Self::with_read_delay(places, start, broken, corrupt, Duration::ZERO)
    }

    fn with_read_delay(
        places: &str,
        start: f32,
        broken: &[&str],
        corrupt: &[&str],
        read_delay: Duration,
    ) -> Self {
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dir = Dir::new();
        let path = dir.0.join("base.pak");
        let list: Vec<CookedAsset> = ASSETS
            .iter()
            .map(|(n, k)| CookedAsset {
                id: AssetId::of(n),
                name: (*n).to_owned(),
                kind: KindId::of(k),
                parts: vec![format!("bytes of {n}").into_bytes()],
                dependencies: Vec::new(),
                sub_assets: Vec::new(),
                file_level: true,
            })
            .collect();
        write_package(&path, &list).unwrap();
        for name in corrupt {
            use std::io::{Seek, SeekFrom, Write};
            let p = Package::open(&path).unwrap();
            let block = p.entry(AssetId::of(name)).unwrap().parts[0].blocks[0];
            let mut f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            f.seek(SeekFrom::Start(block.offset + 2)).unwrap();
            f.write_all(&[0xee, 0xee]).unwrap();
        }
        let mut stack = PackageStack::new();
        stack.push(Package::open(&path).unwrap());
        let assets = Assets::new(Arc::new(asset_kinds()), Arc::new(stack));
        let mut kinds = KindRegistry::with_engine_kinds();
        register_world_kinds(&mut kinds, Arc::new(NoBounds));
        let files = vec![
            (
                "r.toml".to_owned(),
                "[[region]]\nid = \"vale\"\n\n[[region]]\nid = \"cave\"\n".to_owned(),
            ),
            ("p.toml".to_owned(), places.to_owned()),
        ];
        let v = validate(&files, &kinds, &LogicRegistry::new());
        assert!(v.errors.is_empty(), "{:?}", v.errors);
        let tables = area_tables(v.entries.values(), &NoBounds);
        let entries = v
            .entries
            .into_iter()
            .filter(|((k, _), _)| k == "place")
            .map(|((_, id), c)| (id, c))
            .collect();
        let mut world = World::new();
        register_components(&mut world);
        world.end_startup();
        let source = WorldSource {
            tables,
            places: Arc::new(Places {
                entries,
                broken: broken.iter().map(|s| (*s).to_owned()).collect(),
                reads: reads.clone(),
                delay: read_delay,
            }),
            start: ("vale".to_owned(), Vec3::new(start, 0.0, 0.0)),
        };
        let session = Rc::new(RefCell::new(Session::new(
            world,
            assets,
            WorkerPool::with_logical_cores(4),
            source,
        )));
        let mut states = States::new();
        install(&mut states, &session);
        let shown = Rc::new(RefCell::new(None));
        let sh = shown.clone();
        states.on_enter(
            StateId::MAIN_MENU,
            Box::new(move |cx| {
                if let Some(e) = cx.payload.and_then(|p| p.downcast_ref::<ShownError>()) {
                    *sh.borrow_mut() = Some(e.0.clone());
                }
            }),
        );
        let mut runner = Runner::new(states, ActionRegistry::new(), TickSettings::default());
        runner.request(Request::to(StateId::MAIN_MENU, "boot").0);
        let mut h = Self {
            _dir: dir,
            runner,
            session,
            reads,
            shown,
        };
        h.frame();
        h
    }

    fn state(&self) -> StateId {
        self.runner.states.current()
    }

    fn frame_with(&mut self, tick: &mut dyn FnMut(&mut Session, &mut TickCx<'_>)) -> FrameReport {
        let state = self.state();
        let failure = {
            let mut s = self.session.borrow_mut();
            s.step2(state)
        };
        if let Some(e) = failure
            && self.runner.states.world_present()
        {
            self.runner.request(Session::load_failure(e));
        }
        let mut steps = Steps {
            session: &self.session,
            failure: None,
            tick,
        };
        let report = self.runner.frame(TICK, &mut steps);
        let _ = steps.failure;
        let mut s = self.session.borrow_mut();
        let (requests, end) = s.after_step2(&self.runner.states, TICK);
        for r in requests {
            self.runner.request(r);
        }
        if end {
            self.runner.end_hold();
        }
        let present = s.regions().is_some();
        self.runner.states.set_world_present(present);
        self.runner
            .states
            .set_surroundings_missing(present && !s.surroundings_loaded());
        report
    }

    fn frame(&mut self) -> FrameReport {
        self.frame_with(&mut |_, _| {})
    }

    /// Frames until the state is `to`, at most `max`.
    fn until(&mut self, to: StateId, max: usize) -> usize {
        for n in 0..max {
            if self.state() == to {
                return n;
            }
            self.frame();
            std::thread::yield_now();
            let pending = self.session.borrow().pool.pending();
            if pending > 0 {
                self.session.borrow_mut().pool.wait_for_results(1);
            }
        }
        panic!("not in {:?} after {max} frames: {:?}", to, self.state());
    }

    fn new_game(&mut self) {
        self.runner.request(
            Request::to(StateId::LOADING, "test")
                .0
                .with_payload(crate::states::LoadTarget::NewGame),
        );
        self.until(StateId::PLAY, 500);
    }

    fn stage(&self, area: &str) -> Option<AreaStage> {
        self.session
            .borrow()
            .regions()
            .and_then(|r| r.streaming().stage(area))
    }
}

/// The engine's own work for the built-in states, before the game's hooks.
fn install(states: &mut States, session: &Rc<RefCell<Session>>) {
    let s = session.clone();
    states.engine_on_enter(
        StateId::LOADING,
        Box::new(move |_| s.borrow_mut().enter_loading()),
    );
    let s = session.clone();
    states.engine_on_enter(
        StateId::MAIN_MENU,
        Box::new(move |_| s.borrow_mut().unload()),
    );
    let s = session.clone();
    states.engine_on_enter(StateId::EXIT, Box::new(move |_| s.borrow_mut().exit()));
}

// req: ENG-WORLD-035, ENG-WORLD-010
#[test]
fn a_new_game_loads_required_and_always_loaded_areas_before_play() {
    let content = [
        place(
            "home",
            0.0,
            "load_distance = 100\n",
            "tex/a",
            "{ id = \"bed\", position = [1, 0, 0] }",
        ),
        place("sky", 0.0, "always_loaded = true\n", "tex/b", ""),
    ]
    .concat();
    let mut h = Harness::new(&content, 0.0, &[], &[]);
    h.new_game();
    // No tick ran before Play, and both areas were loaded when it began.
    assert_eq!(h.runner.tick_count(), 0);
    assert_eq!(h.stage("home"), Some(AreaStage::Loaded));
    assert_eq!(h.stage("sky"), Some(AreaStage::Loaded));
    // The always-loaded area stays while the player crosses the region.
    for x in (0..=3900).step_by(300) {
        h.session
            .borrow_mut()
            .teleport(Vec3::new(x as f32, 0.0, 0.0));
        h.until(StateId::PLAY, 200);
        h.frame();
        assert_eq!(h.stage("sky"), Some(AreaStage::Loaded), "at {x} m");
    }
}

fn gate(name: &str, check: impl FnMut(&World) -> bool + 'static) -> ReadyGate {
    ReadyGate {
        name: name.to_owned(),
        check: Box::new(check),
    }
}

// req: ENG-LOOP-012, ENG-LOOP-027, ENG-LOOP-028
#[test]
fn loading_waits_for_the_surroundings_and_every_ready_gate() {
    let content = place("home", 0.0, "", "tex/a", "");
    // A gate that passes 3 s after the surroundings are loaded, at 60 frames a second.
    let mut h = Harness::new(&content, 0.0, &[], &[]);
    let now = Rc::new(std::cell::Cell::new(0u32));
    let loaded_at: Rc<std::cell::Cell<Option<u32>>> = Rc::default();
    let (n2, l2) = (now.clone(), loaded_at.clone());
    h.session
        .borrow_mut()
        .add_gate(gate("three seconds", move |_| {
            l2.get().is_some_and(|l| n2.get() >= l + 180)
        }));
    // A gate that passes for one frame only, early.
    let once = Rc::new(RefCell::new(0u32));
    let o2 = once.clone();
    h.session.borrow_mut().add_gate(gate("once", move |_| {
        *o2.borrow_mut() += 1;
        *o2.borrow() == 1
    }));
    h.runner.request(
        Request::to(StateId::LOADING, "test")
            .0
            .with_payload(crate::states::LoadTarget::NewGame),
    );
    let mut play_at = None;
    for n in 0..1000 {
        now.set(n);
        h.frame();
        if h.session.borrow().pool.pending() > 0 {
            h.session.borrow_mut().pool.wait_for_results(1);
        }
        let s = h.session.borrow();
        if loaded_at.get().is_none() && s.regions().is_some() && s.surroundings_loaded() {
            loaded_at.set(Some(n));
        }
        drop(s);
        if h.state() == StateId::PLAY {
            play_at = Some(n);
            break;
        }
    }
    let (loaded, play) = (loaded_at.get().unwrap(), play_at.unwrap());
    assert!(
        (178..=182).contains(&(play - loaded)),
        "Play {} frames after the surroundings loaded",
        play - loaded
    );
    // A gate that never passes blocks Loading and is warned about 30 s after.
    let mut h = Harness::new(&content, 0.0, &[], &[]);
    h.session.borrow_mut().add_gate(gate("never", |_| false));
    h.runner.request(
        Request::to(StateId::LOADING, "test")
            .0
            .with_payload(crate::states::LoadTarget::NewGame),
    );
    let run = |h: &mut Harness, frames: usize| {
        for _ in 0..frames {
            h.frame();
            if h.session.borrow().pool.pending() > 0 {
                h.session.borrow_mut().pool.wait_for_results(1);
            }
        }
    };
    // 29 s in: no warning yet; 31 s in: one.
    run(&mut h, 29 * 60);
    assert_eq!(h.state(), StateId::LOADING);
    assert!(!h.session.borrow().warned.contains("never"));
    run(&mut h, 2 * 60);
    assert!(h.session.borrow().warned.contains("never"));
    run(&mut h, 10 * 60);
    assert_eq!(h.session.borrow().warned.len(), 1, "once");
    let reports = h.session.borrow().reports.clone();
    assert_eq!(reports.len(), 1);
    assert!(reports[0].contains("`never`"), "{}", reports[0]);
}

// req: ENG-WORLD-016, ENG-LOOP-032
#[test]
fn a_walking_player_is_held_in_the_tick_a_required_area_is_missing() {
    let content = [
        place("home", 0.0, "load_distance = 60\n", "tex/a", ""),
        place("farm", 400.0, "load_distance = 100\n", "tex/b", ""),
    ]
    .concat();
    let mut h = Harness::new(&content, 0.0, &[], &[]);
    h.new_game();
    h.session
        .borrow_mut()
        .assets
        .set_read_delay(Duration::from_millis(300));
    // Walk toward the farm, 1 m a tick.
    let mut held_at = None;
    for _ in 0..400 {
        let report = h.frame_with(&mut |s, _| {
            let p = s.focus_position() + Vec3::new(1.0, 0.0, 0.0);
            if let Some(e) = s.player() {
                s.world.get_mut::<Transform>(e).unwrap().translation = p;
            }
        });
        if report.applied.iter().any(|a| a.to == StateId::HOLD) {
            held_at = Some(h.session.borrow().focus_position().x);
            break;
        }
    }
    let x = held_at.expect("held");
    // Load distance 100 minus the 36 m lead from the farm at 400 m.
    assert!((x - (400.0 - 64.0)).abs() <= 1.0, "held at {x}");
    // Hold ends at the first step 0 after the area is loaded, back in Play.
    h.until(StateId::PLAY, 1000);
    assert_eq!(h.stage("farm"), Some(AreaStage::Loaded));
}

// req: ENG-WORLD-034
#[test]
fn an_area_not_yet_required_doesnt_hold_the_player() {
    let content = [
        place("home", 0.0, "load_distance = 60\n", "tex/a", ""),
        place("farm", 400.0, "load_distance = 100\n", "tex/b", ""),
    ]
    .concat();
    let mut h = Harness::new(&content, 0.0, &[], &[]);
    h.new_game();
    h.session
        .borrow_mut()
        .assets
        .set_read_delay(Duration::from_millis(300));
    // 1 m further out than load distance minus lead.
    h.session
        .borrow_mut()
        .teleport(Vec3::new(400.0 - 65.0, 0.0, 0.0));
    for _ in 0..(60 * 60) {
        h.frame();
        assert_eq!(h.state(), StateId::PLAY);
    }
}

// req: ENG-LOOP-051
#[test]
fn a_resume_into_missing_surroundings_enters_hold_then_play() {
    let content = [
        place("home", 0.0, "", "tex/a", ""),
        place("far", 2000.0, "", "tex/b", ""),
    ]
    .concat();
    let mut h = Harness::new(&content, 0.0, &[], &[]);
    h.new_game();
    h.session
        .borrow_mut()
        .assets
        .set_read_delay(Duration::from_millis(100));
    h.runner.request(Request::to(StateId::PAUSED, "test").0);
    h.frame();
    assert_eq!(h.state(), StateId::PAUSED);
    // A UI command in Paused teleports the player 2 km, and the player resumes.
    h.session.borrow_mut().teleport(Vec3::new(2000.0, 0.0, 0.0));
    h.frame();
    h.runner.request(Request::resume("test").0);
    let ticks = h.runner.tick_count();
    h.frame();
    assert_eq!(h.state(), StateId::HOLD);
    h.until(StateId::PLAY, 1000);
    assert_eq!(h.runner.tick_count(), ticks, "no tick ran in Hold");
}

// req: ENG-LOOP-009, ENG-DATA-042
#[test]
fn a_load_failure_in_hold_ends_in_main_menu_with_the_error() {
    let content = [
        place("home", 0.0, "", "tex/a", ""),
        place("crypt", 2000.0, "", "tex/b", ""),
    ]
    .concat();
    for pause in [false, true] {
        let mut h = Harness::new(&content, 0.0, &["crypt"], &[]);
        h.new_game();
        h.session.borrow_mut().teleport(Vec3::new(2000.0, 0.0, 0.0));
        h.frame();
        if pause {
            h.runner.request(Request::to(StateId::PAUSED, "test").0);
        }
        h.until(StateId::MAIN_MENU, 100);
        let shown = h.shown.borrow().clone().unwrap_or_default();
        assert!(
            shown.contains("content.mwpk"),
            "the error names the package: {shown}"
        );
        assert!(h.session.borrow().regions().is_none(), "the world unloaded");
        assert_eq!(h.session.borrow().world.entity_count(), 0);
    }
    // A dropped place under the start position: Loading ends in Main menu.
    let mut h = Harness::new(&content, 0.0, &["home"], &[]);
    h.runner.request(
        Request::to(StateId::LOADING, "test")
            .0
            .with_payload(crate::states::LoadTarget::NewGame),
    );
    h.until(StateId::MAIN_MENU, 100);
}

// req: ENG-LOOP-038, ENG-WORLD-037, ENG-ASSET-046
#[test]
fn a_failure_nothing_needs_yet_is_logged_and_play_continues() {
    let content = [
        place("home", 0.0, "load_distance = 60\n", "tex/a", ""),
        place("ruin", 150.0, "load_distance = 100\n", "col/b", ""),
    ]
    .concat();
    let mut h = Harness::new(&content, 0.0, &[], &["col/b"]);
    h.new_game();
    // Within the ruin's load distance, not yet required: it fails, and Play continues.
    h.session.borrow_mut().teleport(Vec3::new(60.0, 0.0, 0.0));
    for _ in 0..60 {
        h.frame();
        if h.session.borrow().pool.pending() > 0 {
            h.session.borrow_mut().pool.wait_for_results(1);
        }
    }
    assert_eq!(h.stage("ruin"), Some(AreaStage::Failed));
    assert_eq!(h.state(), StateId::PLAY);
    // Walking into it: a load failure.
    h.session.borrow_mut().teleport(Vec3::new(150.0, 0.0, 0.0));
    h.until(StateId::MAIN_MENU, 200);
    let shown = h.shown.borrow().clone().unwrap_or_default();
    assert!(shown.contains("col/b"), "the error names the file: {shown}");
}

// req: ENG-ASSET-022
#[test]
fn a_failed_asset_with_a_placeholder_doesnt_stop_loading_or_hold() {
    let content = [
        place("home", 0.0, "", "tex/a", ""),
        place("shed", 2000.0, "", "tex/b", ""),
    ]
    .concat();
    let mut h = Harness::new(&content, 0.0, &[], &["tex/a", "tex/b"]);
    h.new_game();
    assert_eq!(h.stage("home"), Some(AreaStage::Loaded));
    // Teleporting into an area with a corrupted texture ends Hold normally.
    h.session.borrow_mut().teleport(Vec3::new(2000.0, 0.0, 0.0));
    h.frame();
    h.until(StateId::PLAY, 500);
    assert_eq!(h.stage("shed"), Some(AreaStage::Loaded));
}

// req: ENG-WORLD-045
#[test]
fn moving_the_focus_updates_the_load_set_and_the_hold_check_at_once() {
    let content = [
        place("home", 0.0, "", "tex/a", ""),
        place("tower", 1000.0, "", "tex/b", ""),
    ]
    .concat();
    let mut h = Harness::new(&content, 0.0, &[], &[]);
    h.new_game();
    let hold = h
        .session
        .borrow_mut()
        .set_focus(Focus::Position(Vec3::new(1000.0, 0.0, 0.0)));
    assert_eq!(
        h.stage("tower"),
        Some(AreaStage::Loading),
        "within the call"
    );
    assert!(
        hold.is_some(),
        "Hold, since the tower is required and missing"
    );
    h.runner.request(hold.unwrap());
    h.frame();
    assert_eq!(h.state(), StateId::HOLD);
    h.until(StateId::PLAY, 1000);
    // Back to the player: home unloaded while the focus was away, so it loads again the
    // same way.
    let hold = h.session.borrow_mut().set_focus(Focus::Player);
    assert_eq!(h.stage("home"), Some(AreaStage::Loading));
    assert!(hold.is_some());
}

// req: ENG-WORLD-025
#[test]
fn spawning_is_sliced_in_play_and_runs_in_one_pass_in_hold() {
    let many: Vec<String> = (0..5000)
        .map(|i| {
            format!(
                "{{ id = \"e{i}\", position = [{}, 0, {}] }}",
                900 + i % 70,
                i / 70
            )
        })
        .collect();
    let content = [
        place("home", 0.0, "", "tex/a", ""),
        place(
            "town",
            900.0,
            "load_distance = 200\n",
            "tex/b",
            &many.join(", "),
        ),
    ]
    .concat();
    // In Play, the town is wanted but not required: it spawns over several frames.
    let mut h = Harness::new(&content, 0.0, &[], &[]);
    h.new_game();
    h.session
        .borrow_mut()
        .teleport(Vec3::new(969.0 + 180.0, 0.0, 0.0));
    let mut spawning_frames = 0;
    for _ in 0..1000 {
        h.frame();
        if h.session.borrow().pool.pending() > 0 {
            h.session.borrow_mut().pool.wait_for_results(1);
        }
        match h.stage("town") {
            Some(AreaStage::Spawning) => spawning_frames += 1,
            Some(AreaStage::Loaded) => break,
            _ => {}
        }
    }
    assert_eq!(h.state(), StateId::PLAY);
    assert!(spawning_frames > 1, "{spawning_frames}");
    // In Hold, one pass.
    let mut h = Harness::new(&content, 0.0, &[], &[]);
    h.new_game();
    h.session.borrow_mut().teleport(Vec3::new(1000.0, 0.0, 0.0));
    let mut saw_spawning = false;
    for _ in 0..1000 {
        h.frame();
        if h.session.borrow().pool.pending() > 0 {
            h.session.borrow_mut().pool.wait_for_results(1);
        }
        saw_spawning |= h.stage("town") == Some(AreaStage::Spawning);
        if h.stage("town") == Some(AreaStage::Loaded) {
            break;
        }
    }
    assert!(!saw_spawning, "spawned in one pass");
}

// req: ENG-LOOP-060
#[test]
fn the_engines_unloading_runs_before_the_games_on_enter_hooks() {
    let content = place(
        "home",
        0.0,
        "",
        "tex/a",
        "{ id = \"chair\", position = [1, 0, 0] }",
    );
    let mut h = Harness::new(&content, 0.0, &[], &[]);
    let seen = Rc::new(RefCell::new(Vec::new()));
    for state in [StateId::MAIN_MENU, StateId::LOADING] {
        let (s, seen) = (h.session.clone(), seen.clone());
        h.runner.states.on_enter(
            state,
            Box::new(move |_| {
                seen.borrow_mut().push(s.borrow().world.entity_count());
            }),
        );
    }
    h.new_game();
    assert!(h.session.borrow().world.entity_count() > 1);
    // Main menu from Paused.
    h.runner.request(Request::to(StateId::PAUSED, "test").0);
    h.frame();
    h.runner.request(Request::to(StateId::MAIN_MENU, "test").0);
    h.frame();
    // Loading from Play.
    h.new_game();
    h.runner.request(
        Request::to(StateId::LOADING, "test")
            .0
            .with_payload(crate::states::LoadTarget::NewGame),
    );
    h.frame();
    assert_eq!(
        *seen.borrow(),
        [0, 0, 0, 0],
        "no world entity in any of the game's hooks"
    );
}

// req: ENG-LOOP-037
#[test]
fn entering_exit_cancels_queued_loading_jobs() {
    // 100 areas, each read by its own job of 50 ms.
    let content: String = (0..100)
        .map(|i| place(&format!("a{i}"), (i * 3) as f32, "", "tex/a", ""))
        .collect();
    let mut h = Harness::with_read_delay(&content, 0.0, &[], &[], Duration::from_millis(50));
    h.runner.request(
        Request::to(StateId::LOADING, "test")
            .0
            .with_payload(crate::states::LoadTarget::NewGame),
    );
    h.frame();
    h.frame();
    let start = std::time::Instant::now();
    h.runner.request(Request::to(StateId::EXIT, "quit").0);
    h.frame();
    assert_eq!(h.state(), StateId::EXIT);
    let started = h.reads.load(Ordering::SeqCst);
    assert!(started < 100, "{started} reads started before Exit");
    // Running jobs finish; no queued one starts.
    {
        let mut guard = h.session.borrow_mut();
        let s = &mut *guard;
        while s.pool.pending() > 0 {
            s.pool.wait_for_results(1);
            s.pool.apply_results(&mut s.assets, || true);
        }
    }
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        h.reads.load(Ordering::SeqCst),
        started,
        "no job started after Exit"
    );
    assert!(start.elapsed() < Duration::from_secs(2));
}
// req: ENG-WORLD-002
#[test]
fn crossing_a_transition_point_holds_in_hold_not_loading() {
    let content = format!(
        "{}[[place]]\nid = \"hall\"\nregion = \"cave\"\nscenery = [{{ position = [1000, 0, 0], asset = \"tex/b\" }}]\nentities = [{{ id = \"entry\", position = [1000, 0, 0] }}]\n",
        place(
            "home",
            0.0,
            "",
            "tex/a",
            "{ id = \"gate\", position = [500, 0, 0], transition = { region = \"cave\", target = \"hall#entry\" } }",
        )
    );
    let mut h = Harness::new(&content, 0.0, &[], &[]);
    h.new_game();
    h.session
        .borrow_mut()
        .assets
        .set_read_delay(Duration::from_millis(50));
    // The gate is beyond its prefetch distance, so the far side isn't loaded yet.
    let hold = h.session.borrow_mut().cross("home#gate").expect("Hold");
    h.runner.request(hold);
    let mut states = Vec::new();
    for _ in 0..500 {
        let report = h.frame();
        states.extend(report.applied.iter().map(|a| a.to));
        if h.state() == StateId::PLAY && !states.is_empty() {
            break;
        }
        if h.session.borrow().pool.pending() > 0 {
            h.session.borrow_mut().pool.wait_for_results(1);
        }
    }
    assert_eq!(states, [StateId::HOLD, StateId::PLAY]);
    let s = h.session.borrow();
    assert_eq!(s.regions().unwrap().region(), "cave");
    assert_eq!(s.focus_position(), Vec3::new(1000.0, 0.0, 0.0));
}

// req: ENG-LOOP-032
#[test]
fn hold_ends_at_the_next_step_0_and_paused_stays_current() {
    let content = [
        place("home", 0.0, "", "tex/a", ""),
        place("far", 2000.0, "", "tex/b", ""),
    ]
    .concat();
    let mut h = Harness::with_read_delay(&content, 0.0, &[], &[], Duration::from_millis(30));
    h.new_game();
    h.session.borrow_mut().teleport(Vec3::new(2000.0, 0.0, 0.0));
    h.frame();
    assert_eq!(h.state(), StateId::HOLD);
    // The frame whose step 2 finishes the load is followed by Play at the next step 0.
    for _ in 0..500 {
        let report = h.frame();
        if h.session.borrow().surroundings_loaded() {
            assert!(
                report.applied.is_empty(),
                "nothing applies in the loading frame"
            );
            let next = h.frame();
            assert_eq!(next.applied.first().map(|a| a.to), Some(StateId::PLAY));
            break;
        }
        if h.session.borrow().pool.pending() > 0 {
            h.session.borrow_mut().pool.wait_for_results(1);
        }
    }
    assert_eq!(h.state(), StateId::PLAY);
    // Pausing during Hold: Paused stays current after the area loads.
    h.session.borrow_mut().teleport(Vec3::new(0.0, 0.0, 0.0));
    h.frame();
    assert_eq!(h.state(), StateId::HOLD);
    h.runner.request(Request::to(StateId::PAUSED, "test").0);
    h.frame();
    assert_eq!(h.state(), StateId::PAUSED);
    for _ in 0..300 {
        h.frame();
        if h.session.borrow().pool.pending() > 0 {
            h.session.borrow_mut().pool.wait_for_results(1);
        }
    }
    assert!(h.session.borrow().surroundings_loaded());
    assert_eq!(h.state(), StateId::PAUSED);
}

// req: ENG-LOOP-051
#[test]
fn a_request_carried_through_hold_and_a_resume_into_hold() {
    let content = [
        place("home", 0.0, "", "tex/a", ""),
        place("far", 2000.0, "", "tex/b", ""),
    ]
    .concat();
    // Pausing during Hold and resuming into it before the area is loaded.
    let mut h = Harness::with_read_delay(&content, 0.0, &[], &[], Duration::from_millis(100));
    h.new_game();
    h.session.borrow_mut().teleport(Vec3::new(2000.0, 0.0, 0.0));
    h.frame();
    h.runner.request(Request::to(StateId::PAUSED, "test").0);
    h.frame();
    h.runner.request(Request::resume("test").0);
    h.frame();
    assert_eq!(h.state(), StateId::HOLD);
    h.until(StateId::PLAY, 1000);
    // A request for a state that needs a payload, made in the tick of a teleport.
    let mut h = Harness::with_read_delay(&content, 0.0, &[], &[], Duration::from_millis(30));
    let mut shop = crate::states::StateDecl::new("shop", true);
    shop.payload = Some(crate::states::PayloadDecl::of::<u32>(true));
    shop.resumable = true;
    let got = Rc::new(RefCell::new(None));
    let g2 = got.clone();
    shop.on_enter = Some(Box::new(move |cx| {
        *g2.borrow_mut() = cx.payload.and_then(|p| p.downcast_ref::<u32>()).copied();
    }));
    let shop = h.runner.states.register(shop);
    h.runner.states.allow("play", "shop");
    h.new_game();
    let mut once = true;
    h.frame_with(&mut |s, cx| {
        if std::mem::take(&mut once) {
            s.teleport(Vec3::new(2000.0, 0.0, 0.0));
            cx.requests
                .push(Request::to(shop, "test").0.with_payload(7u32));
        }
    });
    assert_eq!(h.state(), StateId::HOLD);
    h.until(shop, 1000);
    assert_eq!(*got.borrow(), Some(7), "a fresh entry with the payload");
    h.runner.request(Request::resume("test").0);
    h.frame();
    assert_eq!(h.state(), StateId::PLAY);
}

// req: ENG-WORLD-020, ENG-WORLD-022
#[test]
fn the_refresh_effect_rechecks_conditions_on_world_state() {
    use mudwright_content::{Names, RunValue, Scope, compile_effect, parse_effect};
    use mudwright_world::{
        EffectQueue, LogicFns, RefreshRequested, WorldVars, apply_ui, content_effects,
        register_world_effects,
    };
    let content = format!(
        "[[vars]]\nid = \"world\"\nvars = {{ burned = false }}\n\n{}{}",
        place(
            "intact",
            0.0,
            "when = 'not vars.world.burned'\n",
            "tex/a",
            "{ id = \"house\", position = [0, 0, 0] }"
        ),
        place(
            "ruins",
            0.0,
            "when = 'vars.world.burned'\n",
            "tex/b",
            "{ id = \"ashes\", position = [0, 0, 0] }"
        ),
    );
    let mut h = Harness::new(&content, 0.0, &[], &[]);
    let mut logic = LogicRegistry::new();
    let mut fns = LogicFns::default();
    register_world_effects(&mut logic, &mut fns);
    {
        let w = &mut h.session.borrow_mut().world;
        let mut vars = WorldVars::default();
        vars.0
            .insert("vars.world.burned".to_owned(), RunValue::Bool(false));
        w.insert_resource(vars);
        w.insert_resource(fns.clone());
        w.insert_resource(RefreshRequested::default());
        w.insert_resource(EffectQueue::default());
    }
    h.new_game();
    assert_eq!(h.stage("intact"), Some(AreaStage::Loaded));
    assert_eq!(h.stage("ruins"), None, "inactive with the player inside");
    // World state alone changes nothing.
    h.session
        .borrow()
        .world
        .resource_mut::<WorldVars>()
        .0
        .insert("vars.world.burned".to_owned(), RunValue::Bool(true));
    for _ in 0..120 {
        h.frame();
    }
    assert_eq!(
        (h.stage("intact"), h.stage("ruins")),
        (Some(AreaStage::Loaded), None)
    );
    // The refresh effect, run as content runs it.
    let scope = Scope {
        kind: "quest".to_owned(),
        id: "q".to_owned(),
        kind_names: Vec::new(),
    };
    let refresh = compile_effect(
        &parse_effect("refresh_areas()").unwrap(),
        &logic,
        &Names::default(),
        &scope,
    )
    .unwrap();
    for effect in content_effects("quest:q", &[refresh], &Rc::new(fns)) {
        apply_ui(&mut h.session.borrow_mut().world, effect);
    }
    let mut both = false;
    for _ in 0..300 {
        h.frame();
        if h.session.borrow().pool.pending() > 0 {
            h.session.borrow_mut().pool.wait_for_results(1);
        }
        let s = h.session.borrow();
        let r = s.regions().unwrap().streaming();
        both |= !r.live_in("intact").is_empty() && !r.live_in("ruins").is_empty();
        drop(s);
        if h.state() == StateId::PLAY && h.stage("ruins") == Some(AreaStage::Loaded) {
            break;
        }
    }
    assert!(!both, "no frame with both");
    assert_eq!(
        (h.stage("intact"), h.stage("ruins")),
        (None, Some(AreaStage::Loaded))
    );
}

// req: ENG-WORLD-005
#[test]
fn post_tick_destroys_an_entity_that_leaves_the_bound() {
    let content = place(
        "home",
        0.0,
        "",
        "tex/a",
        "{ id = \"coin\", position = [1, 0, 0] }",
    );
    let mut h = Harness::new(&content, 0.0, &[], &[]);
    h.new_game();
    let coin = mudwright_world::placed_id("home", "coin");
    let e = match h
        .session
        .borrow()
        .regions()
        .unwrap()
        .streaming()
        .resolve(coin)
    {
        mudwright_world::Resolved::Live(e) => e,
        other => panic!("{other:?}"),
    };
    // Dropped through the world.
    h.session
        .borrow_mut()
        .world
        .teleport(e, Transform::from_translation(Vec3::new(1.0, -4100.0, 0.0)));
    h.frame();
    h.frame();
    let s = h.session.borrow();
    assert_eq!(
        s.regions().unwrap().streaming().resolve(coin),
        mudwright_world::Resolved::Gone
    );
    assert_eq!(s.reports.len(), 1, "{:?}", s.reports);
    assert!(s.reports[0].contains(&format!("{coin:#x}")));
}
