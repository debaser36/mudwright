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
    AreaStage, BoundsSource, NoBounds, TerrainStage, area_tables, register_components,
    register_world_kinds,
};

use super::*;
use crate::runner::{FrameReport, FrameSteps, Runner, TickCx};
use crate::states::States;
use crate::timing::TickSettings;
use crate::view::{FrameView, UnloadedAreaCheck};

const TICK: Duration = Duration::from_nanos(16_666_667);

#[cfg(feature = "editor")]
mod edit;
mod reload;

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
            adds_to: None,
        });
    }
    kinds.register(mudwright_world::terrain_kind());
    kinds.register(mudwright_audio::sound_kind());
    kinds
}

/// The terrain test content names: a flat cooked terrain of 33 samples per side, around the
/// region's origin, whose one layer's textures are [`TERRAIN_TEXTURES`].
const TERRAIN: &str = "terrain/cave";

/// The textures of the test terrain's layer, which it depends on.
const TERRAIN_TEXTURES: [&str; 3] = ["t/l0_color", "t/l0_normal", "t/l0_orm"];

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
    /// While set, reads of this place wait.
    gate: Arc<std::sync::Mutex<Option<String>>>,
}

impl mudwright_world::PlaceReader for Places {
    fn read(&self, id: &str) -> Result<Checked, String> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(self.delay);
        while self.gate.lock().unwrap().as_deref() == Some(id) {
            std::thread::sleep(Duration::from_millis(1));
        }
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

/// What a harness adds to the package-loaded world without physics.
#[derive(Default)]
struct Extras {
    /// The engine's physics, which the ticks run.
    physics: Option<mudwright_physics::PhysicsWorld>,
    /// A development build's sources, with what the cooker knows of them.
    sources: Option<(PathBuf, Arc<dyn BoundsSource>)>,
    /// More assets in the package.
    packaged: Vec<CookedAsset>,
}

struct Harness {
    _dir: Dir,
    runner: Runner,
    session: Rc<RefCell<Session>>,
    /// Place entry reads started.
    reads: Arc<std::sync::atomic::AtomicUsize>,
    /// The place whose reads wait while it is set.
    gate: Arc<std::sync::Mutex<Option<String>>>,
    /// The navigate input each frame's step 1 gives the screen holding input focus.
    navigate: Option<mudwright_core::math::Vec2>,
    /// The error Main menu was last entered with.
    shown: Rc<RefCell<Option<String>>>,
    /// The tick's systems: the in-game clock.
    schedule: Rc<RefCell<mudwright_ecs::Schedule>>,
    /// The injected frame time.
    frame_time: Duration,
    /// Whether the window is hidden.
    hidden: bool,
    /// What each frame drew, decided at render-extract.
    views: Vec<FrameView>,
    /// The last frame's UI drawing: the screens, over the Hold fade where it is drawn.
    drawn: mudwright_ui::DrawList,
    /// ENG-GOAL's unloaded-area check over every frame.
    check: UnloadedAreaCheck,
}

struct Steps<'a> {
    session: &'a RefCell<Session>,
    failure: Option<String>,
    tick: &'a mut dyn FnMut(&mut Session, &mut TickCx<'_>),
    navigate: Option<mudwright_core::math::Vec2>,
}

impl FrameSteps for Steps<'_> {
    fn input(&mut self, _: &mut InputMapper) {}
    fn screens(&mut self, _: &mut InputMapper, input: &mut mudwright_screens::ScreenInput<'_>) {
        if let Some(direction) = self.navigate {
            input.navigate(direction);
        }
    }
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

mudwright_core::serial_struct! {
    /// A test component of any size, for the save size warning.
    #[derive(Debug, Clone, PartialEq)]
    pub struct Blob { pub data: String }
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
        Self::build(
            places,
            start,
            broken,
            corrupt,
            read_delay,
            false,
            Extras::default(),
        )
    }

    /// A harness whose content may hold invalid entries, which a development build drops.
    fn dropping(places: &str, start: f32) -> Self {
        Self::build(
            places,
            start,
            &[],
            &[],
            Duration::ZERO,
            true,
            Extras::default(),
        )
    }

    /// A harness whose ticks also run the engine's physics in `physics`.
    fn with_physics(places: &str, start: f32, physics: mudwright_physics::PhysicsWorld) -> Self {
        Self::build(
            places,
            start,
            &[],
            &[],
            Duration::ZERO,
            false,
            Extras {
                physics: Some(physics),
                ..Extras::default()
            },
        )
    }

    /// A harness whose package also holds `packaged`.
    fn with_packaged(places: &str, start: f32, packaged: Vec<CookedAsset>) -> Self {
        Self::build(
            places,
            start,
            &[],
            &[],
            Duration::ZERO,
            false,
            Extras {
                packaged,
                ..Extras::default()
            },
        )
    }

    /// A development build's harness whose assets no package holds are cooked on demand from
    /// the sources in `sources` into an empty cook cache, with render's mesh and physics'
    /// collision kinds, and whose ticks run the engine's physics in `physics`. `bounds` is
    /// what the cooker knows of the sources.
    fn cooking(
        places: &str,
        sources: &std::path::Path,
        bounds: Arc<dyn BoundsSource>,
        physics: mudwright_physics::PhysicsWorld,
    ) -> Self {
        Self::build(
            places,
            0.0,
            &[],
            &[],
            Duration::ZERO,
            false,
            Extras {
                physics: Some(physics),
                sources: Some((sources.to_path_buf(), bounds)),
                ..Extras::default()
            },
        )
    }

    fn build(
        places: &str,
        start: f32,
        broken: &[&str],
        corrupt: &[&str],
        read_delay: Duration,
        allow_errors: bool,
        extras: Extras,
    ) -> Self {
        let Extras {
            physics,
            sources,
            packaged,
        } = extras;
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let gate: Arc<std::sync::Mutex<Option<String>>> = Arc::default();
        let dir = Dir::new();
        let path = dir.0.join("base.pak");
        let textures = TERRAIN_TEXTURES.map(|t| (t, "texture"));
        let list: Vec<CookedAsset> = ASSETS
            .iter()
            .chain(&textures)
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
        let mut list = list;
        list.push(CookedAsset {
            id: AssetId::of(TERRAIN),
            name: TERRAIN.to_owned(),
            kind: KindId::of(mudwright_world::TERRAIN_KIND),
            parts: vec![mudwright_terrain::testkit::shaped(33, 1.0, |_, _| 0.0).to_bytes()],
            dependencies: TERRAIN_TEXTURES.iter().map(|t| AssetId::of(t)).collect(),
            sub_assets: Vec::new(),
            file_level: true,
        });
        list.extend(packaged);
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
        let (assets, bounds): (Assets, Arc<dyn BoundsSource>) = match sources {
            None => (
                Assets::new(Arc::new(asset_kinds()), Arc::new(stack)),
                Arc::new(NoBounds),
            ),
            Some((root, bounds)) => {
                let mut kinds = AssetKinds::new();
                kinds.register(mudwright_render::mesh_kind());
                kinds.register(mudwright_physics::collision_kind());
                let cache = dir.0.join("cache");
                let assets =
                    Assets::with_sources(Arc::new(kinds), Arc::new(stack), &root, &cache, 4);
                (assets, bounds)
            }
        };
        let mut world = World::new();
        register_components(&mut world);
        world.register_serial::<Blob>("blob");
        let mut systems = mudwright_ecs::ScheduleBuilder::new();
        mudwright_world::register_clock(
            &mut world,
            &mut systems,
            mudwright_world::ClockSettings::default(),
        );
        if let Some(physics) = physics {
            mudwright_world::register_physics(&mut world, &mut systems, physics);
        }
        mudwright_world::install_effects(&mut world, &mut systems);
        world.insert_resource(mudwright_world::WorldVars::default());
        world.end_startup();
        let schedule = Rc::new(RefCell::new(systems.build(&mut world)));
        let mut kinds = KindRegistry::with_engine_kinds();
        register_world_kinds(&mut kinds, bounds.clone());
        // The test game's player entry is `hero`, where the content defines one.
        let mut entity_kinds =
            mudwright_world::EntityKinds::new(mudwright_world::ComponentTypes::of(&world));
        entity_kinds.set_player("hero");
        entity_kinds.register(&mut kinds);
        // Content with region entries of its own replaces the two default regions.
        let mut files = vec![("p.toml".to_owned(), places.to_owned())];
        if !places.contains("[[region]]") {
            files.push((
                "r.toml".to_owned(),
                "[[region]]\nid = \"vale\"\n\n[[region]]\nid = \"cave\"\n".to_owned(),
            ));
        }
        let v = validate(&files, &kinds, &LogicRegistry::new());
        assert!(allow_errors || v.errors.is_empty(), "{:?}", v.errors);
        let tables = area_tables(v.entries.values(), &*bounds);
        let definitions = Arc::new(entity_kinds.definitions(v.entries.values()));
        let conditions = mudwright_world::NamedConditions::of(v.entries.values());
        let entries = v
            .entries
            .into_iter()
            .filter(|((k, _), _)| k == "place")
            .map(|((_, id), c)| (id, c))
            .collect();
        let source = WorldSource {
            tables,
            places: Arc::new(Places {
                entries,
                broken: broken.iter().map(|s| (*s).to_owned()).collect(),
                reads: reads.clone(),
                delay: read_delay,
                gate: gate.clone(),
            }),
            start: ("vale".to_owned(), Vec3::new(start, 0.0, 0.0)),
            definitions,
            conditions,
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
            gate,
            navigate: None,
            shown,
            schedule,
            frame_time: TICK,
            hidden: false,
            views: Vec::new(),
            drawn: mudwright_ui::DrawList::default(),
            check: UnloadedAreaCheck::default(),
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
            navigate: self.navigate,
        };
        let report = self.runner.frame(self.frame_time, &mut steps);
        let _ = steps.failure;
        let mut s = self.session.borrow_mut();
        // The save point, between step 3 and step 4.
        s.save_point(&self.runner.states, self.runner.frozen());
        let (requests, end) = s.after_step2(&self.runner.states, self.frame_time);
        for r in requests {
            self.runner.request(r);
        }
        if end {
            self.runner.end_hold();
        }
        // Step 4: the screens declare, and their UI commands are queued or applied.
        let settings = mudwright_screens::Settings::<()>::new();
        let runner = &mut self.runner;
        s.with_world(|world| {
            let views = mudwright_screens::Views::new(&settings).with_world(world);
            runner.ui_update(mudwright_ui::Viewport::new(1280, 720), views);
        });
        let commands = self.runner.screens.take_commands();
        s.ui_commands(commands, self.runner.states.runs_ticks());
        let present = s.regions().is_some();
        self.runner.states.set_world_present(present);
        self.runner
            .states
            .set_surroundings_missing(present && !s.surroundings_loaded());
        // Step 5: render-extract decides what the frame draws, and it is submitted.
        let view = s.begin_extract(&mut self.runner.states, self.hidden);
        self.check.submitted(&s, &self.runner.states, view);
        self.views.push(view);
        self.drawn = self.runner.draw_list(view);
        report
    }

    /// What the last frame drew.
    fn view(&self) -> FrameView {
        *self.views.last().unwrap()
    }

    fn frame(&mut self) -> FrameReport {
        self.frame_with(&mut |_, _| {})
    }

    /// A frame whose ticks run the tick's systems, so the in-game clock advances.
    fn frame_ticking(&mut self) -> FrameReport {
        self.frame_ticking_with(|_| {})
    }

    /// A ticking frame whose ticks first run `before` on the session.
    fn frame_ticking_with(&mut self, mut before: impl FnMut(&mut Session)) -> FrameReport {
        let schedule = self.schedule.clone();
        self.frame_with(&mut |s, _| {
            before(s);
            let mut schedule = schedule.borrow_mut();
            for phase in [
                mudwright_ecs::Phase::PreTick,
                mudwright_ecs::Phase::Tick,
                mudwright_ecs::Phase::PostTick,
            ] {
                schedule.run_phase(&mut s.world, phase);
            }
        })
    }

    fn clock(&self) -> mudwright_world::Clock {
        *self
            .session
            .borrow()
            .world
            .resource::<mudwright_world::Clock>()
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
        Box::new(move |cx| {
            let save = cx
                .payload
                .and_then(|p| p.downcast_ref::<crate::states::LoadTarget>())
                .and_then(|t| match t {
                    crate::states::LoadTarget::Save(c) => Some(c.clone()),
                    crate::states::LoadTarget::NewGame => None,
                });
            s.borrow_mut().enter_loading_with(save);
        }),
    );
    let s = session.clone();
    states.engine_on_enter(
        StateId::MAIN_MENU,
        Box::new(move |_| s.borrow_mut().unload()),
    );
    let s = session.clone();
    states.engine_on_enter(StateId::EXIT, Box::new(move |_| s.borrow_mut().exit()));
    #[cfg(feature = "editor")]
    {
        let s = session.clone();
        states.engine_on_enter(
            StateId::EDIT,
            Box::new(move |cx| s.borrow_mut().enter_edit(cx)),
        );
        let s = session.clone();
        states.engine_on_enter(
            StateId::PLAY,
            Box::new(move |cx| s.borrow_mut().enter_play(cx)),
        );
    }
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
    // A dropped item, which nothing the player needs depends on: Loading ends normally.
    let with_item = format!("[[item]]\nid = \"lamp\"\nname = \"Lamp\"\n\n{content}");
    let mut h = Harness::dropping(&with_item, 0.0);
    h.new_game();
    assert_eq!(h.state(), StateId::PLAY);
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

