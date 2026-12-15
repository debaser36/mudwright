//! Play tests (ENG-EDIT, Play tests; ENG-LOOP, Edit; ENG-LOOP, Save point), with content in a
//! directory of source files and a floor whose top is at height 0.

use mudwright_world::dialogue::Dialogues;
use mudwright_world::{BuildInfo, Clock, MS_PER_MINUTE, SaveStore, Slot, WorldState, pickup};

use super::*;
use crate::session::PlayStart;
use crate::states::{LoadTarget, StateDecl};

/// A yard with two markers, a routine NPC, a crate, and a sword, and 150 m off a hut.
const PLACES: &str = r#"[[place]]
id = "yard"
region = "vale"
load_distance = 50
entities = [{ id = "post", position = [10.0, 0.0, 0.0] }, { id = "bed", position = [20.0, 0.0, 5.0] }, { id = "w", position = [4.0, 0.0, 0.0], defines = "watch", roles = { post = "yard#post", bed = "yard#bed" } }, { id = "crate", position = [2.0, 0.0, 0.0] }, { id = "blade", position = [2.0, 0.0, 2.0], defines = "sword" }]

[[place]]
id = "hut"
region = "vale"
load_distance = 50
entities = [{ id = "bench", position = [150.0, 0.0, 0.0] }]
"#;

/// The NPC stands at its post by day and at its bed from 20:00.
const DAY: &str = r#"[[activity]]
id = "stand"
loop = "idle"

[[character]]
id = "watch"
name = "Watch"
body = "bodies/dummy"

[[character.plans]]
id = "normal"
periods = [{ at = "08:00", role = "post", activity = "stand" }, { at = "20:00", role = "bed", activity = "stand" }]

[[item]]
id = "sword"
name = "Sword"
mesh = "items/sword"
"#;

const CARRYING_HERO: &str = "[[character]]\nid = \"hero\"\nname = \"Hero\"\nbody = \"bodies/dummy\"\ncomponents = { carrier = {} }\n";

const TALK: &str = r#"dialogue talk
topic ask for watch
  menu "Any work?"                       #line:p2x8rm
  speaker: None today.                   #line:k3f9qa
"#;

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

const BED: Vec3 = Vec3::new(20.0, 0.0, 5.0);
const HUT: Vec3 = Vec3::new(150.0, 0.0, 0.0);
const ABOVE: Vec3 = Vec3::new(0.0, 20.0, 0.0);
/// The new-game start of the placement test.
const START: Vec3 = Vec3::new(-6.0, 0.0, 3.0);

fn files() -> [(&'static str, &'static str); 3] {
    [
        ("region.toml", REGION),
        ("places.toml", PLACES),
        ("day.toml", DAY),
    ]
}

fn live() -> Live {
    let mut live = Live::boot(&[files().as_slice(), &[("hero.toml", CARRYING_HERO)]].concat());
    live.open_editor();
    live
}

impl Live {
    /// Enters Edit from the main menu, with the camera 20 m above the yard.
    fn open_editor(&mut self) {
        self.runner.request(Request::to(StateId::EDIT, "test").0);
        self.until(StateId::EDIT);
        self.session.borrow_mut().set_editor_camera(ABOVE);
        self.frames(10);
    }

    /// Starts a play test and frames through its first tick.
    fn play(&mut self, from: PlayStart) {
        self.session.borrow_mut().start_play_test(from).unwrap();
        self.until(StateId::PLAY);
        self.first_tick();
    }

    /// Frames until the next tick has run.
    fn first_tick(&mut self) {
        let before = self.session.borrow().ticks();
        for _ in 0..10 {
            self.frame();
            if self.session.borrow().ticks() > before {
                return;
            }
        }
        panic!("no tick ran");
    }

    /// Stops the play test and frames until the restored world is loaded.
    fn stop(&mut self) {
        self.stop_with(None);
    }

    /// The same, with a gate on the hut's reads that opens once Edit is entered.
    fn stop_with(&mut self, gate: Option<HutGate>) {
        self.runner.request(Request::to(StateId::EDIT, "stop").0);
        self.until(StateId::EDIT);
        if let Some(gate) = gate {
            gate.open(self);
        }
        self.frames(10);
    }

