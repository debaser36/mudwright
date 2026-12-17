//! Hot reload from the files to the running world: what a hand edit, or a commit of the
//! editor, saves reaches the session through the development build's content reloader.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use mudwright_core::math::Quat;
use mudwright_core::serial_struct;
use mudwright_ecs::{Phase, ScheduleBuilder};
use mudwright_physics::{BodyDesc, BodyKind, Layer, Layers, Owner, Pose, Shape};
use mudwright_world::animation::{Animation, Animator, Clip, ClipEvent, ClipSet, CueClip};
use mudwright_world::combat::{Attacking, start_attack};
use mudwright_world::quest::{QuestState, QuestStates};
use mudwright_world::{
    Carrier, ClockSettings, CombatSettings, ComponentTypes, EntityKinds, HitEvent, HitTarget,
    Resolved, StraightRoutes, derived_id, placed_id, with_streaming,
};

use super::*;
use crate::content::DevContent;
use crate::session::WorldContent;

#[cfg(feature = "editor")]
mod commits;
#[cfg(feature = "editor")]
mod edit_world;
#[cfg(feature = "editor")]
mod play_test;

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Edge { pub sharp: i32 }
}

/// What a frame records of the hits sent.
#[derive(Default)]
struct Hits(Vec<u64>);

fn clip(name: &str, length: f32) -> Arc<Clip> {
    Arc::new(Clip {
        name: format!("anims.glb#{name}").into(),
        length,
        tracks: Vec::new(),
    })
}

/// `idle`, and `bash`: 0.5 s, its window from 6.5 to 17.5 ticks in.
fn clips() -> ClipSet {
    let tick = TICK.as_secs_f32();
    let events = [("hit_start", 6.5), ("hit_end", 17.5)].map(|(name, at)| ClipEvent {
        name: name.into(),
        time: at * tick,
    });
    ClipSet::new("fighter", "humanoid.glb")
        .with("idle", CueClip::looping(clip("idle", 1.0)))
        .with(
            "bash",
            CueClip {
                events: events.to_vec(),
                ..CueClip::once(clip("bash", 0.5))
            },
        )
}

/// A game whose content lives in a directory of source files, running in a session.
struct Live {
    root: Dir,
    /// Holds the package of the assets the content names.
    _packages: Dir,
    content: DevContent,
    content_pool: WorkerPool<()>,
    world_content: WorldContent,
    session: Rc<RefCell<Session>>,
    runner: Runner,
    schedule: mudwright_ecs::Schedule,
    /// Simulated time, which the reloader's batches close by.
    now: Instant,
    /// What every reload returned.
    warnings: Vec<String>,
    /// Whether each frame waits for the session's loading jobs; a test whose job waits on a
    /// gate turns it off.
    wait: bool,
}

impl Live {
    /// Boots from `files`, and starts a new game at the origin of the region `vale`.
    fn new(files: &[(&str, &str)]) -> Self {
        let mut live = Self::boot(files);
        live.new_game();
        live.frames(10);
        live
    }

    /// Boots from `files`, to the main menu.
    fn boot(files: &[(&str, &str)]) -> Self {
        let root = Dir::new();
        for (name, text) in files {
            std::fs::write(root.0.join(name), text).unwrap();
        }
        Self::open(root)
    }