/// Home in `vale` with a gate to the hall in `cave`, whose region has the test terrain and
/// whose hall needs no assets.
fn terrain_crossing() -> String {
    format!(
        "[[region]]\nid = \"vale\"\n\n[[region]]\nid = \"cave\"\nterrain = \"{TERRAIN}\"\n\n{}[[place]]\nid = \"hall\"\nregion = \"cave\"\nentities = [{{ id = \"entry\", position = [1000, 0, 0] }}]\n",
        place(
            "home",
            0.0,
            "",
            "tex/a",
            "{ id = \"gate\", position = [500, 0, 0], transition = { region = \"cave\", target = \"hall#entry\" } }",
        )
    )
}

// req: ENG-WORLD-016
#[test]
fn hold_after_a_crossing_lasts_until_the_terrain_is_loaded() {
    let mut h = Harness::new(&terrain_crossing(), 0.0, &[], &[]);
    h.new_game();
    h.session
        .borrow_mut()
        .assets
        .set_read_delay(Duration::from_millis(300));
    let hold = h.session.borrow_mut().cross("home#gate").expect("Hold");
    h.runner.request(hold);
    let mut held_with_hall_loaded = false;
    for _ in 0..1000 {
        h.frame();
        let s = h.session.borrow();
        let terrain = s.regions().unwrap().streaming().terrain_stage();
        if h.state() == StateId::PLAY {
            assert_eq!(terrain, Some(TerrainStage::Loaded), "Hold ended first");
            break;
        }
        assert_eq!(h.state(), StateId::HOLD);
        if s.regions().unwrap().streaming().stage("hall") == Some(AreaStage::Loaded) {
            held_with_hall_loaded = true;
        }
        drop(s);
        if h.session.borrow().pool.pending() > 0 {
            h.session.borrow_mut().pool.wait_for_results(1);
        }
    }
    assert_eq!(h.state(), StateId::PLAY);
    assert!(
        held_with_hall_loaded,
        "every area was ready while the terrain loaded"
    );
}

// req: ENG-TER-031
#[test]
fn terrain_uploads_are_capped_at_64_mb_per_frame_in_loading_and_hold_and_4_mb_in_play() {
    use mudwright_render::{Scene, TERRAIN_UPLOAD_CAP_LOADING, TERRAIN_UPLOAD_CAP_OTHER};
    let cap = |h: &Harness| {
        h.session
            .borrow()
            .world
            .resource::<Scene>()
            .terrain_upload_cap
    };
    let mut h = Harness::new(&terrain_crossing(), 0.0, &[], &[]);
    h.session.borrow_mut().world.insert_resource(Scene::new());
    h.session
        .borrow_mut()
        .assets
        .set_read_delay(Duration::from_millis(300));
    h.runner.request(
        Request::to(StateId::LOADING, "test")
            .0
            .with_payload(crate::states::LoadTarget::NewGame),
    );
    h.frame();
    assert_eq!(h.state(), StateId::LOADING);
    assert_eq!(cap(&h), TERRAIN_UPLOAD_CAP_LOADING);
    h.until(StateId::PLAY, 500);
    assert_eq!(cap(&h), TERRAIN_UPLOAD_CAP_OTHER);
    let hold = h.session.borrow_mut().cross("home#gate").expect("Hold");
    h.runner.request(hold);
    h.frame();
    assert_eq!(h.state(), StateId::HOLD);
    assert_eq!(cap(&h), TERRAIN_UPLOAD_CAP_LOADING);
    h.until(StateId::PLAY, 1000);
    assert_eq!(cap(&h), TERRAIN_UPLOAD_CAP_OTHER);
}

// req: ENG-TER-020, ENG-TER-034
#[test]
fn a_region_whose_terrain_layer_texture_is_corrupt_enters_play_standing_on_the_terrain() {
    use mudwright_physics::{LayerMask, Layers, QueryFilter};
    use mudwright_world::{Physics, TerrainJobKind};
    let content = format!(
        "[[region]]\nid = \"vale\"\nterrain = \"{TERRAIN}\"\n\n[[region]]\nid = \"cave\"\n\n{}",
        place("home", 0.0, "", "tex/a", "")
    );
    let physics = mudwright_physics::PhysicsWorld::new(Layers::new(), TICK.as_secs_f32());
    let mut h = Harness::build(
        &content,
        0.0,
        &[],
        &["t/l0_color"],
        Duration::ZERO,
        false,
        Extras {
            physics: Some(physics),
            ..Extras::default()
        },
    );
    h.new_game();
    // The height field was built in Loading: the log holds its one height field job, last.
    let jobs = h
        .session
        .borrow()
        .regions()
        .unwrap()
        .streaming()
        .terrain_jobs()
        .to_vec();
    assert_eq!(
        jobs.last().map(|j| j.kind),
        Some(TerrainJobKind::HeightField)
    );
    assert_eq!(
        jobs.iter()
            .filter(|j| j.kind == TerrainJobKind::HeightField)
            .count(),
        1
    );
    for _ in 0..120 {
        h.frame_ticking();
        assert_eq!(h.state(), StateId::PLAY);
    }
    let s = h.session.borrow();
    // No terrain job ran in Play.
    assert_eq!(s.regions().unwrap().streaming().terrain_jobs(), &jobs[..]);
    // The player stands on the terrain's height field, the only ground there is.
    let player = s.player().unwrap();
    let at = s.world.get::<Transform>(player).unwrap().translation;
    assert_eq!(
        s.world.get::<CharacterMotion>(player).map(|m| m.mode()),
        Some(MovementMode::Grounded)
    );
    assert!(at.y.abs() < 0.05, "the player stands at {at}");
    let physics = s.world.resource::<Physics>();
    let beside = physics
        .world
        .cast_ray(
            at + Vec3::new(1.0, 5.0, 0.0),
            Vec3::NEG_Y,
            10.0,
            QueryFilter::layers(LayerMask::ALL),
        )
        .unwrap();
    assert_eq!(Some(beside.body), physics.terrain_body());
}