    fn player_position(&self) -> Vec3 {
        let s = self.session.borrow();
        s.world
            .get::<Transform>(s.player().unwrap())
            .unwrap()
            .translation
    }

    fn capture(&self) -> WorldState {
        self.session.borrow().snapshot().unwrap()
    }

    fn running_snapshot(&self) -> WorldState {
        self.session
            .borrow()
            .play_test_snapshot()
            .unwrap()
            .0
            .clone()
    }
}

fn camera(facing: Quat) -> PlayStart {
    PlayStart::Camera { facing }
}

// req: ENG-EDIT-014
#[test]
fn a_play_test_starts_at_the_editor_clock_with_npcs_at_their_derived_positions() {
    let mut live = live();
    let npc = placed_id("yard", "w");
    live.session.borrow_mut().set_editor_clock(1, 22 * 60);
    live.frames(5);
    assert_eq!(live.position(npc), Some(Vec3::new(4.0, 0.0, 0.0)), "placed");
    live.play(camera(Quat::IDENTITY));
    let clock = *live.session.borrow().world.resource::<Clock>();
    assert_eq!((clock.day, clock.ms / MS_PER_MINUTE), (1, 22 * 60));
    let at = live.position(npc).unwrap();
    assert!(at.distance(BED) < 0.01, "derived: {at:?}");
    // Leaving play puts it back where its place entry has it.
    live.stop();
    assert_eq!(live.position(npc), Some(Vec3::new(4.0, 0.0, 0.0)));
}

// req: ENG-EDIT-015, ENG-EDIT-016
#[test]
fn a_play_test_places_the_player_below_the_camera_or_at_the_start_and_leaving_returns_it() {
    let mut live = live();
    live.session.borrow_mut().source.start.1 = START;
    let placed = Vec3::new(5.0, 0.0, 1.0);
    {
        let mut s = live.session.borrow_mut();
        let player = s.player().unwrap();
        s.world
            .teleport(player, Transform::from_translation(placed));
        s.set_editor_camera(Vec3::new(3.0, 20.0, -2.0));
    }
    live.frames(5);
    let facing = Quat::from_rotation_y(1.0);
    live.play(camera(facing));
    let at = live.player_position();
    assert!(at.distance(Vec3::new(3.0, 0.0, -2.0)) < 0.1, "{at:?}");
    {
        let s = live.session.borrow();
        let rotation = s
            .world
            .get::<Transform>(s.player().unwrap())
            .unwrap()
            .rotation;
        assert!(rotation.angle_between(facing) < 0.01);
    }
    live.stop();
    assert_eq!(live.player_position(), placed);
    assert_eq!(
        live.session.borrow().editor_camera(),
        Some(Vec3::new(3.0, 20.0, -2.0))
    );

    live.play(PlayStart::NewGameStart);
    let at = live.player_position();
    assert!(at.distance(START) < 0.1, "{at:?}");
    live.stop();
    assert_eq!(live.player_position(), placed);
}

// req: ENG-EDIT-030
#[test]
fn a_play_test_waits_for_the_area_below_the_camera_and_cancelling_leaves_edit_as_it_was() {
    let mut live = live();
    live.session
        .borrow_mut()
        .set_editor_camera(HUT + Vec3::new(0.0, 20.0, 0.0));
    live.session
        .borrow_mut()
        .start_play_test(camera(Quat::IDENTITY))
        .unwrap();
    let mut waited = 0;
    while live.runner.states.current() == StateId::EDIT {
        let loaded = live
            .session
            .borrow()
            .regions()
            .and_then(|r| r.streaming().stage("hut"))
            == Some(AreaStage::Loaded);
        if !loaded {
            assert!(live.session.borrow().play_test_waiting());
            waited += 1;
        }
        live.frame();
        assert!(waited < 200, "the play test never started");
    }
    assert!(waited > 0, "the hut was loaded at once");
    live.first_tick();
    let at = live.player_position();
    assert!(at.distance(HUT) < 0.1, "{at:?}");

    // Cancelling while it waits.
    let mut live = self::live();
    live.session
        .borrow_mut()
        .set_editor_camera(HUT + Vec3::new(0.0, 20.0, 0.0));
    live.frames(10);
    live.session.borrow_mut().set_editor_camera(ABOVE);
    live.frames(10);
    let before = live.capture();
    let player = live.player_position();
    live.session
        .borrow_mut()
        .start_play_test(PlayStart::NewGameStart)
        .unwrap();
    live.session
        .borrow_mut()
        .set_editor_camera(HUT + Vec3::new(0.0, 20.0, 0.0));
    live.session.borrow_mut().cancel_play_test();
    assert!(!live.session.borrow().play_test_waiting());
    live.frames(20);
    assert_eq!(live.runner.states.current(), StateId::EDIT);
    assert_eq!(live.runner.tick_count(), 0);
    assert_eq!(live.player_position(), player);
    assert_eq!(live.capture(), before);
}