    /// Boots from the files a directory holds, to the main menu.
    fn open(root: Dir) -> Self {
        let mut world = World::new();
        register_components(&mut world);
        world.register_serial::<Edge>("edge");
        let mut systems = ScheduleBuilder::new();
        mudwright_world::register_clock(&mut world, &mut systems, ClockSettings::default());
        mudwright_world::register_simulation(&mut world, &mut systems, Default::default());
        let mut physics = mudwright_physics::PhysicsWorld::new(Layers::new(), TICK.as_secs_f32());
        // A floor with its top at height 0, under every place of the test content.
        physics
            .add_body(BodyDesc::new(
                BodyKind::Static,
                Pose::at(Vec3::new(0.0, -0.5, 0.0)),
                Shape::Box {
                    half_extents: Vec3::new(1000.0, 0.5, 1000.0),
                },
                Layer::WORLD,
                Owner::Terrain,
            ))
            .unwrap();
        mudwright_world::register_physics(&mut world, &mut systems, physics);
        mudwright_world::animation::register_animation(&mut world, &mut systems);
        mudwright_world::register_combat(&mut world, &mut systems, CombatSettings::default());
        mudwright_world::quest::register_quests(&mut world, &mut systems);
        mudwright_world::dialogue::register_conversations(
            &mut world,
            &mut systems,
            mudwright_world::dialogue::DialogueSettings {
                leave_text: Some("Leave".to_owned()),
                ..Default::default()
            },
        );
        mudwright_world::install_effects(&mut world, &mut systems);
        world.insert_resource(mudwright_world::WorldVars::default());
        world.insert_resource(Hits::default());
        systems.add(Phase::PostTick, "record_hits", |world, cx| {
            let hit: Vec<u64> = cx
                .read_events::<HitEvent>(world)
                .iter()
                .filter_map(|h| match h.target {
                    HitTarget::Entity(id) => Some(id),
                    _ => None,
                })
                .collect();
            world.resource_mut::<Hits>().0.extend(hit);
        });
        world.end_startup();
        let schedule = systems.build(&mut world);
        world.resource_mut::<Animation>().insert_clip_set(clips());

        let mut entity_kinds = EntityKinds::new(ComponentTypes::of(&world));
        entity_kinds.set_player("hero");
        let mut kinds = KindRegistry::with_engine_kinds();
        register_world_kinds(&mut kinds, Arc::new(NoBounds));
        entity_kinds.register(&mut kinds);
        let (content, errors) =
            DevContent::boot(&root.0, Arc::new(kinds), Arc::new(LogicRegistry::new()));
        assert!(errors.is_empty(), "{errors:?}");
        let world_content = WorldContent {
            entity_kinds,
            bounds: Arc::new(NoBounds),
            clock: ClockSettings::default(),
            routes: Arc::new(StraightRoutes),
        };
        let source =
            world_content.source(content.store().unwrap(), ("vale".to_owned(), Vec3::ZERO));
        let packages = Dir::new();
        let assets = assets(&packages.0.join("base.pak"));
        let session = Rc::new(RefCell::new(Session::new(
            world,
            assets,
            WorkerPool::with_logical_cores(2),
            source,
        )));
        let mut states = States::new();
        install(&mut states, &session);
        let mut runner = Runner::new(states, ActionRegistry::new(), TickSettings::default());
        runner.request(Request::to(StateId::MAIN_MENU, "boot").0);
        let mut live = Self {
            root,
            _packages: packages,
            content,
            content_pool: WorkerPool::new(),
            world_content,
            session,
            runner,
            schedule,
            now: Instant::now(),
            warnings: Vec::new(),
            wait: true,
        };
        live.frame();
        live
    }

    /// One frame of the development build: the reloader's scan and batch, then step 2's
    /// content and asset results, the tick, and the states' work.
    fn frame(&mut self) {
        self.now += TICK;
        self.content.poll(self.now, &mut self.content_pool);
        if self.content_pool.pending() > 0 {
            self.content_pool.wait_for_results(1);
        }
        self.content_pool.apply_results(&mut (), || true);
        if let Some(report) = self.content.take_applied() {
            assert!(report.errors.is_empty(), "{:?}", report.errors);
            let store = self.content.store().unwrap();
            let mut s = self.session.borrow_mut();
            self.warnings
                .extend(s.reload(&self.world_content, store, &report));
        }
        {
            let mut s = self.session.borrow_mut();
            let pending = s.pool.pending();
            if pending > 0 && self.wait {
                s.pool.wait_for_results(pending);
            }
        }
        let state = self.runner.states.current();
        let failure = self.session.borrow_mut().step2(state);
        assert_eq!(failure, None);
        let schedule = &mut self.schedule;
        let mut tick = |s: &mut Session, _: &mut TickCx<'_>| {
            s.with_world(|world| {
                for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
                    schedule.run_phase(world, phase);
                }
            });
        };
        let mut steps = Steps {
            session: &self.session,
            failure: None,
            tick: &mut tick,
            navigate: None,
        };
        self.runner.frame(TICK, &mut steps);
        let mut s = self.session.borrow_mut();
        s.save_point(&self.runner.states, self.runner.frozen());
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
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame();
        }
    }

    /// Writes a file of the content root, as a text editor would.
    fn save(&self, name: &str, text: &str) {
        std::fs::write(self.root.0.join(name), text).unwrap();
    }

    fn text(&self, name: &str) -> String {
        std::fs::read_to_string(self.root.0.join(name)).unwrap()
    }

    /// Saves `name` with `from` replaced by `to`, which it must hold.
    fn edit(&self, name: &str, from: &str, to: &str) {
        let old = self.text(name);
        assert!(old.contains(from), "{name} holds {from:?}");
        self.save(name, &old.replace(from, to));
    }

    /// Requests a new game and runs frames until Play.
    fn new_game(&mut self) {
        self.runner.request(
            Request::to(StateId::LOADING, "test")
                .0
                .with_payload(crate::states::LoadTarget::NewGame),
        );
        self.until(StateId::PLAY);
    }

    fn until(&mut self, state: StateId) {
        for _ in 0..500 {
            if self.runner.states.current() == state {
                return;
            }
            self.frame();
        }
        panic!("not in {state:?}");
    }

    /// Frames until `done`, within ENG-GOAL-008's 2 s of now, in the frames' time and the
    /// time they take.
    fn within_budget(&mut self, what: &str, mut done: impl FnMut(&mut Session) -> bool) {
        let (saved, start) = (self.now, Instant::now());
        loop {
            self.frame();
            if done(&mut self.session.borrow_mut()) {
                break;
            }
            let elapsed = (self.now - saved).max(start.elapsed());
            assert!(elapsed < Duration::from_secs(2), "{what}: {elapsed:?}");
        }
        let elapsed = (self.now - saved).max(start.elapsed());
        assert!(elapsed < Duration::from_secs(2), "{what}: {elapsed:?}");
    }

    fn position(&self, id: u64) -> Option<Vec3> {
        position(&self.session.borrow(), id)
    }
}