// req: ENG-WORLD-033
#[test]
fn crossing_into_a_region_whose_terrain_is_corrupted_ends_in_main_menu() {
    let mut h = Harness::new(&terrain_crossing(), 0.0, &[], &[TERRAIN]);
    h.new_game();
    let hold = h.session.borrow_mut().cross("home#gate").expect("Hold");
    h.runner.request(hold);
    h.until(StateId::MAIN_MENU, 500);
    let shown = h.shown.borrow().clone().unwrap_or_default();
    assert!(shown.contains(TERRAIN), "the error names the file: {shown}");
    // The process keeps running: frames go on in Main menu.
    for _ in 0..5 {
        h.frame();
    }
    assert_eq!(h.state(), StateId::MAIN_MENU);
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

// req: ENG-PHYS-091
#[test]
fn post_tick_returns_a_stuck_player_to_their_last_safe_position() {
    let content = place("home", 0.0, "", "tex/a", "");
    let mut h = Harness::new(&content, 0.0, &[], &[]);
    h.new_game();
    let (player, safe) = {
        let s = h.session.borrow();
        let p = s.player().unwrap();
        (p, s.world.get::<Transform>(p).unwrap().translation)
    };
    // Physics found the player stuck 3 m from the safe position, with no navmesh near.
    let mut once = true;
    h.frame_with(&mut |s, _| {
        if std::mem::take(&mut once) {
            s.world.get_mut::<Transform>(player).unwrap().translation = safe + Vec3::X * 3.0;
            s.world.insert_resource(PlayerStuck(true));
        }
    });
    let s = h.session.borrow();
    assert_eq!(s.world.get::<Transform>(player).unwrap().translation, safe);
    assert_eq!(*s.world.resource::<PlayerStuck>(), PlayerStuck(false));
    assert_eq!(s.reports.len(), 1, "{:?}", s.reports);
    assert!(
        s.reports[0].contains("the player couldn't get free of an overlap"),
        "{:?}",
        s.reports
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

mod leaving_the_bound {
    use mudwright_physics::{BodyDesc, BodyId, BodyKind, Layer, Layers, Owner, Pose, Shape};
    use mudwright_world::{MovementIntent, Physics};

    use super::*;

    /// A physics world whose ground, a slab owned by the terrain with its top at height 0,
    /// reaches 100 m around the origin, and the ground's body.
    fn grounded() -> (mudwright_physics::PhysicsWorld, BodyId) {
        let mut w = mudwright_physics::PhysicsWorld::new(Layers::new(), TICK.as_secs_f32());
        let ground = w
            .add_body(BodyDesc::new(
                BodyKind::Static,
                Pose::at(Vec3::new(0.0, -0.5, 0.0)),
                Shape::Box {
                    half_extents: Vec3::new(100.0, 0.5, 100.0),
                },
                Layer::WORLD,
                Owner::Terrain,
            ))
            .unwrap();
        (w, ground)
    }

    fn harness() -> (Harness, BodyId) {
        let (physics, ground) = grounded();
        let content = place("home", 0.0, "", "tex/a", "");
        let mut h = Harness::with_physics(&content, 0.0, physics);
        h.new_game();
        (h, ground)
    }

    fn disable(s: &mut Session, ground: BodyId) {
        assert!(s.world.resource_mut::<Physics>().world.remove_body(ground));
    }

    fn walk(s: &mut Session, velocity: Vec3) {
        let player = s.player().unwrap();
        s.world.insert(
            player,
            MovementIntent {
                velocity,
                ..MovementIntent::default()
            },
        );
    }

    /// The player's position and whether physics has them on the ground.
    fn player(s: &Session) -> (Vec3, bool) {
        let p = s.player().unwrap();
        let grounded = s
            .world
            .get::<CharacterMotion>(p)
            .is_some_and(|m| m.mode() == MovementMode::Grounded);
        (s.world.get::<Transform>(p).unwrap().translation, grounded)
    }

    /// Ticks until the player has left the bound, at most 4,000; the player's position in
    /// the tick of the return, and the sample the once-a-second sampling last recorded on the
    /// ground, if any.
    fn fall_past_the_bound(h: &mut Harness) -> (Vec3, Option<Vec3>) {
        let mut sample = None;
        let mut lowest = 0.0f32;
        for _ in 0..4000 {
            h.frame_ticking();
            let s = h.session.borrow();
            if !s.reports.is_empty() {
                assert!(lowest < -BOUND_DEPTH, "returned from {lowest} m");
                return (player(&s).0, sample);
            }
            let (at, grounded) = player(&s);
            lowest = lowest.min(at.y);
            if s.ticks.is_multiple_of(SECOND_TICKS) && grounded {
                sample = Some(at);
            }
        }
        panic!("the player never left the bound");
    }

    /// How deep the player is seen in the tick before the return: the bound is 4,000 m from
    /// the origin (ADR-0004), and the last tick of the fall covers under 10 m.
    const BOUND_DEPTH: f32 = 3990.0;

    // req: ENG-WORLD-004
    #[test]
    fn a_player_falling_through_the_ground_returns_to_the_last_on_ground_sample() {
        let (mut h, ground) = harness();
        // Walking along +x for 3.5 s: the samples follow the player on the ground.
        let mut sample = None;
        for _ in 0..210 {
            h.frame_ticking_with(|s| walk(s, Vec3::new(2.0, 0.0, 0.0)));
            let s = h.session.borrow();
            let (at, grounded) = player(&s);
            if s.ticks.is_multiple_of(SECOND_TICKS) && grounded {
                sample = Some(at);
            }
        }
        let sample = sample.unwrap();
        assert!(sample.x > 2.0 && sample.y.abs() < 0.1, "{sample}");
        // The ground goes, and the player falls on, still walking, until past the bound.
        h.frame_ticking_with(|s| disable(s, ground));
        let (returned, later) = fall_past_the_bound(&mut h);
        assert_eq!(later, None, "no sample while falling");
        assert!(
            returned.distance(sample) <= 1.0,
            "returned to {returned}, last sample {sample}"
        );
        let s = h.session.borrow();
        assert_eq!(s.reports.len(), 1, "{:?}", s.reports);
        assert!(
            s.reports[0].contains("left the region's bound"),
            "{:?}",
            s.reports
        );
    }

    // req: ENG-WORLD-004
    #[test]
    fn a_player_falling_right_after_a_teleport_returns_to_the_arrival_position() {
        let (mut h, ground) = harness();
        // On the ground at the start for over a second, so a sample there is recorded.
        for _ in 0..90 {
            h.frame_ticking();
        }
        assert!(h.session.borrow().bound.last_safe().length() < 0.1);
        let arrival = Vec3::new(20.0, 0.0, 10.0);
        let mut once = true;
        h.frame_ticking_with(|s| {
            if std::mem::take(&mut once) {
                s.teleport(arrival);
                disable(s, ground);
            }
        });
        let (returned, sample) = fall_past_the_bound(&mut h);
        assert_eq!(sample, None);
        assert!(
            returned.distance(arrival) <= 1.0,
            "returned to {returned}, arrival {arrival}"
        );
        assert_eq!(h.session.borrow().reports.len(), 1);
    }
}

mod saves {
    use super::*;
    use mudwright_world::{BuildInfo, SaveStore, Slot};

    fn build() -> BuildInfo {
        BuildInfo {
            game_id: "testgame".to_owned(),
            save_version: 2,
            oldest_supported: 1,
        }
    }

    fn enable(h: &Harness, dir: &Dir) {
        h.session.borrow_mut().enable_saves(SaveSetup {
            store: SaveStore::new(&dir.0, build(), 3),
            build: build(),
            migrations: Vec::new(),
            variables: Vec::new(),
            mods: Vec::new(),
            entry_exists: Box::new(|_| true),
        });
    }

    fn content() -> String {
        [
            place(
                "home",
                0.0,
                "",
                "tex/a",
                "{ id = \"chest\", position = [3, 0, 0] }",
            ),
            place("far", 2000.0, "", "tex/b", ""),
        ]
        .concat()
    }

    fn request(h: &Harness, slot: Slot) -> Result<(), String> {
        let states = &h.runner.states;
        h.session.borrow_mut().request_save(slot, states)
    }

    fn settle_writes(h: &mut Harness) -> Vec<SaveOutcome> {
        let mut out = Vec::new();
        for _ in 0..500 {
            h.frame();
            let pending = h.session.borrow().pool.pending();
            if pending > 0 {
                h.session.borrow_mut().pool.wait_for_results(1);
            }
            out.extend(h.session.borrow_mut().take_save_outcomes());
            if !h.session.borrow().saves_pending() {
                break;
            }
        }
        out
    }

    // req: ENG-LOOP-022
    #[test]
    fn a_save_without_a_world_or_in_exit_is_rejected() {
        let dir = Dir::new();
        let mut h = Harness::new(&content(), 0.0, &[], &[]);
        enable(&h, &dir);
        assert!(request(&h, Slot::Quick).unwrap_err().contains("no world"));
        h.new_game();
        assert!(request(&h, Slot::Quick).is_ok());
        h.runner.request(Request::to(StateId::EXIT, "quit").0);
        h.frame();
        assert!(request(&h, Slot::Auto).unwrap_err().contains("exiting"));
    }

    // req: ENG-LOOP-045, ENG-LOOP-058
    #[test]
    fn a_request_is_pending_at_once_and_one_per_slot() {
        let dir = Dir::new();
        let mut h = Harness::new(&content(), 0.0, &[], &[]);
        enable(&h, &dir);
        h.new_game();
        request(&h, Slot::Quick).unwrap();
        request(&h, Slot::Quick).unwrap();
        request(&h, Slot::Auto).unwrap();
        assert_eq!(
            h.session.borrow().pending_saves(),
            [Slot::Quick, Slot::Auto]
        );
        let outcomes = settle_writes(&mut h);
        assert_eq!(outcomes.len(), 2);
        assert!(outcomes.iter().all(|o| o.result.is_ok()));
    }

    // req: ENG-LOOP-010
    #[test]
    fn a_save_requested_in_hold_waits_until_the_surroundings_load() {
        let dir = Dir::new();
        let mut h = Harness::with_read_delay(&content(), 0.0, &[], &[], Duration::from_millis(30));
        enable(&h, &dir);
        h.new_game();
        h.session.borrow_mut().teleport(Vec3::new(2000.0, 0.0, 0.0));
        h.frame();
        assert_eq!(h.state(), StateId::HOLD);
        request(&h, Slot::Quick).unwrap();
        h.frame();
        assert_eq!(
            h.session.borrow().pending_saves(),
            [Slot::Quick],
            "held back"
        );
        let outcomes = settle_writes(&mut h);
        assert_eq!(h.state(), StateId::PLAY);
        assert!(outcomes[0].result.is_ok());
    }

    // req: ENG-REN-081
    #[test]
    fn a_save_from_the_pause_menu_requests_a_thumbnail_of_its_frame_and_stores_it() {
        let dir = Dir::new();
        let mut h = Harness::new(&content(), 0.0, &[], &[]);
        enable(&h, &dir);
        let thumbnails = mudwright_render::ThumbnailRequests::default();
        h.session.borrow_mut().set_thumbnails(thumbnails.clone());
        h.new_game();
        h.runner.request(Request::to(StateId::PAUSED, "test").0);
        h.frame();
        request(&h, Slot::Quick).unwrap();
        assert_eq!(thumbnails.pending(), 0);
        h.frame();
        assert_eq!(
            thumbnails.pending(),
            1,
            "serialized in this frame, which render draws next"
        );
        let (w, h_) = mudwright_render::THUMBNAIL_SIZE;
        thumbnails.serve_without_gpu(&vec![70; (w * h_ * 4) as usize]);
        let outcomes = settle_writes(&mut h);
        let path = outcomes[0].result.as_ref().unwrap();
        let build = h.session.borrow().saves.as_ref().unwrap().0.build.clone();
        let file = mudwright_world::decode_save(&std::fs::read(path).unwrap(), &build).unwrap();
        let thumbnail = file.listing.thumbnail.expect("the save has a thumbnail");
        assert_eq!(thumbnail.format, mudwright_render::THUMBNAIL_FORMAT);
    }

    // req: ENG-LOOP-021, ENG-LOOP-030, ENG-LOOP-019
    #[test]
    fn pending_saves_are_written_before_unloading_or_exiting_and_held_ones_drop() {
        let dir = Dir::new();
        // Save and quit to the main menu in one frame: written before the world unloads.
        let mut h = Harness::new(&content(), 0.0, &[], &[]);
        enable(&h, &dir);
        h.new_game();
        request(&h, Slot::Quick).unwrap();
        h.runner.request(Request::to(StateId::PAUSED, "test").0);
        h.frame();
        request(&h, Slot::Auto).unwrap();
        h.runner.request(Request::to(StateId::MAIN_MENU, "test").0);
        let outcomes = settle_writes(&mut h);
        assert_eq!(h.state(), StateId::MAIN_MENU);
        assert!(
            outcomes.iter().filter(|o| o.result.is_ok()).count() >= 2,
            "{outcomes:?}"
        );
        // A save pending at Exit, not held back, is written.
        let mut h = Harness::new(&content(), 0.0, &[], &[]);
        enable(&h, &dir);
        h.new_game();
        request(&h, Slot::NewManual).unwrap();
        h.runner.request(Request::to(StateId::EXIT, "quit").0);
        let outcomes = settle_writes(&mut h);
        assert!(
            outcomes
                .iter()
                .any(|o| o.slot == Slot::NewManual && o.result.is_ok())
        );
        // A save held back when Exit is entered drops, reported as not written.
        let mut h = Harness::with_read_delay(&content(), 0.0, &[], &[], Duration::from_millis(200));
        enable(&h, &dir);
        h.new_game();
        h.session.borrow_mut().teleport(Vec3::new(2000.0, 0.0, 0.0));
        h.frame();
        request(&h, Slot::Quick).unwrap();
        h.runner.request(Request::to(StateId::EXIT, "quit").0);
        h.frame();
        let outcomes = h.session.borrow_mut().take_save_outcomes();
        assert_eq!(outcomes.len(), 1);
        assert!(
            outcomes[0]
                .result
                .as_ref()
                .unwrap_err()
                .contains("wasn't written")
        );
    }

    // req: ENG-LOOP-024, ENG-SAVE-067
    #[test]
    fn a_failed_check_changes_nothing() {
        let dir = Dir::new();
        let mut h = Harness::new(&content(), 0.0, &[], &[]);
        enable(&h, &dir);
        h.new_game();
        request(&h, Slot::Quick).unwrap();
        let outcomes = settle_writes(&mut h);
        let path = outcomes[0].result.clone().unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        let entities = h.session.borrow().world.entity_count();
        assert!(h.session.borrow().check(&bytes).is_err());
        assert_eq!(h.state(), StateId::PLAY);
        assert_eq!(h.session.borrow().world.entity_count(), entities);
        // A checked save the screen discards is freed.
        let checked = Rc::new(
            h.session
                .borrow()
                .check(&std::fs::read(&path).unwrap())
                .unwrap(),
        );
        let weak = Rc::downgrade(&checked);
        drop(checked);
        assert!(weak.upgrade().is_none());
    }

    // req: ENG-SAVE-033, ENG-SAVE-052
    #[test]
    fn loading_a_save_continues_its_playthrough_and_saves_in_the_builds_version() {
        let dir = Dir::new();
        let mut h = Harness::new(&content(), 0.0, &[], &[]);
        enable(&h, &dir);
        h.new_game();
        let first = h.session.borrow().playthrough();
        request(&h, Slot::NewManual).unwrap();
        let path = settle_writes(&mut h)[0].result.clone().unwrap();
        // A new game is another playthrough.
        h.runner.request(
            Request::to(StateId::LOADING, "test")
                .0
                .with_payload(crate::states::LoadTarget::NewGame),
        );
        h.frame();
        h.until(StateId::PLAY, 500);
        assert_ne!(h.session.borrow().playthrough(), first);
        let checked = h
            .session
            .borrow()
            .check(&std::fs::read(&path).unwrap())
            .unwrap();
        h.runner.request(
            Request::to(StateId::LOADING, "load screen")
                .0
                .with_payload(crate::states::LoadTarget::Save(Rc::new(checked))),
        );
        h.frame();
        h.until(StateId::PLAY, 500);
        assert_eq!(h.session.borrow().playthrough(), first);
        request(&h, Slot::Quick).unwrap();
        let quick = settle_writes(&mut h)[0].result.clone().unwrap();
        assert_eq!(
            quick.parent(),
            path.parent(),
            "the loaded playthrough's quicksave"
        );
        let file = mudwright_world::decode_save(&std::fs::read(&quick).unwrap(), &build()).unwrap();
        assert_eq!(file.save_version, 2);
    }

    fn load(h: &mut Harness, path: &std::path::Path) {
        let checked = h
            .session
            .borrow()
            .check(&std::fs::read(path).unwrap())
            .unwrap();
        h.runner.request(
            Request::to(StateId::LOADING, "load screen")
                .0
                .with_payload(crate::states::LoadTarget::Save(Rc::new(checked))),
        );
        h.frame();
        h.until(StateId::PLAY, 500);
    }

    // req: ENG-WORLD-035
    #[test]
    fn a_loaded_save_loads_required_and_always_loaded_areas_before_play() {
        let dir = Dir::new();
        let sky = place("sky", 0.0, "always_loaded = true\n", "tex/b", "");
        let mut h = Harness::new(&[content(), sky].concat(), 0.0, &[], &[]);
        enable(&h, &dir);
        h.new_game();
        h.session.borrow_mut().teleport(Vec3::new(2000.0, 0.0, 0.0));
        h.frame();
        h.until(StateId::PLAY, 500);
        h.frame();
        request(&h, Slot::Quick).unwrap();
        let path = settle_writes(&mut h)[0].result.clone().unwrap();
        let ticks = h.runner.tick_count();
        load(&mut h, &path);
        assert_eq!(h.runner.tick_count(), ticks, "no tick ran before Play");
        assert_eq!(h.stage("far"), Some(AreaStage::Loaded));
        assert_eq!(h.stage("sky"), Some(AreaStage::Loaded));
        assert_eq!(h.stage("home"), None);
    }

    // req: ENG-SAVE-024
    #[test]
    fn a_load_past_the_size_warns_once_naming_both_sizes() {
        let dir = Dir::new();
        let mut h = Harness::new(&content(), 0.0, &[], &[]);
        enable(&h, &dir);
        h.new_game();
        {
            let mut s = h.session.borrow_mut();
            let player = s.regions().unwrap().streaming().player_entity().unwrap();
            s.world.insert(
                player,
                Blob {
                    data: "x".repeat(2 << 20),
                },
            );
        }
        request(&h, Slot::Quick).unwrap();
        let path = settle_writes(&mut h)[0].result.clone().unwrap();
        // Another run of the build, with the size set to 1 MiB.
        let mut g = Harness::new(&content(), 0.0, &[], &[]);
        enable(&g, &dir);
        g.session
            .borrow_mut()
            .writer_mut()
            .unwrap()
            .set_warning_size(1 << 20);
        load(&mut g, &path);
        let warned = |g: &Harness| {
            g.session
                .borrow()
                .reports
                .iter()
                .filter(|r| r.contains("world state is"))
                .cloned()
                .collect::<Vec<_>>()
        };
        let w = warned(&g);
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains(&(1u64 << 20).to_string()), "{}", w[0]);
        let size: u64 = w[0]
            .split_whitespace()
            .find_map(|t| t.parse().ok())
            .unwrap();
        assert!(size > 2 << 20, "{}", w[0]);
        // Loading it again in the same run warns no more, and the game runs on.
        load(&mut g, &path);
        assert_eq!(warned(&g).len(), 1);
        assert_eq!(g.state(), StateId::PLAY);
    }

    // req: ENG-SAVE-027
    #[test]
    fn a_save_in_the_second_region_loads_there_from_main_menu() {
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
        let dir = Dir::new();
        let mut h = Harness::new(&content, 0.0, &[], &[]);
        enable(&h, &dir);
        h.new_game();
        let hold = h.session.borrow_mut().cross("home#gate").expect("Hold");
        h.runner.request(hold);
        h.frame();
        h.until(StateId::PLAY, 500);
        assert_eq!(h.session.borrow().regions().unwrap().region(), "cave");
        let at = Vec3::new(1004.0, 0.0, 2.0);
        {
            let mut s = h.session.borrow_mut();
            let player = s.regions().unwrap().streaming().player_entity().unwrap();
            s.world.teleport(player, Transform::from_translation(at));
        }
        h.frame();
        request(&h, Slot::NewManual).unwrap();
        let path = settle_writes(&mut h)[0].result.clone().unwrap();
        h.runner.request(Request::to(StateId::PAUSED, "test").0);
        h.frame();
        h.runner.request(Request::to(StateId::MAIN_MENU, "test").0);
        h.frame();
        h.until(StateId::MAIN_MENU, 200);
        load(&mut h, &path);
        let s = h.session.borrow();
        assert_eq!(s.regions().unwrap().region(), "cave");
        assert_eq!(s.focus_position(), at);
    }

    // req: ENG-SAVE-033
    #[test]
    fn saving_after_loading_an_older_save_writes_the_builds_versions() {
        let dir = Dir::new();
        let old = BuildInfo {
            save_version: 1,
            ..build()
        };
        let mut h = Harness::new(&content(), 0.0, &[], &[]);
        h.session.borrow_mut().enable_saves(SaveSetup {
            store: SaveStore::new(&dir.0, old.clone(), 3),
            build: old.clone(),
            migrations: Vec::new(),
            variables: Vec::new(),
            mods: Vec::new(),
            entry_exists: Box::new(|_| true),
        });
        h.new_game();
        request(&h, Slot::NewManual).unwrap();
        let path = settle_writes(&mut h)[0].result.clone().unwrap();
        assert_eq!(
            mudwright_world::decode_save(&std::fs::read(&path).unwrap(), &old)
                .unwrap()
                .save_version,
            1
        );
        // The build at version 2, with its step from version 1.
        let ran = Rc::new(std::cell::Cell::new(false));
        let mut g = Harness::new(&content(), 0.0, &[], &[]);
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = flag.clone();
        g.session.borrow_mut().enable_saves(SaveSetup {
            store: SaveStore::new(&dir.0, build(), 3),
            build: build(),
            migrations: vec![mudwright_world::Migration {
                version: 2,
                name: "to 2".to_owned(),
                step: Box::new(move |_| {
                    seen.store(true, std::sync::atomic::Ordering::SeqCst);
                    Ok(())
                }),
            }],
            variables: Vec::new(),
            mods: Vec::new(),
            entry_exists: Box::new(|_| true),
        });
        load(&mut g, &path);
        ran.set(flag.load(std::sync::atomic::Ordering::SeqCst));
        assert!(ran.get(), "the step ran");
        request(&g, Slot::Quick).unwrap();
        let quick = settle_writes(&mut g)[0].result.clone().unwrap();
        let (header, _) = mudwright_world::read_listing(&quick, &build()).unwrap();
        assert_eq!(header.container_version, mudwright_world::CONTAINER_VERSION);
        assert_eq!(header.save_version, 2);
    }

    // req: ENG-SAVE-034
    #[test]
    fn a_failing_step_in_play_names_the_step_and_changes_nothing() {
        let dir = Dir::new();
        let old = BuildInfo {
            save_version: 1,
            ..build()
        };
        let mut h = Harness::new(&content(), 0.0, &[], &[]);
        h.session.borrow_mut().enable_saves(SaveSetup {
            store: SaveStore::new(&dir.0, old.clone(), 3),
            build: old,
            migrations: Vec::new(),
            variables: Vec::new(),
            mods: Vec::new(),
            entry_exists: Box::new(|_| true),
        });
        h.new_game();
        request(&h, Slot::NewManual).unwrap();
        let path = settle_writes(&mut h)[0].result.clone().unwrap();
        // The build at version 2, whose step fails, in Play.
        let mut g = Harness::new(&content(), 0.0, &[], &[]);
        g.session.borrow_mut().enable_saves(SaveSetup {
            store: SaveStore::new(&dir.0, build(), 3),
            build: build(),
            migrations: vec![mudwright_world::Migration {
                version: 2,
                name: "split the inventory".to_owned(),
                step: Box::new(|_| Err("no inventory".to_owned())),
            }],
            variables: Vec::new(),
            mods: Vec::new(),
            entry_exists: Box::new(|_| true),
        });
        g.new_game();
        let body = |g: &Harness| {
            let s = g.session.borrow();
            let state = s.snapshot().unwrap();
            mudwright_world::encode_body(&state, &mudwright_world::schema_of(&s.world)).unwrap()
        };
        let before = body(&g);
        let e = g
            .session
            .borrow()
            .check(&std::fs::read(&path).unwrap())
            .unwrap_err();
        assert!(e.detail.contains("`split the inventory`"), "{e}");
        g.frame();
        assert_eq!(g.state(), StateId::PLAY);
        assert_eq!(body(&g), before);
    }

    // req: ENG-LOOP-025
    #[test]
    fn a_load_failure_in_loading_a_save_enters_main_menu() {
        let dir = Dir::new();
        let mut h = Harness::new(&content(), 0.0, &[], &[]);
        enable(&h, &dir);
        h.new_game();
        request(&h, Slot::Quick).unwrap();
        let path = settle_writes(&mut h)[0].result.clone().unwrap();
        // The same content, with the area under the saved player now corrupted on disk.
        let mut g = Harness::new(&content(), 0.0, &["home"], &[]);
        enable(&g, &dir);
        let checked = g
            .session
            .borrow()
            .check(&std::fs::read(&path).unwrap())
            .unwrap();
        g.runner.request(
            Request::to(StateId::LOADING, "load screen")
                .0
                .with_payload(crate::states::LoadTarget::Save(Rc::new(checked))),
        );
        g.frame();
        g.until(StateId::MAIN_MENU, 200);
        let shown = g.shown.borrow().clone().unwrap_or_default();
        assert!(shown.contains("`home`"), "{shown}");
    }

    /// What render reports for its device-loss test hook (ENG-REN-034).
    fn device_lost() -> String {
        mudwright_render::GpuFailure::DeviceLost("test hook".to_owned()).to_string()
    }

    fn save_count(dir: &Dir) -> usize {
        SaveStore::new(&dir.0, build(), 3).list().len()
    }

    /// What render reports for a failed GPU allocation other than for a texture detail part.
    fn out_of_memory() -> String {
        mudwright_render::GpuFailure::OutOfMemory("test hook".to_owned()).to_string()
    }

    /// The GPU fails with `problem` in the harness's current state; returns the slots of the
    /// saves written by then.
    fn fail_gpu(h: &mut Harness, problem: &str) -> Vec<Slot> {
        let exit = h.session.borrow_mut().gpu_failed(problem, &h.runner.states);
        assert_eq!(exit.target(), Target::State(StateId::EXIT));
        let outcomes = settle_writes(h);
        outcomes
            .into_iter()
            .filter(|o| o.result.is_ok())
            .map(|o| o.slot)
            .collect()
    }

    // req: ENG-REN-034
    #[test]
    fn a_gpu_failure_in_play_writes_an_autosave_of_that_moment() {
        let dir = Dir::new();
        let mut h = Harness::new(&content(), 0.0, &[], &[]);
        enable(&h, &dir);
        h.new_game();
        let player = |h: &Harness| {
            h.session
                .borrow()
                .regions()
                .unwrap()
                .streaming()
                .player_entity()
                .unwrap()
        };
        let at = Vec3::new(5.0, 0.0, 2.0);
        let p = player(&h);
        h.session
            .borrow_mut()
            .world
            .teleport(p, Transform::from_translation(at));
        h.frame();
        let exit = h
            .session
            .borrow_mut()
            .gpu_failed(&device_lost(), &h.runner.states);
        assert_eq!(exit.target(), Target::State(StateId::EXIT));
        // The world moves on after the loss; the autosave holds the moment of the loss.
        h.session
            .borrow_mut()
            .world
            .teleport(p, Transform::from_translation(Vec3::new(9.0, 0.0, 0.0)));
        let outcomes = settle_writes(&mut h);
        assert_eq!(outcomes.len(), 1, "{outcomes:?}");
        assert_eq!(outcomes[0].slot, Slot::Auto);
        let path = outcomes[0].result.clone().unwrap();
        h.runner.request(Request::to(StateId::PAUSED, "test").0);
        h.frame();
        h.runner.request(Request::to(StateId::MAIN_MENU, "test").0);
        h.until(StateId::MAIN_MENU, 200);
        load(&mut h, &path);
        assert_eq!(h.session.borrow().focus_position(), at);
        // A failed allocation in Play writes one too, and either failure in Paused entered
        // from Play.
        assert_eq!(fail_gpu(&mut h, &out_of_memory()), [Slot::Auto]);
        h.runner.request(Request::to(StateId::PAUSED, "test").0);
        h.frame();
        assert_eq!(h.state(), StateId::PAUSED);
        for problem in [device_lost(), out_of_memory()] {
            assert_eq!(fail_gpu(&mut h, &problem), [Slot::Auto]);
        }
    }

    // req: ENG-REN-034
    #[test]
    fn a_gpu_failure_outside_play_writes_no_save() {
        let dir = Dir::new();
        // Main menu.
        let mut h = Harness::with_read_delay(&content(), 0.0, &[], &[], Duration::from_millis(30));
        enable(&h, &dir);
        assert_eq!(h.state(), StateId::MAIN_MENU);
        for problem in [device_lost(), out_of_memory()] {
            assert!(fail_gpu(&mut h, &problem).is_empty());
        }
        assert_eq!(save_count(&dir), 0);
        // Loading.
        h.runner.request(
            Request::to(StateId::LOADING, "test")
                .0
                .with_payload(crate::states::LoadTarget::NewGame),
        );
        h.frame();
        assert_eq!(h.state(), StateId::LOADING);
        let exit = h
            .session
            .borrow_mut()
            .gpu_failed(&device_lost(), &h.runner.states);
        assert_eq!(exit.target(), Target::State(StateId::EXIT));
        assert!(!h.session.borrow().saves_pending());
        assert!(h.session.borrow_mut().take_save_outcomes().is_empty());
        h.until(StateId::PLAY, 500);
        // A save from Play stands; Hold and Paused entered from Hold write none.
        request(&h, Slot::Quick).unwrap();
        settle_writes(&mut h);
        assert_eq!(save_count(&dir), 1);
        h.session
            .borrow_mut()
            .assets
            .set_read_delay(Duration::from_secs(2));
        h.session.borrow_mut().teleport(Vec3::new(2000.0, 0.0, 0.0));
        h.frame();
        h.frame();
        assert_eq!(h.state(), StateId::HOLD);
        let exit = h
            .session
            .borrow_mut()
            .gpu_failed(&device_lost(), &h.runner.states);
        assert_eq!(exit.target(), Target::State(StateId::EXIT));
        h.runner.request(Request::to(StateId::PAUSED, "test").0);
        h.frame();
        assert_eq!(h.state(), StateId::PAUSED);
        assert_eq!(h.runner.states.resume_target(), Some(StateId::HOLD));
        let exit = h
            .session
            .borrow_mut()
            .gpu_failed(&device_lost(), &h.runner.states);
        assert_eq!(exit.target(), Target::State(StateId::EXIT));
        assert!(!h.session.borrow().saves_pending());
        assert!(h.session.borrow_mut().take_save_outcomes().is_empty());
        assert_eq!(save_count(&dir), 1);
    }
}

mod exit_with_saves {
    use std::time::Instant;

    use super::*;
    use crate::exit::{CloseAction, ExitLifecycle, ExitReport, ExitStep, gpu_failure};
    use crate::states::FatalError;
    use mudwright_world::{BuildInfo, SaveStore, Slot};

    fn enable(h: &Harness, dir: &Dir) {
        let build = BuildInfo {
            game_id: "testgame".to_owned(),
            save_version: 1,
            oldest_supported: 1,
        };
        h.session.borrow_mut().enable_saves(SaveSetup {
            store: SaveStore::new(&dir.0, build.clone(), 3),
            build,
            migrations: Vec::new(),
            variables: Vec::new(),
            mods: Vec::new(),
            entry_exists: Box::new(|_| true),
        });
    }

    /// Enters Exit with the saves the session holds, and runs frames as the app does: the
    /// session's outcomes become Exit's reports, and Exit waits while saves are pending.
    fn quit(
        h: &mut Harness,
        fatal: &[&str],
        confirm: bool,
        max: usize,
    ) -> (ExitLifecycle, Vec<ExitStep>) {
        h.runner.request(Request::to(StateId::EXIT, "quit").0);
        h.frame();
        let mut exit =
            ExitLifecycle::enter(Instant::now(), fatal.iter().map(|f| FatalError::new(f)));
        let mut steps = Vec::new();
        for _ in 0..max {
            for o in h.session.borrow_mut().take_save_outcomes() {
                if let Err(e) = o.result {
                    let report = if e.contains("wasn't written") {
                        ExitReport::SaveDropped(o.slot)
                    } else {
                        ExitReport::SaveFailed(o.slot)
                    };
                    exit.save_not_written(report);
                }
            }
            let pending = h.session.borrow().saves_pending();
            let step = exit.step(pending, false);
            steps.push(step.clone());
            match step {
                ExitStep::Done(_) => break,
                ExitStep::Show(_) if confirm => exit.confirm(),
                _ => {}
            }
            h.frame();
            if h.session.borrow().pool.pending() > 0 {
                h.session.borrow_mut().pool.wait_for_results(1);
            }
        }
        (exit, steps)
    }

    /// Applies a GPU failure's Exit request and runs Exit as the app does: Exit's fatal
    /// errors are the ones its requests carried.
    fn exit_after_gpu_failure(h: &mut Harness, problem: &str) -> (ExitLifecycle, Vec<ExitStep>) {
        let request = h.session.borrow_mut().gpu_failed(problem, &h.runner.states);
        h.runner.request(request);
        h.frame();
        assert_eq!(h.state(), StateId::EXIT);
        let fatal = h.runner.states.exit_errors().to_vec();
        let mut exit = ExitLifecycle::enter(Instant::now(), fatal);
        let mut steps = Vec::new();
        for _ in 0..500 {
            let pending = h.session.borrow().saves_pending();
            let step = exit.step(pending, false);
            steps.push(step.clone());
            match step {
                ExitStep::Done(_) => break,
                ExitStep::Show(_) => exit.confirm(),
                ExitStep::Wait => {}
            }
            h.frame();
            if h.session.borrow().pool.pending() > 0 {
                h.session.borrow_mut().pool.wait_for_results(1);
            }
        }
        (exit, steps)
    }

    // req: ENG-REN-069, ENG-ARCH-027
    #[test]
    fn a_lost_device_shows_the_problem_and_exits_non_zero() {
        // The panic hook writes crash reports, as the app installs it; nextest runs each test
        // in a process of its own, so the global hook reaches no other test.
        let reports = Dir::new();
        let sink = mudwright_core::LogSink::start(mudwright_core::LogConfig::new(
            reports.0.join("log"),
            false,
        ));
        mudwright_core::crash::install_panic_hook(sink, &reports.0);
        let problem = mudwright_render::GpuFailure::DeviceLost("test hook".to_owned()).to_string();
        // In Play, after the autosave is written; and in the main menu.
        let dir = Dir::new();
        let h = game(&dir);
        let in_menu = Harness::new(&place("home", 0.0, "", "tex/a", ""), 0.0, &[], &[]);
        for mut h in [h, in_menu] {
            let (exit, steps) = exit_after_gpu_failure(&mut h, &problem);
            let shown: Vec<_> = steps
                .iter()
                .filter_map(|s| match s {
                    ExitStep::Show(r) => Some(r.clone()),
                    _ => None,
                })
                .collect();
            assert_eq!(shown, [vec![ExitReport::Fatal(gpu_failure(&problem))]]);
            assert!(problem.contains("the GPU device was lost"));
            assert!(!h.session.borrow().saves_pending());
            assert!(matches!(steps.last(), Some(ExitStep::Done(c)) if *c != 0));
            assert_ne!(exit.exit_code(), 0);
        }
        let written: Vec<_> = std::fs::read_dir(&reports.0)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains("panic"))
            .map(|e| e.file_name())
            .collect();
        let _ = std::panic::take_hook();
        assert!(written.is_empty(), "crash reports: {written:?}");
    }

    fn game(dir: &Dir) -> Harness {
        let mut h = Harness::new(&place("home", 0.0, "", "tex/a", ""), 0.0, &[], &[]);
        enable(&h, dir);
        h.new_game();
        h
    }

    // req: ENG-LOOP-011, ENG-CORE-032, ENG-LOOP-059
    #[test]
    fn exit_waits_for_a_slowed_save_write_and_ends_with_code_0() {
        let dir = Dir::new();
        let mut h = game(&dir);
        let hooks = h.session.borrow_mut().writer_mut().unwrap().hooks.clone();
        hooks.stall();
        h.session
            .borrow_mut()
            .request_save(Slot::NewManual, &h.runner.states)
            .unwrap();
        h.frame();
        // The stalled write keeps Exit waiting; released, it finishes and Exit ends.
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            hooks.release();
        });
        let (exit, steps) = quit(&mut h, &[], true, 2000);
        releaser.join().unwrap();
        assert!(matches!(steps.first(), Some(ExitStep::Wait)));
        assert!(matches!(steps.last(), Some(ExitStep::Done(0))), "{steps:?}");
        assert_eq!(exit.exit_code(), 0);
        let saves = SaveStore::new(
            &dir.0,
            BuildInfo {
                game_id: "testgame".to_owned(),
                save_version: 1,
                oldest_supported: 1,
            },
            3,
        )
        .list();
        assert_eq!(saves.len(), 1);
        assert!(saves[0].listing.is_ok(), "complete and loadable");
    }

    // req: ENG-LOOP-039, ENG-LOOP-059
    #[test]
    fn a_failed_write_in_exit_is_shown_until_confirmed_and_exits_non_zero() {
        let dir = Dir::new();
        let mut h = game(&dir);
        *h.session
            .borrow_mut()
            .writer_mut()
            .unwrap()
            .hooks
            .fail_after
            .lock()
            .unwrap() = Some(3);
        h.session
            .borrow_mut()
            .request_save(Slot::Quick, &h.runner.states)
            .unwrap();
        // Not confirmed: Exit keeps showing the failure.
        let (exit, steps) = quit(&mut h, &[], false, 50);
        assert!(
            matches!(steps.last(), Some(ExitStep::Show(r)) if matches!(r[0], ExitReport::SaveFailed(_)))
        );
        assert_ne!(exit.exit_code(), 0);
    }

    // req: ENG-LOOP-044, ENG-LOOP-050
    #[test]
    fn fatal_errors_show_after_the_pending_save_is_written() {
        let dir = Dir::new();
        let mut h = game(&dir);
        h.session
            .borrow_mut()
            .request_save(Slot::Quick, &h.runner.states)
            .unwrap();
        let (exit, steps) = quit(&mut h, &["the GPU was lost", "a second error"], true, 200);
        let shown = steps.iter().find_map(|s| match s {
            ExitStep::Show(r) => Some(r.clone()),
            _ => None,
        });
        assert_eq!(
            shown,
            Some(vec![
                ExitReport::Fatal(FatalError::new("the GPU was lost")),
                ExitReport::Fatal(FatalError::new("a second error"))
            ])
        );
        assert!(
            !h.session.borrow().saves_pending(),
            "the save was written first"
        );
        assert_ne!(exit.exit_code(), 0);
    }

    // req: ENG-LOOP-020, ENG-LOOP-059
    #[test]
    fn a_late_close_request_abandons_the_write_with_a_non_zero_code() {
        let dir = Dir::new();
        let mut h = game(&dir);
        let hooks = h.session.borrow_mut().writer_mut().unwrap().hooks.clone();
        hooks.stall();
        h.session
            .borrow_mut()
            .request_save(Slot::Quick, &h.runner.states)
            .unwrap();
        h.runner.request(Request::to(StateId::EXIT, "quit").0);
        h.frame();
        let entered = Instant::now();
        let exit = ExitLifecycle::enter(entered, Vec::<FatalError>::new());
        assert_eq!(
            exit.close_request(entered + Duration::from_millis(500)),
            CloseAction::Ignore
        );
        assert_eq!(
            exit.close_request(entered + Duration::from_secs(3)),
            CloseAction::EndNow
        );
        assert!(
            h.session.borrow().saves_pending(),
            "the write is still in progress"
        );
        assert_ne!(exit.abandoned_code(true), 0);
        hooks.release();
        // A save held back when Exit is entered counts as dropped.
        let content = [
            place("home", 0.0, "", "tex/a", ""),
            place("far", 3000.0, "", "tex/b", ""),
        ]
        .concat();
        let mut g = Harness::with_read_delay(&content, 0.0, &[], &[], Duration::from_millis(200));
        enable(&g, &dir);
        g.new_game();
        g.session.borrow_mut().teleport(Vec3::new(3000.0, 0.0, 0.0));
        g.frame();
        g.session
            .borrow_mut()
            .request_save(Slot::Auto, &g.runner.states)
            .unwrap();
        let (exit, _) = quit(&mut g, &[], true, 50);
        assert!(
            exit.reports()
                .iter()
                .any(|r| matches!(r, ExitReport::SaveDropped(_)))
        );
        assert_ne!(exit.exit_code(), 0);
    }
}