#[test]
fn a_play_test_with_no_ground_below_the_camera_does_not_start_and_says_why() {
    let mut live = live();
    live.session
        .borrow_mut()
        .set_editor_camera(Vec3::new(0.0, 20.0, 1500.0));
    live.session
        .borrow_mut()
        .start_play_test(camera(Quat::IDENTITY))
        .unwrap();
    live.frames(20);
    assert_eq!(live.runner.states.current(), StateId::EDIT);
    let s = live.session.borrow();
    assert!(!s.play_test_waiting());
    assert!(s.editor_message().unwrap().contains("no ground"));
}

// req: ENG-LOOP-014
#[test]
fn the_snapshot_holds_the_last_ui_update_and_nothing_play_entered_with() {
    let mut live = live();
    const SPAWNED: u64 = 0x7777;
    let s = live.session.clone();
    live.runner.states.on_enter(
        StateId::PLAY,
        Box::new(move |_| {
            let mut s = s.borrow_mut();
            let s = &mut *s;
            let regions = s.regions.as_mut().unwrap();
            regions.streaming_mut().spawn_at(
                &mut s.world,
                SPAWNED,
                Transform::from_translation(Vec3::new(1.0, 0.0, 1.0)),
            );
        }),
    );
    let ticks = live.session.borrow().ticks();
    live.session
        .borrow_mut()
        .start_play_test(camera(Quat::IDENTITY))
        .unwrap();
    // The frame that requests Play.
    live.frame();
    assert_eq!(live.runner.states.current(), StateId::EDIT);
    // Its UI update moves the crate.
    let crate_id = placed_id("yard", "crate");
    let moved = Vec3::new(3.0, 0.0, 3.0);
    {
        let mut s = live.session.borrow_mut();
        let drag = s.begin_move(crate_id).unwrap();
        s.preview_move(&drag, moved);
    }
    let expected = live.capture();
    live.frame();
    assert_eq!(live.runner.states.current(), StateId::PLAY);
    let s = live.session.borrow();
    let (snapshot, snapshot_ticks) = s.play_test_snapshot().unwrap();
    assert_eq!(*snapshot, expected, "the crate at its moved position");
    assert_eq!(snapshot_ticks, ticks);
    assert!(!snapshot.entities().any(|r| r.id == SPAWNED));
    assert!(matches!(
        s.regions().unwrap().streaming().resolve(SPAWNED),
        Resolved::Live(_)
    ));
}

/// Enables saves into `dir`.
fn enable_saves(live: &Live, dir: &Dir) {
    let build = BuildInfo {
        game_id: "testgame".to_owned(),
        save_version: 1,
        oldest_supported: 1,
    };
    live.session.borrow_mut().enable_saves(SaveSetup {
        store: SaveStore::new(&dir.0, build.clone(), 3),
        build,
        migrations: Vec::new(),
        variables: Vec::new(),
        mods: Vec::new(),
        entry_exists: Box::new(|_| true),
    });
}

impl Live {
    /// Moves the crate in the play test's world.
    fn move_crate(&mut self) {
        let mut s = self.session.borrow_mut();
        let e = live_entity(&s, placed_id("yard", "crate")).unwrap();
        s.world
            .teleport(e, Transform::from_translation(Vec3::new(8.0, 0.0, -3.0)));
    }

    /// Teleports the player into the hut, whose place entry can't be read until the
    /// returned gate opens, and frames until Hold.
    #[must_use]
    fn enter_hold(&mut self) -> HutGate {
        let gate = HutGate::close(self);
        self.session.borrow_mut().teleport(HUT);
        for _ in 0..10 {
            if self.runner.states.current() == StateId::HOLD {
                return gate;
            }
            self.frame();
        }
        panic!("no Hold");
    }
}