fn live_entity(s: &Session, id: u64) -> Option<mudwright_ecs::Entity> {
    match s.regions()?.streaming().resolve(id) {
        Resolved::Live(e) => Some(e),
        _ => None,
    }
}

fn position(s: &Session, id: u64) -> Option<Vec3> {
    let e = live_entity(s, id)?;
    s.world.get::<Transform>(e).map(|t| t.translation)
}

fn sharp(s: &Session, id: u64) -> Option<i32> {
    match s.regions()?.streaming().resolve(id) {
        Resolved::Live(e) => s.world.get::<Edge>(e).map(|x| x.sharp),
        Resolved::NotLoaded => {
            let v = s.regions()?.streaming().stored_component(id, "edge")?;
            match v.field("sharp") {
                Some(mudwright_core::serial::Value::I32(n)) => Some(*n),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The assets the test content names, each as a placeholder asset in a package.
fn assets(package: &std::path::Path) -> Assets {
    let list: Vec<CookedAsset> = ["bodies/dummy", "items/sword", "items/gold", "items/bread"]
        .iter()
        .map(|name| CookedAsset {
            id: AssetId::of(name),
            name: (*name).to_owned(),
            kind: KindId::of("texture"),
            parts: vec![name.as_bytes().to_vec()],
            dependencies: Vec::new(),
            sub_assets: Vec::new(),
            file_level: true,
        })
        .collect();
    write_package(package, &list).unwrap();
    let mut stack = PackageStack::new();
    stack.push(Package::open(package).unwrap());
    Assets::new(Arc::new(asset_kinds()), Arc::new(stack))
}

const REGION: &str = "[[region]]\nid = \"vale\"\n";

/// A yard at the origin, with a chest of gold.
const YARD: &str = r#"# The yard.
[[place]]
id = "yard"
region = "vale"
load_distance = 50
entities = [{ id = "crate", position = [2.0, 0.0, 0.0] }]  # the crate
"#;

const HERO: &str = "[[character]]\nid = \"hero\"\nname = \"Hero\"\nbody = \"bodies/dummy\"\n";

fn yard() -> Live {
    Live::new(&[
        ("region.toml", REGION),
        ("yard.toml", YARD),
        ("hero.toml", HERO),
    ])
}

const KIT: &str = r#"[[item]]
id = "sword"
name = "Sword"
mesh = "items/sword"
components = { edge = { sharp = 5 } }

[[item]]
id = "gold"
name = "Gold"
mesh = "items/gold"
stack_limit = 100

[[item]]
id = "bread"
name = "Bread"
mesh = "items/bread"

[[character]]
id = "guard"
name = "Guard"
body = "bodies/dummy"
components = { carrier = {} }
items = [{ item = "gold", count = 12 }]
"#;

/// A yard with a sword and a guard, and, far off, a chest holding a sword.
const PLACES: &str = r#"[[place]]
id = "yard"
region = "vale"
load_distance = 50
entities = [{ id = "blade", position = [2.0, 0.0, 2.0], defines = "sword" }, { id = "g", position = [4.0, 0.0, 0.0], defines = "guard" }]

[[place]]
id = "far"
region = "vale"
load_distance = 50
entities = [{ id = "chest", position = [600.0, 0.0, 0.0], components = { carrier = {} }, items = [{ item = "sword" }] }]
"#;

// req: ENG-ENT-036
#[test]
fn a_saved_definition_reaches_live_carried_and_stored_entities_within_2_s() {
    let mut live = Live::new(&[
        ("region.toml", REGION),
        ("places.toml", PLACES),
        ("kit.toml", KIT),
        ("hero.toml", HERO),
    ]);
    let (blade, guard) = (placed_id("yard", "blade"), placed_id("yard", "g"));
    let stored = derived_id("far#chest/sword");
    let carried = {
        let mut s = live.session.borrow_mut();
        let player = s.player().unwrap();
        s.world.insert(player, Carrier {});
        // The player carries a sword of their own.
        s.with_world(|world| {
            with_streaming(world, |world, streaming| {
                let mut next = streaming.counter();
                let mut ids = || {
                    next += 1;
                    next - 1
                };
                let given = streaming.give(world, &mut ids, PLAYER_ID, "sword", 1);
                streaming.set_counter(next);
                given.unwrap()[0]
            })
        })
        .unwrap()
    };
    // The chest's area loads, its sword gets state of its own, and the area unloads.
    live.session
        .borrow_mut()
        .teleport(Vec3::new(600.0, 0.0, 2.0));
    live.frames(30);
    {
        let s = live.session.borrow_mut();
        let e = live_entity(&s, stored).unwrap();
        s.world.get_mut::<Edge>(e).unwrap().sharp = 5;
    }
    live.session.borrow_mut().teleport(Vec3::ZERO);
    live.frames(30);
    assert_eq!(
        live.session
            .borrow()
            .regions()
            .unwrap()
            .streaming()
            .resolve(stored),
        Resolved::NotLoaded
    );
    assert_eq!(sharp(&live.session.borrow(), blade), Some(5));

    live.edit("kit.toml", "sharp = 5", "sharp = 7");
    live.within_budget("the changed component", |s| {
        [blade, carried, stored]
            .iter()
            .all(|&id| sharp(s, id) == Some(7))
    });

    let gold = derived_id("yard#g/gold");
    let bread = derived_id("yard#g/bread");
    let count = |s: &Session, id| {
        let e = live_entity(s, id)?;
        s.world.get::<mudwright_world::Stack>(e).map(|st| st.count)
    };
    // A row added, and a row's count changed.
    live.edit(
        "kit.toml",
        "items = [{ item = \"gold\", count = 12 }]",
        "items = [{ item = \"gold\", count = 20 }, { item = \"bread\" }]",
    );
    live.within_budget("the added row and the changed count", |s| {
        let holder = live_entity(s, guard);
        let held = live_entity(s, bread).and_then(|e| s.world.parent(e));
        holder.is_some() && held == holder && count(s, gold) == Some(20)
    });
    live.edit("kit.toml", ", { item = \"bread\" }", "");
    live.within_budget("the removed row", |s| live_entity(s, bread).is_none());
    assert!(live.warnings.is_empty(), "{:?}", live.warnings);
}

const ROUTINE: &str = r#"[[activity]]
id = "stand"
loop = "idle"

[[character]]
id = "watch"
name = "Watch"
body = "bodies/dummy"

[[character.plans]]
id = "normal"
periods = [{ at = "00:00", role = "post", activity = "stand" }]
"#;

/// A yard at the origin and a hut far off, each with a routine NPC and a marker for each of
/// the two roles.
const POSTS: &str = r#"[[place]]
id = "yard"
region = "vale"
load_distance = 50
entities = [{ id = "post", position = [10.0, 0.0, 0.0] }, { id = "gate", position = [10.0, 0.0, 8.0] }, { id = "w", position = [10.0, 0.0, 0.0], defines = "watch", roles = { post = "yard#post", desk = "yard#gate" } }]

[[place]]
id = "hut"
region = "vale"
load_distance = 50
entities = [{ id = "bench", position = [600.0, 0.0, 0.0] }, { id = "seat", position = [600.0, 0.0, 6.0] }, { id = "h", position = [600.0, 0.0, 1.0], defines = "watch", roles = { post = "hut#bench", desk = "hut#seat" } }]
"#;

const GATE: Vec3 = Vec3::new(10.0, 0.0, 8.0);

fn watch() -> Live {
    Live::new(&[
        ("region.toml", REGION),
        ("places.toml", POSTS),
        ("watch.toml", ROUTINE),
        ("hero.toml", HERO),
    ])
}

// req: ENG-SIM-034
#[test]
fn a_saved_period_sends_a_live_npc_to_the_new_marker_within_2_s() {
    let mut live = watch();
    let (w, h) = (placed_id("yard", "w"), placed_id("hut", "h"));
    let from = live.position(w).unwrap();
    assert!(from.distance(GATE) > 7.0, "at its post: {from:?}");
    assert_eq!(live.position(h), None, "the hut is unloaded");
    // The current period now names the other role.
    live.edit("watch.toml", "role = \"post\"", "role = \"desk\"");
    live.within_budget("setting off", |s| {
        position(s, w).is_some_and(|p| p.distance(GATE) < from.distance(GATE) - 0.2)
    });
    live.frames(600);
    let p = live.position(w).unwrap();
    assert!(p.distance(GATE) < 0.5, "{p:?}");
    // The unloaded one is at its new marker when its area next spawns.
    live.session
        .borrow_mut()
        .teleport(Vec3::new(600.0, 0.0, -5.0));
    live.frames(30);
    let p = live.position(h).unwrap();
    assert!(p.distance(Vec3::new(600.0, 0.0, 6.0)) < 0.5, "{p:?}");
}

// req: ENG-SIM-034
#[test]
fn a_saved_role_binding_lists_an_unloaded_npc_in_a_loaded_area_and_it_arrives() {
    let mut live = watch();
    let h = placed_id("hut", "h");
    assert_eq!(live.position(h), None, "the hut is unloaded");
    let listed = |s: &Session| {
        s.regions().unwrap().streaming().table().areas["yard"]
            .visitors
            .contains(&h)
    };
    assert!(!listed(&live.session.borrow()));
    // Its role moves to the gate, in the loaded yard.
    live.edit(
        "places.toml",
        "post = \"hut#bench\"",
        "post = \"yard#gate\"",
    );
    live.within_budget("the unloaded NPC arriving", |s| {
        listed(s) && position(s, h).is_some()
    });
    live.frames(600);
    let p = live.position(h).unwrap();
    assert!(p.distance(GATE) < 1.0, "{p:?}");
}

const DUMMIES: &str = r#"[[attack]]
id = "sweep"
cue = "bash"
hit_mode = "volume"
volume = { shape = "box", size = [1.0, 1.8, 2.0], offset = [0.0, 0.9, -1.0] }

[[character]]
id = "dummy"
name = "Dummy"
body = "bodies/dummy"

[[place]]
id = "yard"
region = "vale"
load_distance = 50
entities = [{ id = "near", position = [0.0, 0.0, -1.5], defines = "dummy" }, { id = "far", position = [0.0, 0.0, -2.8], defines = "dummy" }]
"#;

// req: ENG-CMB-035
#[test]
fn a_saved_attack_volume_hits_a_target_just_outside_the_old_one_within_2_s() {
    let mut live = Live::new(&[
        ("region.toml", REGION),
        ("yard.toml", DUMMIES),
        ("hero.toml", HERO),
    ]);
    let (near, far) = (placed_id("yard", "near"), placed_id("yard", "far"));
    let player = {
        let mut s = live.session.borrow_mut();
        let player = s.player().unwrap();
        s.world.insert(player, Animator::new("fighter"));
        // The player faces -Z, toward the dummies.
        s.world
            .teleport(player, Transform::from_translation(Vec3::ZERO));
        s.world.get_mut::<Transform>(player).unwrap().rotation = Quat::IDENTITY;
        player
    };
    live.frames(30);
    live.session
        .borrow_mut()
        .with_world(|w| start_attack(w, player, "sweep", None))
        .unwrap();
    // Into the window, which lasts 11 ticks.
    for _ in 0..30 {
        if live
            .session
            .borrow()
            .world
            .resource::<Hits>()
            .0
            .contains(&near)
        {
            break;
        }
        live.frame();
    }
    assert_eq!(live.session.borrow().world.resource::<Hits>().0, vec![near]);
    live.edit(
        "yard.toml",
        "size = [1.0, 1.8, 2.0], offset = [0.0, 0.9, -1.0]",
        "size = [1.0, 1.8, 4.0], offset = [0.0, 0.9, -2.0]",
    );
    live.within_budget("the enlarged volume hitting", |s| {
        s.world.resource::<Hits>().0.contains(&far)
    });
    assert!(live.session.borrow().world.has::<Attacking>(player));
    live.frames(60);
    assert_eq!(
        live.session.borrow().world.resource::<Hits>().0,
        vec![near, far],
        "neither is hit again"
    );
}

const SHED: &str = r#"[[place]]
id = "shed"
region = "vale"
load_distance = 50
entities = [{ id = "box", position = [4.0, 0.0, 0.0] }]
"#;

#[test]
fn a_place_entry_saved_or_deleted_spawns_or_despawns_its_area() {
    let mut live = yard();
    let chest = placed_id("shed", "box");
    live.save("shed.toml", SHED);
    live.within_budget("the new area's entity", |s| position(s, chest).is_some());
    assert!(live.warnings.is_empty(), "{:?}", live.warnings);
    std::fs::remove_file(live.root.0.join("shed.toml")).unwrap();
    live.within_budget("the removed area's entity", |s| {
        position(s, chest).is_none()
    });
    live.frames(5);
    assert_eq!(live.warnings.len(), 1, "{:?}", live.warnings);
    assert!(live.warnings[0].contains("removed from `shed`"));
    let s = live.session.borrow();
    let streaming = s.regions().unwrap().streaming();
    assert!(!streaming.table().areas.contains_key("shed"));
    assert_eq!(streaming.stage("shed"), None);
}

// What a reload changes with no world loaded, the next new game reads.
#[test]
fn content_saved_at_the_main_menu_is_what_the_next_new_game_loads() {
    let mut live = yard();
    for state in [StateId::PAUSED, StateId::MAIN_MENU] {
        live.runner.request(Request::to(state, "test").0);
        live.until(state);
    }
    live.edit("yard.toml", "[2.0, 0.0, 0.0]", "[7.5, 0.0, 0.0]");
    live.frames(30);
    live.new_game();
    let crate_id = placed_id("yard", "crate");
    assert_eq!(live.position(crate_id), Some(Vec3::new(7.5, 0.0, 0.0)));
}

const QUEST: &str = r#"[[quest]]
id = "errand"
title = "The errand"

[[quest.steps]]
id = "ask_around"
next = [{ when = "false", to = "done" }]

[[quest.steps]]
id = "done"
end = true
"#;

#[test]
fn a_saved_quest_ends_the_running_state_of_a_removed_step_with_a_warning() {
    let mut live = Live::new(&[
        ("region.toml", REGION),
        ("yard.toml", YARD),
        ("hero.toml", HERO),
        ("quest.toml", QUEST),
    ]);
    live.session
        .borrow_mut()
        .world
        .resource_mut::<QuestStates>()
        .quests
        .push(QuestState {
            quest: "errand".to_owned(),
            step: "ask_around".to_owned(),
            finished: false,
        });
    live.edit("quest.toml", "id = \"ask_around\"", "id = \"search\"");
    live.within_budget("the quest's state ending", |s| {
        s.world.resource::<QuestStates>().quests.is_empty()
    });
    assert_eq!(live.warnings.len(), 1, "{:?}", live.warnings);
    assert!(
        live.warnings[0].contains("ask_around"),
        "{:?}",
        live.warnings
    );
    assert_eq!(live.session.borrow().reports, live.warnings);
}

/// [`QUEST`] with its step transition on a named condition.
const NAMED: &str = "[[condition]]\nid = \"answered\"\nwhen = \"false\"\n";

// A quest's step transition takes the named condition it uses, and its edit, from the world.
#[test]
fn a_saved_named_condition_changes_the_quest_that_uses_it_within_2_s() {
    let quest = QUEST.replace("\"false\"", "\"answered\"");
    let mut live = Live::new(&[
        ("region.toml", REGION),
        ("yard.toml", YARD),
        ("hero.toml", HERO),
        ("quest.toml", &quest),
        ("condition.toml", NAMED),
    ]);
    {
        let world = &mut live.session.borrow_mut().world;
        world.insert_resource(mudwright_world::effects::SharedLogic::default());
        mudwright_world::quest::set_quests(
            world,
            Arc::new(mudwright_world::quest::QuestTable::of(
                live.content.store().unwrap().entries(),
            )),
        );
        mudwright_world::quest::set_step(world, "errand", "ask_around");
    }
    live.frames(10);
    let finished = |s: &Session| s.world.resource::<QuestStates>().quests[0].finished;
    assert!(!finished(&live.session.borrow()));
    live.edit("condition.toml", "\"false\"", "\"true\"");
    live.within_budget("the quest taking its step transition", |s| finished(s));
    assert!(live.warnings.is_empty(), "{:?}", live.warnings);
}