mod snapshots {
    use super::*;
    use mudwright_world::{BuildInfo, SaveStore};

    // req: ENG-SAVE-028
    #[test]
    fn a_snapshot_writes_no_file() {
        let dir = Dir::new();
        let mut h = Harness::new(&place("home", 0.0, "", "tex/a", ""), 0.0, &[], &[]);
        let build = BuildInfo {
            game_id: "testgame".to_owned(),
            save_version: 1,
            oldest_supported: 1,
        };
        h.session.borrow_mut().enable_saves(SaveSetup {
            store: SaveStore::new(&dir.0, build.clone(), 3),
            build,
            migrations: Vec::new(),
            variables: Vec::new(),
            mods: Vec::new(),
            entry_exists: Box::new(|_| true),
        });
        h.new_game();
        let listing = |d: &Dir| -> Vec<PathBuf> {
            let mut v: Vec<PathBuf> = walk(&d.0);
            v.sort();
            v
        };
        let before = listing(&dir);
        let snapshot = h.session.borrow().snapshot().unwrap();
        assert_eq!(snapshot.region, "vale");
        assert_eq!(listing(&dir), before);
    }

    fn walk(p: &std::path::Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        if let Ok(d) = std::fs::read_dir(p) {
            for e in d.flatten() {
                let path = e.path();
                if path.is_dir() {
                    out.extend(walk(&path));
                } else {
                    out.push(path);
                }
            }
        }
        out
    }
}