/// Whether the hut's reads are held back, and the condition a held read waits on.
type Gate = Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>;

/// Holds back reads of the hut's place entry while it is closed, as a slow disk would.
struct GatedPlaces {
    inner: mudwright_world::Places,
    closed: Gate,
}

impl mudwright_world::PlaceReader for GatedPlaces {
    fn read(&self, id: &str) -> Result<mudwright_content::Checked, String> {
        if id == "hut" {
            let (lock, opened) = &*self.closed;
            let mut closed = lock.lock().unwrap();
            while *closed {
                closed = opened.wait(closed).unwrap();
            }
        }
        self.inner.read(id)
    }
}

/// The closed gate of the hut's reads; frames don't wait for loading jobs until it opens.
struct HutGate(Gate);

impl HutGate {
    fn close(live: &mut Live) -> Self {
        let closed: Gate = Arc::new((std::sync::Mutex::new(true), std::sync::Condvar::new()));
        let mut s = live.session.borrow_mut();
        let inner = s.source.places.clone();
        s.source.places = Arc::new(GatedPlaces {
            inner,
            closed: closed.clone(),
        });
        live.wait = false;
        Self(closed)
    }

    fn open(self, live: &mut Live) {
        live.wait = true;
    }
}

impl Drop for HutGate {
    fn drop(&mut self) {
        let (lock, opened) = &*self.0;
        *lock.lock().unwrap() = false;
        opened.notify_all();
    }
}

impl Live {
    /// Saves to a quicksave during the play test and returns its file.
    fn quicksave(&mut self) -> std::path::PathBuf {
        let states = &self.runner.states;
        self.session
            .borrow_mut()
            .request_save(Slot::Quick, states)
            .unwrap();
        for _ in 0..500 {
            self.frame();
            let outcomes = self.session.borrow_mut().take_save_outcomes();
            if let Some(o) = outcomes.into_iter().next() {
                return o.result.unwrap();
            }
        }
        panic!("the save was never written");
    }
}

// req: ENG-LOOP-040
#[test]
fn stopping_a_play_test_from_each_state_restores_the_snapshot() {
    let mut live = live();
    let saves = Dir::new();
    enable_saves(&live, &saves);
    let cutscene = {
        let states = &mut live.runner.states;
        let mut d = StateDecl::new("cutscene", true);
        d.world_required = true;
        let id = states.register(d);
        states.allow("play", "cutscene");
        id
    };
    // Loading waits while this is set, so the test can stop it there.
    let blocked = Rc::new(std::cell::Cell::new(false));
    let b = blocked.clone();
    live.session.borrow_mut().add_gate(ReadyGate {
        name: "test".to_owned(),
        check: Box::new(move |_| !b.get()),
    });
    for case in ["play", "paused", "hold", "loading", "cutscene"] {
        let mut gate = None;
        live.play(camera(Quat::IDENTITY));
        let snapshot = live.running_snapshot();
        live.move_crate();
        live.frame();
        match case {
            "paused" => {
                live.runner.request(Request::to(StateId::PAUSED, "test").0);
                live.until(StateId::PAUSED);
            }
            "hold" => gate = Some(live.enter_hold()),
            "loading" => {
                let path = live.quicksave();
                let checked = live
                    .session
                    .borrow()
                    .check(&std::fs::read(path).unwrap())
                    .unwrap();
                blocked.set(true);
                live.runner.request(
                    Request::to(StateId::LOADING, "load")
                        .0
                        .with_payload(LoadTarget::Save(Rc::new(checked))),
                );
                live.until(StateId::LOADING);
                live.frame();
            }
            "cutscene" => {
                live.runner.request(Request::to(cutscene, "test").0);
                live.until(cutscene);
            }
            _ => {}
        }
        let states = &live.runner.states;
        assert_eq!(states.name(states.current()), case, "stopped from");
        live.stop_with(gate);
        blocked.set(false);
        assert!(!live.runner.states.play_test(), "{case}");
        assert_eq!(live.capture(), snapshot, "stopped from {case}");
        assert_eq!(
            live.position(placed_id("yard", "crate")),
            Some(Vec3::new(2.0, 0.0, 0.0)),
            "{case}"
        );
    }
}