mod conditions_on_load {
    use super::*;
    use mudwright_content::RunValue;
    use mudwright_world::{BuildInfo, SaveStore, Slot, WorldVars};

    // req: ENG-WORLD-020
    #[test]
    fn loading_a_save_checks_conditions_against_its_world_state() {
        let dir = Dir::new();
        let content = format!(
            "[[vars]]\nid = \"world\"\nvars = {{ burned = false }}\n\n{}{}",
            place(
                "intact",
                0.0,
                "when = 'not vars.world.burned'\n",
                "tex/a",
                ""
            ),
            place("ruins", 0.0, "when = 'vars.world.burned'\n", "tex/b", ""),
        );
        let mut h = Harness::new(&content, 0.0, &[], &[]);
        let build = BuildInfo {
            game_id: "testgame".to_owned(),
            save_version: 1,
            oldest_supported: 1,
        };
        h.session.borrow_mut().enable_saves(SaveSetup {
            store: SaveStore::new(&dir.0, build.clone(), 3),
            build,
            migrations: Vec::new(),
            variables: vec![mudwright_world::Declared {
                name: "vars.world.burned".to_owned(),
                default: RunValue::Bool(false),
            }],
            mods: Vec::new(),
            entry_exists: Box::new(|_| true),
        });
        h.new_game();
        assert_eq!(
            (h.stage("intact"), h.stage("ruins")),
            (Some(AreaStage::Loaded), None)
        );
        // The variable flips; no check runs, so nothing changes, and the game saves.
        let mut vars = WorldVars::default();
        vars.0
            .insert("vars.world.burned".to_owned(), RunValue::Bool(true));
        h.session.borrow_mut().world.insert_resource(vars);
        for _ in 0..30 {
            h.frame();
        }
        assert_eq!(h.stage("ruins"), None);
        h.session
            .borrow_mut()
            .request_save(Slot::Quick, &h.runner.states)
            .unwrap();
        let mut path = None;
        for _ in 0..300 {
            h.frame();
            if h.session.borrow().pool.pending() > 0 {
                h.session.borrow_mut().pool.wait_for_results(1);
            }
            if let Some(o) = h.session.borrow_mut().take_save_outcomes().pop() {
                path = Some(o.result.unwrap());
                break;
            }
        }
        // Loading that save checks the conditions: the ruins are active now.
        let checked = h
            .session
            .borrow()
            .check(&std::fs::read(path.unwrap()).unwrap())
            .unwrap();
        h.runner.request(
            Request::to(StateId::LOADING, "load screen")
                .0
                .with_payload(crate::states::LoadTarget::Save(Rc::new(checked))),
        );
        h.frame();
        h.until(StateId::PLAY, 500);
        assert_eq!(
            (h.stage("intact"), h.stage("ruins")),
            (None, Some(AreaStage::Loaded))
        );
    }
}

mod player_entry {
    use super::*;
    use mudwright_content::{LogicRegistry, RunValue};
    use mudwright_world::{LogicFns, lend, register_entity_logic};

    const HERO: &str = "[[item]]\nid = \"lantern\"\nname = \"Lantern\"\nmesh = \"items/lantern\"\n\n[[character]]\nid = \"hero\"\nname = \"Hero\"\nbody = \"bodies/hero\"\nunique = true\ncomponents = { carrier = {} }\nitems = [{ item = \"lantern\" }]\n\n";

    // req: ENG-ENT-055
    #[test]
    fn a_new_game_spawns_the_players_entry_at_the_start() {
        let content = format!(
            "{HERO}{}",
            place(
                "home",
                0.0,
                "",
                "tex/a",
                "{ id = \"chest\", position = [3, 0, 0] }"
            )
        );
        let mut h = Harness::new(&content, 5.0, &[], &[]);
        h.new_game();
        let mut s = h.session.borrow_mut();
        let s = &mut *s;
        let streaming = s.regions().unwrap().streaming();
        assert_eq!(
            streaming.entry_of(PLAYER_ID).map(|e| e.id),
            Some("hero".to_owned())
        );
        assert_eq!(s.focus_position(), Vec3::new(5.0, 0.0, 0.0));
        let lanterns: Vec<u64> = streaming
            .carried_items(PLAYER_ID)
            .into_iter()
            .filter(|id| streaming.item_entry(*id).as_deref() == Some("lantern"))
            .collect();
        assert_eq!(lanterns.len(), 1);
        // `carries(player, lantern)` reads it.
        let mut logic = LogicRegistry::new();
        let mut fns = LogicFns::default();
        register_entity_logic(
            &mut logic,
            &mut fns,
            &["character".to_owned(), "item".to_owned()],
        );
        let index = (0..)
            .find(|i| logic.query_sig(*i).is_none_or(|q| q.name == "carries"))
            .unwrap();
        let world = &mut s.world;
        let regions = s.regions.as_mut().unwrap();
        let carries = lend(world, regions.streaming_mut(), |world| {
            let player =
                mudwright_world::entity_of(world, &mudwright_content::EntityName::Player).unwrap();
            (fns.queries[index])(
                world,
                &[
                    RunValue::Entity(player),
                    RunValue::Entry("item".to_owned(), "lantern".to_owned()),
                ],
            )
        });
        assert_eq!(carries, RunValue::Bool(true));
        // One entity from the entry.
        let streaming = s.regions().unwrap().streaming();
        let heroes = s
            .world
            .query::<&mudwright_world::Persistent>()
            .map(|p| p.0)
            .filter(|id| streaming.entry_of(*id).is_some_and(|e| e.id == "hero"))
            .count();
        assert_eq!(heroes, 1);
    }
}