// req: ENG-LOOP-042
#[test]
fn during_a_play_test_the_main_menu_and_a_load_failure_enter_edit() {
    let mut live = live();
    live.play(camera(Quat::IDENTITY));
    live.runner.request(Request::to(StateId::PAUSED, "test").0);
    live.until(StateId::PAUSED);
    live.runner
        .request(Request::to(StateId::MAIN_MENU, "quit to the main menu").0);
    live.until(StateId::EDIT);
    live.frames(10);
    assert_eq!(live.session.borrow().editor_message(), None);
    assert!(live.session.borrow().editor_camera().is_some());

    live.play(camera(Quat::IDENTITY));
    let gate = live.enter_hold();
    live.runner.request(Session::load_failure(
        "the hut's package is corrupt".to_owned(),
    ));
    live.until(StateId::EDIT);
    gate.open(&mut live);
    live.frames(10);
    assert_eq!(
        live.session.borrow().editor_message(),
        Some("the hut's package is corrupt")
    );
    assert!(live.session.borrow().editor_camera().is_some());
}

// req: ENG-ARCH-007
#[test]
fn leaving_play_restores_the_world_from_before_it() {
    let mut live = live();
    let before = live.capture();
    live.play(camera(Quat::IDENTITY));
    let (npc, blade) = (placed_id("yard", "w"), placed_id("yard", "blade"));
    {
        let mut s = live.session.borrow_mut();
        let s = &mut *s;
        let player = s.player().unwrap();
        s.world.teleport(
            player,
            Transform::from_translation(Vec3::new(9.0, 0.0, 9.0)),
        );
        let regions = s.regions.as_mut().unwrap();
        regions.streaming_mut().destroy(&mut s.world, npc);
    }
    live.session
        .borrow_mut()
        .with_world(|w| pickup(w, blade, 1))
        .unwrap();
    live.frames(5);
    assert_ne!(live.capture(), before);
    live.stop();
    assert_eq!(live.capture(), before);
}

// req: ENG-ARCH-019
#[test]
fn a_dialogue_edited_during_play_stays_edited_after_it_and_in_the_next() {
    let mut live = Live::boot(
        &[
            files().as_slice(),
            &[("hero.toml", CARRYING_HERO), ("talk.dlg", TALK)],
        ]
        .concat(),
    );
    live.open_editor();
    live.play(camera(Quat::IDENTITY));
    live.edit("talk.dlg", "Any work?", "Any news?");
    let menu = |s: &Session| {
        s.world
            .resource::<Dialogues>()
            .0
            .topic("talk", "ask")
            .map(|t| t.menu.0.clone())
    };
    live.within_budget("the edited topic", |s| {
        menu(s).as_deref() == Some("Any news?")
    });
    live.stop();
    assert_eq!(menu(&live.session.borrow()).as_deref(), Some("Any news?"));
    live.play(camera(Quat::IDENTITY));
    assert_eq!(menu(&live.session.borrow()).as_deref(), Some("Any news?"));
}

// req: ENG-DATA-016
#[test]
fn stopping_a_play_test_ends_a_quest_at_a_step_removed_during_it() {
    use mudwright_world::quest::{QuestState, QuestStates};
    let mut live = Live::boot(
        &[
            files().as_slice(),
            &[("hero.toml", CARRYING_HERO), ("quest.toml", QUEST)],
        ]
        .concat(),
    );
    live.open_editor();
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
    live.play(camera(Quat::IDENTITY));
    live.edit("quest.toml", "id = \"ask_around\"", "id = \"search\"");
    live.within_budget("the reload ending the quest", |s| {
        s.world.resource::<QuestStates>().quests.is_empty()
    });
    let reported = live.session.borrow().reports.len();
    live.stop();
    let s = live.session.borrow();
    assert!(s.world.resource::<QuestStates>().quests.is_empty());
    let new = &s.reports[reported..];
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(new[0].contains("ask_around"), "{new:?}");
    drop(s);
    live.frames(10);
    assert_eq!(live.runner.states.current(), StateId::EDIT);
}