mod clock {
    use super::*;

    // req: ENG-SIM-001
    #[test]
    fn the_clock_runs_in_play_and_stands_still_in_paused_and_hold() {
        let content = [
            place("home", 0.0, "", "tex/a", ""),
            place("far", 2000.0, "", "tex/b", ""),
        ]
        .concat();
        let mut h = Harness::new(&content, 0.0, &[], &[]);
        h.new_game();
        let start = h.clock();
        assert_eq!((start.day, start.hour(), start.minute()), (1, 8, 0));
        let ticks = h.runner.tick_count();
        for _ in 0..120 {
            h.frame_ticking();
        }
        let ran = h.runner.tick_count() - ticks;
        assert!(ran > 0);
        let played = h.clock();
        // The default rate: 500 clock milliseconds per tick.
        assert_eq!(played.ms - start.ms, ran * 500);
        // 600 frames in Paused.
        h.runner.request(Request::to(StateId::PAUSED, "test").0);
        h.frame_ticking();
        let paused = h.clock();
        for _ in 0..600 {
            h.frame_ticking();
        }
        assert_eq!(h.state(), StateId::PAUSED);
        assert_eq!(h.clock(), paused);
        h.runner.request(Request::resume("test").0);
        h.frame_ticking();
        // Hold: the surroundings are missing after a teleport, and the reads are slow.
        h.session
            .borrow_mut()
            .assets
            .set_read_delay(Duration::from_secs(2));
        h.session.borrow_mut().teleport(Vec3::new(2000.0, 0.0, 0.0));
        h.frame_ticking();
        h.frame_ticking();
        assert_eq!(h.state(), StateId::HOLD);
        let held = h.clock();
        for frame in 0..600 {
            h.frame_ticking();
            assert_eq!(h.state(), StateId::HOLD, "frame {frame}");
            assert_eq!(h.clock(), held, "frame {frame} in Hold");
        }
    }

    // req: ENG-WORLD-002
    #[test]
    fn a_region_crossing_leaves_the_clock_and_the_variables_unchanged() {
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
        let mut vars = mudwright_world::WorldVars::default();
        vars.0.insert(
            "quest.q.step".to_owned(),
            mudwright_content::RunValue::Int(4),
        );
        h.session.borrow_mut().world.insert_resource(vars);
        for _ in 0..30 {
            h.frame_ticking();
        }
        h.session
            .borrow_mut()
            .assets
            .set_read_delay(Duration::from_millis(20));
        let hold = h.session.borrow_mut().cross("home#gate").expect("Hold");
        h.runner.request(hold);
        h.frame_ticking();
        assert_eq!(h.state(), StateId::HOLD);
        let before = h.clock();
        let mut held = 0;
        while h.state() == StateId::HOLD && held < 1000 {
            h.frame_ticking();
            if h.session.borrow().pool.pending() > 0 {
                h.session.borrow_mut().pool.wait_for_results(1);
            }
            if h.state() == StateId::HOLD {
                held += 1;
                assert_eq!(h.clock(), before, "frame {held} in Hold");
            }
        }
        assert_eq!(h.state(), StateId::PLAY);
        assert!(held > 0, "frames passed in Hold");
        let s = h.session.borrow();
        assert_eq!(s.regions().unwrap().region(), "cave");
        // Only the frame that left Hold may have run its one tick, of 500 clock ms.
        let after = *s.world.resource::<mudwright_world::Clock>();
        assert!(after.ms - before.ms <= 500, "{before:?} -> {after:?}");
        assert_eq!(
            s.world.resource::<mudwright_world::WorldVars>().0["quest.q.step"],
            mudwright_content::RunValue::Int(4)
        );
    }
}

mod extract {
    use super::*;
    use crate::states::StateDecl;

    fn two_places() -> String {
        [
            place("home", 0.0, "", "tex/a", ""),
            place("far", 2000.0, "", "tex/b", ""),
        ]
        .concat()
    }

    /// Waits for a loading job, as `Harness::until` does between frames.
    fn wait(h: &Harness) {
        if h.session.borrow().pool.pending() > 0 {
            h.session.borrow_mut().pool.wait_for_results(1);
        }
    }

    /// Asserts that `drawn` is the Hold fade, an opaque black quad over the harness's
    /// 1280 × 720 window, with the indicator or not, beneath `screens`.
    fn assert_fade_beneath(drawn: &mudwright_ui::DrawList, screens: &mudwright_ui::DrawList) {
        use mudwright_core::math::Vec2;
        let fade = drawn.quads.first().expect("the fade is drawn");
        let window = mudwright_ui::Rect::new(Vec2::ZERO, Vec2::new(1280.0, 720.0));
        assert_eq!((fade.rect, fade.color), (window, [0, 0, 0, 255]));
        let below = drawn.quads.len() - screens.quads.len();
        assert!(
            (1..=2).contains(&below),
            "{below} quads beneath the screens"
        );
        assert_eq!(drawn.quads[below..], screens.quads[..]);
    }

    // req: ENG-LOOP-053
    #[test]
    fn a_teleport_while_paused_draws_no_world_and_resuming_enters_hold() {
        let mut h = Harness::new(&two_places(), 0.0, &[], &[]);
        // Main menu has no world: only its screens are drawn.
        assert_eq!(h.view(), FrameView::Screens { fade: false });
        h.new_game();
        h.session
            .borrow_mut()
            .assets
            .set_read_delay(Duration::from_millis(100));
        // The pause screen opens and pauses.
        use mudwright_screens::{MenuSetup, PAUSE_MENU_SCREEN, register_menu_screens};
        register_menu_screens(&mut h.runner.screens, &[], MenuSetup::default());
        h.runner.screens.open(PAUSE_MENU_SCREEN);
        h.frame();
        h.frame();
        assert_eq!(h.state(), StateId::PAUSED);
        assert_eq!(h.view(), FrameView::World);
        let pause_screen = h.runner.ui.draw_list().clone();
        assert!(!pause_screen.quads.is_empty());
        assert_eq!(h.drawn, pause_screen, "no fade beneath the pause screen");
        // A UI command teleports the player 2 km into an unloaded area: the pause screen is
        // drawn over the Hold fade, and the state stays Paused.
        h.session.borrow_mut().teleport(Vec3::new(2000.0, 0.0, 0.0));
        for _ in 0..3 {
            h.frame();
            assert_eq!(h.state(), StateId::PAUSED);
            assert_eq!(h.view(), FrameView::Screens { fade: true });
            assert!(h.runner.screens.is_open(PAUSE_MENU_SCREEN));
            assert_fade_beneath(&h.drawn, h.runner.ui.draw_list());
        }
        h.runner.screens.close(PAUSE_MENU_SCREEN);
        h.frame();
        h.frame();
        assert_eq!(h.state(), StateId::HOLD, "resuming enters Hold");
        assert_eq!(h.view(), FrameView::Screens { fade: true });
        assert_fade_beneath(&h.drawn, h.runner.ui.draw_list());
        h.until(StateId::PLAY, 1000);
        h.frame();
        assert_eq!(h.view(), FrameView::World);
        assert_eq!(h.check.counted(), 0);
        assert_eq!(h.check.checked(), h.views.len() as u64);
    }

    // req: ENG-ARCH-030
    #[test]
    fn twenty_teleports_in_the_first_of_4_ticks_draw_no_unloaded_area() {
        let xs = [0.0, 1000.0, 2000.0, 3000.0];
        let content: String = xs
            .iter()
            .enumerate()
            .map(|(i, &x)| place(&format!("p{i}"), x, "", ["tex/a", "tex/b"][i % 2], ""))
            .collect();
        let mut h = Harness::with_read_delay(&content, 0.0, &[], &[], Duration::from_millis(5));
        h.new_game();
        h.frame_time = TICK * 4;
        for n in 1..=20 {
            assert_eq!(h.frame().ticks, 4, "a frame of this time runs 4 ticks");
            let to = Vec3::new(xs[n % xs.len()], 0.0, 0.0);
            let mut first = true;
            let report = h.frame_with(&mut |s, _| {
                if std::mem::take(&mut first) {
                    s.teleport(to);
                }
            });
            assert_eq!(
                report.ticks, 1,
                "teleport {n}: no further tick in the frame"
            );
            assert_eq!(h.state(), StateId::HOLD, "teleport {n}");
            assert_eq!(h.view(), FrameView::Screens { fade: true }, "teleport {n}");
            // The frame draws the fade, with nothing of the world.
            assert_fade_beneath(&h.drawn, h.runner.ui.draw_list());
            h.until(StateId::PLAY, 2000);
            h.frame();
            assert_eq!(h.view(), FrameView::World, "teleport {n}");
        }
        assert_eq!(h.check.counted(), 0);
    }

    // req: ENG-LOOP-046
    #[test]
    fn a_cutscene_tick_requesting_a_state_then_teleporting_enters_hold_first() {
        let mut h =
            Harness::with_read_delay(&two_places(), 0.0, &[], &[], Duration::from_millis(30));
        let mut register = |name: &str| {
            let mut d = StateDecl::new(name, true);
            d.world_required = true;
            h.runner.states.register(d)
        };
        let cutscene = register("cutscene");
        let next = register("next_scene");
        h.runner.states.allow("play", "cutscene");
        h.runner.states.allow("cutscene", "next_scene");
        h.new_game();
        h.runner.request(Request::to(cutscene, "test").0);
        h.frame();
        assert_eq!(h.state(), cutscene);
        assert_eq!(h.view(), FrameView::World);
        let mut ticked = false;
        let report = h.frame_with(&mut |s, cx| {
            if !std::mem::replace(&mut ticked, true) {
                cx.requests.push(Request::to(next, "cutscene").0);
                s.teleport(Vec3::new(2000.0, 0.0, 0.0));
            }
        });
        assert_eq!(report.ticks, 1);
        assert_eq!(h.state(), StateId::HOLD, "in the frame of the teleport");
        assert_eq!(h.view(), FrameView::Screens { fade: true });
        h.until(next, 1000);
        h.frame();
        assert_eq!(h.view(), FrameView::World);
        assert_eq!(h.check.counted(), 0);
    }

    // req: ENG-PLAT-007
    #[test]
    fn a_hidden_window_draws_nothing_while_the_clock_and_a_save_go_on() {
        use mudwright_world::{BuildInfo, SaveStore, Slot};
        let dir = Dir::new();
        let mut h = Harness::new(&two_places(), 0.0, &[], &[]);
        let build = BuildInfo {
            game_id: "testgame".to_owned(),
            save_version: 1,
            oldest_supported: 1,
        };
        h.session.borrow_mut().enable_saves(SaveSetup {
            store: SaveStore::new(&dir.0, build.clone(), 3),
            build,
            migrations: Vec::new(),
            variables: Vec::new(),
            mods: Vec::new(),
            entry_exists: Box::new(|_| true),
        });
        h.new_game();
        h.frame_ticking();
        h.session
            .borrow_mut()
            .request_save(Slot::Quick, &h.runner.states)
            .unwrap();
        // Minimized for 60 s at the hidden frame cap: frames of 50 ms.
        h.hidden = true;
        h.frame_time = Duration::from_millis(50);
        let start = h.clock();
        let drawn = h.views.len();
        let mut outcomes = Vec::new();
        for _ in 0..1200 {
            h.frame_ticking();
            outcomes.extend(h.session.borrow_mut().take_save_outcomes());
        }
        assert!(h.views[drawn..].iter().all(|v| *v == FrameView::Hidden));
        assert_eq!(h.check.checked(), drawn as u64, "no frame submitted");
        // The default clock runs 30 clock seconds per real second.
        let clock_ms = h.clock().ms - start.ms;
        let seconds = clock_ms as f64 / 1000.0 / 30.0;
        assert!((seconds - 60.0).abs() <= 0.5, "{seconds} s");
        for _ in 0..500 {
            if !h.session.borrow().saves_pending() {
                break;
            }
            h.frame_ticking();
            wait(&h);
            outcomes.extend(h.session.borrow_mut().take_save_outcomes());
        }
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].result.is_ok(), "{:?}", outcomes[0].result);
    }
}

mod audio;
mod bundle;
mod cooking;
#[cfg(feature = "devtools")]
mod devtools;
mod ui_commands;
