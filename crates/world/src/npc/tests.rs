use std::rc::Rc;

use mudwright_content::{LogicRegistry, RunValue};
use mudwright_core::math::Vec3;
use mudwright_core::serial::EntryRef;
use mudwright_ecs::{Phase, Schedule, ScheduleBuilder, Teleported, Transform};

use super::*;
use crate::access::lend;
use crate::clock::{register_clock, register_clock_logic, set_clock_rate_hook};
use crate::combat::Combat;
use crate::effects::{Effect, WorldVars, apply_ui, install_effects};
use crate::ids::placed_id;
use crate::sim::tests::{GUARD, ROLES, region};
use crate::state::{capture, decode_body, encode_body, install, schema_of};
use crate::testkit::*;

fn candidates(distances: &[(u64, f32)], full: &BTreeSet<u64>) -> Vec<Candidate> {
    distances
        .iter()
        .map(|(id, d)| Candidate {
            id: *id,
            distance: *d,
            engaged: false,
            full: full.contains(id),
        })
        .collect()
}

// req: ENG-SIM-013
#[test]
fn a_fully_simulated_npc_keeps_its_place_against_a_rival_within_the_margin() {
    let settings = SimSettings::default();
    // 49 NPCs well inside, and two around 50th place.
    let base: Vec<(u64, f32)> = (1..=49).map(|i| (i, i as f32 * 0.5)).collect();
    let mut full = BTreeSet::new();
    let mut changes = 0;
    // 60 s at 4 selection runs per second; the two oscillate ±1 m at 1 Hz, out of phase.
    for run in 0..240 {
        let phase = (run as f32 / 4.0 * std::f32::consts::TAU).sin();
        let mut all = base.clone();
        all.push((50, 30.0 + phase));
        all.push((51, 30.0 - phase));
        let chosen = select(&candidates(&all, &full), &settings);
        assert_eq!(chosen.len(), 50);
        if run > 0 && chosen != full {
            changes += 1;
        }
        full = chosen;
    }
    assert_eq!(changes, 0, "no NPC changes level");
}

// req: ENG-SIM-014
#[test]
fn an_exact_tie_goes_to_the_lower_persistent_id() {
    for run in 0..10u64 {
        let mut all: Vec<(u64, f32)> = (1..=49).map(|i| (i + 100, i as f32 * 0.5)).collect();
        // Two at equal distance for 50th place, listed in either order.
        let pair = [(7 + run, 30.0), (3 + run, 30.0)];
        if run % 2 == 0 {
            all.extend(pair);
        } else {
            all.extend(pair.iter().rev());
        }
        let chosen = select(&candidates(&all, &BTreeSet::new()), &SimSettings::default());
        assert!(
            chosen.contains(&(3 + run)) && !chosen.contains(&(7 + run)),
            "run {run}"
        );
    }
}

// req: ENG-SIM-016
#[test]
fn with_room_an_npc_leaves_only_past_the_radius_plus_the_margin() {
    let settings = SimSettings::default();
    let mut full = BTreeSet::from([1]);
    for run in 0..240 {
        let d = 40.0 + (run as f32 / 4.0 * std::f32::consts::TAU).sin();
        full = select(&candidates(&[(1, d)], &full), &settings);
        assert!(full.contains(&1), "run {run} at {d} m");
    }
    full = select(&candidates(&[(1, 46.0)], &full), &settings);
    assert!(full.is_empty(), "6 m past the radius");
}

// req: ENG-SIM-049
#[test]
fn engaged_npcs_beyond_the_budget_are_chosen_nearest_first() {
    let engaged: Vec<Candidate> = (1..=52u64)
        .map(|i| Candidate {
            id: i,
            // Farther than the radius: engagement counts wherever they are.
            distance: 100.0 + (53 - i) as f32,
            engaged: true,
            full: false,
        })
        .collect();
    let chosen = select(&engaged, &SimSettings::default());
    let nearest: BTreeSet<u64> = (3..=52).collect();
    assert_eq!(chosen, nearest);
    assert_eq!(select_engaged(&engaged, &SimSettings::default()), nearest);
}

// req: ENG-SIM-050
#[test]
fn the_margin_band_yields_to_the_radius_and_admits_no_one() {
    let settings = SimSettings::default();
    // The budget is full: 49 inside, and one fully simulated NPC 3 m past the radius.
    let mut all: Vec<(u64, f32)> = (1..=49).map(|i| (i, i as f32 * 0.5)).collect();
    all.push((50, 43.0));
    let mut full: BTreeSet<u64> = (1..=50).collect();
    assert_eq!(
        select(&candidates(&all, &full), &settings),
        full,
        "it keeps its place"
    );
    // An unselected NPC inside the radius takes its place at the next selection.
    all.push((51, 39.0));
    full = select(&candidates(&all, &full), &settings);
    assert!(full.contains(&51) && !full.contains(&50));
    // An NPC approaching from outside gets no place until it is inside the radius.
    for (d, expect) in [(44.0, false), (41.0, false), (39.5, true)] {
        let chosen = select(&candidates(&[(9, d)], &BTreeSet::new()), &settings);
        assert_eq!(chosen.contains(&9), expect, "at {d} m");
    }
}

/// The positions the test query `x_below` read.
#[derive(Default)]
pub(crate) struct Probes(pub(crate) Vec<Vec3>);

pub(crate) struct Sim {
    pub(crate) f: Fixture,
    schedule: Schedule,
    logic: LogicRegistry,
    fns: Rc<LogicFns>,
}

impl Sim {
    pub(crate) fn new(content: &str) -> Self {
        Self::with(content, |_, _| {})
    }

    /// A simulation with the time skip, and with more systems that a test adds.
    pub(crate) fn with(
        content: &str,
        systems: impl FnOnce(&mut mudwright_ecs::World, &mut ScheduleBuilder),
    ) -> Self {
        Self::with_assets(content, systems, None)
    }

    /// As [`Self::with`]; with `extra`, over render's asset kinds and scene, as
    /// [`Fixture::rendered_with`].
    pub(crate) fn with_assets(
        content: &str,
        systems: impl FnOnce(&mut mudwright_ecs::World, &mut ScheduleBuilder),
        extra: Option<Vec<mudwright_assets::CookedAsset>>,
    ) -> Self {
        let rendered = extra.is_some();
        Self::packaged(content, systems, extra.unwrap_or_default(), rendered)
    }

    /// As [`Self::with`], with `extra` in the fixture's package; with `rendered`, over
    /// render's asset kinds and scene.
    pub(crate) fn packaged(
        content: &str,
        systems: impl FnOnce(&mut mudwright_ecs::World, &mut ScheduleBuilder),
        extra: Vec<mudwright_assets::CookedAsset>,
        rendered: bool,
    ) -> Self {
        let mut logic = LogicRegistry::new();
        let mut fns = LogicFns::default();
        register_clock_logic(&mut logic, &mut fns);
        register_npc_logic(&mut logic, &mut fns);
        crate::timeskip::register_time_skip_logic(&mut logic, &mut fns);
        crate::quest::register_quest_logic(&mut logic, &mut fns);
        crate::dialogue::register_dialogue_logic(&mut logic, &mut fns);
        crate::combat::register_combat_logic(&mut logic, &mut fns);
        // The entity logic, which includes the access logic's queries.
        crate::entity_logic::register_entity_logic(
            &mut logic,
            &mut fns,
            &["character".to_owned(), "item".to_owned()],
        );
        // A test query: whether an entity's x is below a bound; it logs what it read.
        logic.query(
            "x_below",
            vec![
                mudwright_content::Type::Entity,
                mudwright_content::Type::Int,
            ],
            mudwright_content::Type::Bool,
        );
        fns.queries.push(Rc::new(|world, args| {
            let at = args
                .first()
                .and_then(id_of)
                .and_then(|id| crate::access::read_as::<Transform>(world, id, "transform"))
                .map(|t| t.translation);
            if let (Some(at), Some(mut log)) = (at, world.try_resource_mut::<Probes>()) {
                log.0.push(at);
            }
            let bound = match args.get(1) {
                Some(RunValue::Int(n)) => *n as f32,
                _ => 0.0,
            };
            RunValue::Bool(at.is_some_and(|p| p.x < bound))
        }));
        let fns = Rc::new(fns);
        let shared = SharedLogic(fns.clone());
        let mut b = ScheduleBuilder::new();
        let mut f = Fixture::packaged(
            content,
            |w| {
                register_clock(w, &mut b, ClockSettings::default());
                register_simulation(w, &mut b, SimSettings::default());
                crate::timeskip::register_time_skip(w, &mut b);
                crate::quest::register_quests(w, &mut b);
                crate::dialogue::register_conversations(
                    w,
                    &mut b,
                    crate::dialogue::DialogueSettings {
                        leave_text: Some("Goodbye.".to_owned()),
                        ..Default::default()
                    },
                );
                install_effects(w, &mut b);
                w.insert_resource(shared);
                w.insert_resource(WorldVars::default());
                w.insert_resource(Probes::default());
                systems(w, &mut b);
            },
            &logic,
            extra,
            rendered,
        );
        let schedule = b.build(&mut f.world);
        crate::quest::set_quests(
            &f.world,
            std::sync::Arc::new(crate::quest::QuestTable::of(f.all.values())),
        );
        crate::dialogue::set_dialogues(
            &f.world,
            std::sync::Arc::new(crate::dialogue::DialogueTable::of(f.all.values())),
        );
        Self {
            f,
            schedule,
            logic,
            fns,
        }
    }

    pub(crate) fn tick(&mut self) {
        let schedule = &mut self.schedule;
        lend(&mut self.f.world, &mut self.f.streaming, |world| {
            for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
                schedule.run_phase(world, phase);
            }
        });
    }

    /// One frame's render-extract phase of `seconds`, with the streaming state lent.
    pub(crate) fn frame(&mut self, seconds: f32) {
        if let Some(mut scene) = self.f.world.try_resource_mut::<mudwright_render::Scene>() {
            scene.frame_seconds = seconds;
        }
        let schedule = &mut self.schedule;
        lend(&mut self.f.world, &mut self.f.streaming, |world| {
            schedule.run_phase(world, Phase::RenderExtract);
        });
    }

    pub(crate) fn ticks(&mut self, n: usize) {
        for _ in 0..n {
            self.tick();
        }
    }

    /// The time each budget row's systems took since the last call, which resets them.
    pub(crate) fn take_row_times(
        &mut self,
    ) -> Vec<(mudwright_core::BudgetRow, std::time::Duration)> {
        self.schedule.take_row_times().collect()
    }

    pub(crate) fn set_time(&mut self, hours: u64, minutes: u64) {
        let mut c = self.f.world.resource_mut::<Clock>();
        c.ms = (hours * 60 + minutes) * crate::clock::MS_PER_MINUTE;
        c.carry = 0;
    }

    pub(crate) fn player(&mut self, at: Vec3) -> Entity {
        self.f
            .streaming
            .spawn_player(&mut self.f.world, 1, Transform::from_translation(at))
    }

    pub(crate) fn live(&self, id: u64) -> Entity {
        match self.f.streaming.resolve(id) {
            Resolved::Live(e) => e,
            other => panic!("{id:#x}: {other:?}"),
        }
    }

    pub(crate) fn at(&self, id: u64) -> Vec3 {
        self.f
            .world
            .get::<Transform>(self.live(id))
            .unwrap()
            .translation
    }

    fn index(&self, effect: bool, name: &str) -> usize {
        (0..)
            .find(|i| {
                if effect {
                    self.logic.effect_sig(*i).is_none_or(|e| e.name == name)
                } else {
                    self.logic.query_sig(*i).is_none_or(|q| q.name == name)
                }
            })
            .unwrap()
    }

    pub(crate) fn effect(&mut self, name: &str, args: Vec<RunValue>) {
        let index = self.index(true, name);
        let fns = self.fns.clone();
        lend(&mut self.f.world, &mut self.f.streaming, |world| {
            apply_ui(
                world,
                Effect::new("t", "t", move |cx| (fns.effects[index])(&args, cx)),
            );
        });
    }

    /// Applies edited content as hot reload does: its definitions, then the rebuilt
    /// routine table, routes, and visitor lists.
    pub(crate) fn reload(&mut self, content: &str) {
        let (definitions, table) = crate::testkit::rebuilt(&self.f.world, content, &self.logic);
        let warnings = self
            .f
            .streaming
            .reload_definitions(&mut self.f.world, definitions);
        assert!(warnings.is_empty(), "{warnings:?}");
        self.f.streaming.reload_routines(&mut self.f.world, &table);
    }

    /// The logic functions content calls.
    pub(crate) fn fns(&self) -> Rc<LogicFns> {
        self.fns.clone()
    }

    /// The index of an effect type.
    pub(crate) fn effect_index(&self, name: &str) -> usize {
        self.index(true, name)
    }

    /// The registry content compiles against.
    pub(crate) fn logic_registry(&self) -> &LogicRegistry {
        &self.logic
    }

    /// The time the systems of a budget row took since this was last asked.
    pub(crate) fn row_time(&mut self, row: mudwright_core::BudgetRow) -> std::time::Duration {
        self.schedule
            .take_row_times()
            .filter(|(r, _)| *r == row)
            .map(|(_, t)| t)
            .sum()
    }

    /// Applies edited content's quests as hot reload does, returning the warnings.
    pub(crate) fn reload_quests(&mut self, content: &str) -> Vec<String> {
        let entries = crate::testkit::checked(&self.f.world, content, &self.logic);
        crate::quest::reload_quests(
            &self.f.world,
            std::sync::Arc::new(crate::quest::QuestTable::of(&entries)),
        )
    }

    pub(crate) fn query(&mut self, name: &str, args: Vec<RunValue>) -> RunValue {
        let index = self.index(false, name);
        let fns = self.fns.clone();
        lend(&mut self.f.world, &mut self.f.streaming, |world| {
            (fns.queries[index])(world, &args)
        })
    }

    /// Spawns `n` NPCs with no routine, each at the distance its index gives.
    fn crowd(&mut self, n: u64, distance: impl Fn(u64) -> f32) -> Vec<(u64, Entity)> {
        (0..n)
            .map(|i| {
                let id = 100 + i;
                let (_, e) = self
                    .f
                    .streaming
                    .spawn_defined(
                        &mut self.f.world,
                        &mut || id,
                        &EntryRef {
                            kind: "character".to_owned(),
                            id: "guard".to_owned(),
                        },
                        Transform::from_translation(Vec3::new(distance(i), 0.0, 0.0)),
                    )
                    .unwrap();
                (id, e)
            })
            .collect()
    }

    fn full(&self) -> BTreeSet<u64> {
        self.f
            .world
            .query::<(&Persistent, &FullySimulated)>()
            .map(|(p, _)| p.0)
            .collect()
    }
}

/// Moves a test NPC to a distance along x from the player at z = 500.
fn put(s: &mut Sim, e: Entity, x: f32) {
    s.f.world.get_mut::<Transform>(e).unwrap().translation = Vec3::new(x, 0.0, 500.0);
}

// req: ENG-SIM-013, ENG-SIM-016
#[test]
fn the_selection_system_holds_levels_against_oscillation_over_60_s() {
    use std::f32::consts::TAU;
    let mut s = Sim::new(&region(GUARD, ROLES, ""));
    s.player(Vec3::new(0.0, 0.0, 500.0));
    // 49 NPCs well inside the radius, and two around 50th place, oscillating ±1 m at 1 Hz
    // out of phase, every tick for 60 s.
    let at = |i: u64| if i < 49 { (i + 1) as f32 * 0.5 } else { 30.0 };
    let crowd = s.crowd(51, at);
    for (i, (_, e)) in crowd.iter().enumerate() {
        put(&mut s, *e, at(i as u64));
    }
    s.tick();
    let first = s.full();
    assert_eq!(first.len(), 50);
    for tick in 1..=3600 {
        let phase = (tick as f32 / 60.0 * TAU).sin();
        put(&mut s, crowd[49].1, 30.0 + phase);
        put(&mut s, crowd[50].1, 30.0 - phase);
        s.tick();
        assert_eq!(s.full(), first, "tick {tick}");
    }
    // With room in the budget, one NPC oscillating ±1 m around the radius stays fully
    // simulated, and drops to reduced 6 m past it.
    let mut s = Sim::new(&region(GUARD, ROLES, ""));
    s.player(Vec3::new(0.0, 0.0, 500.0));
    let (id, e) = s.crowd(1, |_| 39.0)[0];
    put(&mut s, e, 39.0);
    s.tick();
    assert!(s.full().contains(&id));
    for tick in 1..=3600 {
        put(&mut s, e, 40.0 + (tick as f32 / 60.0 * TAU).sin());
        s.tick();
        assert!(s.full().contains(&id), "tick {tick}");
    }
    put(&mut s, e, 46.0);
    s.ticks(15);
    assert!(!s.full().contains(&id), "6 m past the radius");
}

// req: ENG-SIM-015
#[test]
fn an_engaged_npc_is_fully_simulated_by_the_next_tick() {
    let mut s = Sim::new(&region(GUARD, ROLES, ""));
    s.player(Vec3::new(0.0, 0.0, 500.0));
    // 51 NPCs in the radius around the player: 50 get places.
    let crowd = s.crowd(51, |i| i as f32 * 0.5);
    for (_, e) in &crowd {
        let mut t = s.f.world.get_mut::<Transform>(*e).unwrap();
        t.translation.z = 500.0;
    }
    s.tick();
    assert_eq!(s.full().len(), 50);
    let (reduced, e) = crowd[50];
    assert!(!s.full().contains(&reduced));
    // Engaged in the tick right after a periodic run: full in the next tick.
    engage(&mut s.f.world, e, "conversation");
    s.tick();
    assert!(s.full().contains(&reduced));
    assert_eq!(s.full().len(), 50, "exactly 50 remain");
    // The farthest NPC that isn't engaged gave its place.
    assert!(!s.full().contains(&crowd[49].0));
    // One engager never ends another's engagement.
    engage(&mut s.f.world, e, "combat");
    disengage(&mut s.f.world, e, "conversation");
    assert!(s.f.world.has::<Engaged>(e));
    disengage(&mut s.f.world, e, "combat");
    assert!(!s.f.world.has::<Engaged>(e));
}

// req: ENG-SIM-051, ENG-SIM-053
#[test]
fn inert_npcs_take_no_place_and_a_suspended_one_stays_eligible() {
    let mut s = Sim::new(&region(GUARD, ROLES, ""));
    s.player(Vec3::new(0.0, 0.0, 500.0));
    // 10 at the player's feet, and 50 others in the radius.
    let crowd = s.crowd(60, |i| if i < 10 { 0.1 } else { i as f32 * 0.5 });
    for (_, e) in &crowd {
        let mut t = s.f.world.get_mut::<Transform>(*e).unwrap();
        t.translation.z = 500.0;
    }
    for (id, _) in &crowd[..10] {
        s.effect("set_inert", vec![RunValue::Entity(*id)]);
    }
    // One of the others is suspended: it keeps its place.
    s.effect("suspend_routine", vec![RunValue::Entity(crowd[20].0)]);
    s.tick();
    let others: BTreeSet<u64> = crowd[10..].iter().map(|(id, _)| *id).collect();
    assert_eq!(s.full(), others);
    assert_eq!(
        s.query("is_inert", vec![RunValue::Entity(crowd[0].0)]),
        RunValue::Bool(true)
    );
    // An engaged NPC marked inert loses its engagement and its place.
    engage(&mut s.f.world, crowd[30].1, "combat");
    s.effect("set_inert", vec![RunValue::Entity(crowd[30].0)]);
    assert!(!s.f.world.has::<Engaged>(crowd[30].1));
    s.ticks(15);
    assert!(!s.full().contains(&crowd[30].0));
}

fn guard_id() -> u64 {
    placed_id("home", "g")
}

/// A simulation with the guard live in its home area, its spawn's teleported mark cleared.
fn at_home(content: &str, hours: u64, minutes: u64) -> Sim {
    let mut s = Sim::new(content);
    s.set_time(hours, minutes);
    s.f.update(0.0);
    s.f.settle();
    let e = s.live(guard_id());
    s.f.world.remove::<Teleported>(e);
    s
}

fn entity(id: u64) -> RunValue {
    RunValue::Entity(id)
}

/// Physics with its crowd avoidance, animation, and combat with its AI systems, over a floor
/// from the home to past the player's spot 300 m away.
fn physical(w: &mut mudwright_ecs::World, b: &mut ScheduleBuilder) {
    use mudwright_physics::{BodyDesc, BodyKind, Layer, Layers, Owner, PhysicsWorld, Pose, Shape};
    let mut p = PhysicsWorld::new(Layers::new(), 1.0 / 60.0);
    let floor = BodyDesc::new(
        BodyKind::Static,
        Pose::at(Vec3::new(0.0, -0.1, 150.0)),
        Shape::Box {
            half_extents: Vec3::new(200.0, 0.1, 200.0),
        },
        Layer::WORLD,
        Owner::Terrain,
    );
    p.add_body(floor).unwrap();
    crate::physics::register_physics(w, b, p);
    crate::animation::register_animation(w, b);
    crate::combat::register_combat(w, b, crate::combat::CombatSettings::default());
}

/// [`at_home`], with the systems [`physical`] registers.
fn at_home_physical(content: &str) -> Sim {
    let mut s = Sim::with(content, physical);
    s.set_time(6, 0);
    s.f.update(0.0);
    s.f.settle();
    let e = s.live(guard_id());
    s.f.world.remove::<Teleported>(e);
    s
}

// req: ENG-SIM-017, ENG-SIM-018
#[test]
fn a_reduced_npc_follows_its_route_at_its_pace() {
    let walk = |others: bool| {
        let content = if others {
            region(GUARD, ROLES, "").replace(
                "{ id = \"g\", position = [0, 0, 1]",
                "{ id = \"h\", position = [0, 0, 1], defines = \"guard\", roles = { post = \"work#post\", bed = \"bed\" } }, { id = \"g\", position = [0, 0, 1]",
            )
        } else {
            region(GUARD, ROLES, "")
        };
        // With physics, whose crowd avoidance steers fully simulated NPCs, and combat AI.
        let mut s = at_home_physical(&content);
        // The player is far away, so the guard is at reduced simulation.
        s.player(Vec3::new(0.0, 0.0, 300.0));
        let e = s.live(guard_id());
        let _ = s.f.world.resource_mut::<Combat>().take_times();
        let mut path = vec![s.at(guard_id())];
        for _ in 0..600 {
            s.tick();
            let p = s.at(guard_id());
            assert!(p.distance(*path.last().unwrap()) <= 1.0, "a step over 1 m");
            assert!(!s.f.world.has::<Teleported>(e));
            assert!(!s.f.world.has::<FullySimulated>(e));
            path.push(p);
        }
        // Updated at 4 Hz, not every tick: no AI, avoidance, or reactions run.
        let updates = s.f.world.resource::<SimState>().reduced_updates;
        let npcs = if others { 2 } else { 1 };
        assert!(updates <= npcs * (600 / 15 + 2), "{updates} updates");
        // Combat's timer ran in every tick and timed no AI system running for an NPC.
        let times = s.f.world.resource_mut::<Combat>().take_times();
        assert!(
            !times.perception.is_zero() && !times.ai.is_zero(),
            "{times:?}"
        );
        assert_eq!(times.npc_runs, 0, "{times:?}");
        let state = s.f.world.get::<RoutineState>(e).unwrap();
        assert!(!state.at_rest && state.activity.is_none());
        path
    };
    let alone = walk(false);
    // 10 s at 1.4 m/s, along the route to the post.
    let end = *alone.last().unwrap();
    assert!((end.x - 14.0).abs() < 1.0 && end.z.abs() < 0.2, "{end:?}");
    // A second reduced NPC on its route doesn't change its path.
    assert_eq!(walk(true), alone);
    // The same timer counts the AI systems running for the guard once it is fully simulated:
    // the three combat AI systems, and perception once it has a capsule.
    let mut s = at_home_physical(&region(GUARD, ROLES, ""));
    s.player(Vec3::new(0.0, 0.0, 10.0));
    s.ticks(60);
    assert!(s.f.world.has::<FullySimulated>(s.live(guard_id())));
    let _ = s.f.world.resource_mut::<Combat>().take_times();
    s.ticks(60);
    let runs = s.f.world.resource_mut::<Combat>().take_times().npc_runs;
    assert!(runs >= 3 * 60, "{runs} runs");
}

// req: ENG-SIM-011
#[test]
fn a_fully_simulated_npc_sets_off_at_its_periods_start() {
    let mut s = at_home(&region(GUARD, ROLES, ""), 5, 0);
    s.player(Vec3::new(0.0, 0.0, 10.0));
    // It walks the meter to its bed and sleeps.
    s.ticks(120);
    let e = s.live(guard_id());
    assert!(s.f.world.has::<FullySimulated>(e));
    assert_eq!(s.at(guard_id()), Vec3::ZERO);
    assert_eq!(
        s.f.world
            .get::<RoutineState>(e)
            .unwrap()
            .activity
            .as_deref(),
        Some("sleep")
    );
    // Ten clock seconds before 06:00, which are 20 ticks.
    s.set_time(5, 59);
    s.f.world.resource_mut::<Clock>().ms += 50_000;
    s.ticks(19);
    assert_eq!(s.at(guard_id()), Vec3::ZERO, "not before the period starts");
    // Within 1 s of real time it walks.
    s.ticks(60);
    let p = s.at(guard_id());
    assert!(p.x > 0.5, "{p:?}");
    assert!(s.f.world.get::<RoutineState>(e).unwrap().activity.is_none());
}

// req: ENG-SIM-020
#[test]
fn a_switch_between_full_and_reduced_doesnt_move_the_npc() {
    let mut s = at_home(&region(GUARD, ROLES, ""), 6, 0);
    let player = s.player(Vec3::new(0.0, 0.0, 30.0));
    let e = s.live(guard_id());
    let mut last = s.at(guard_id());
    let (mut switches, mut was_full) = (0, false);
    for tick in 0..1500 {
        // The player steps in and out, so the guard crosses the radius both ways.
        if tick % 60 == 0 {
            let z = if (tick / 60) % 2 == 0 { 30.0 } else { 80.0 };
            let x = s.at(guard_id()).x;
            s.f.world.get_mut::<Transform>(player).unwrap().translation = Vec3::new(x, 0.0, z);
        }
        s.tick();
        let p = s.at(guard_id());
        assert!(p.distance(last) <= 1.0, "a step of {} m", p.distance(last));
        assert!(!s.f.world.has::<Teleported>(e));
        last = p;
        let full = s.f.world.has::<FullySimulated>(e);
        if full != was_full {
            switches += 1;
            was_full = full;
        }
    }
    assert!(switches >= 20, "{switches} switches");
}

const PLANS: &str = r#"[[activity]]
id = "stand"
loop = "idle"

[[vars]]
id = "world"
vars = { festival = false, siege = false }

[[character]]
id = "guard"
name = "Guard"
body = "bodies/guard"

[[character.plans]]
id = "siege"
when = "vars.world.siege"
periods = [{ at = "00:00", role = "bed", activity = "stand" }]

[[character.plans]]
id = "festival"
when = "vars.world.festival"
periods = [{ at = "00:00", role = "desk", activity = "stand" }]

[[character.plans]]
id = "normal"
periods = [
  { at = "06:00", role = "post", activity = "stand" },
  { at = "22:00", role = "bed", activity = "stand" },
]

"#;

const PLAN_ROLES: &str = "{ post = \"work#post\", bed = \"bed\", desk = \"work#desk\" }";

fn on_plan(s: &mut Sim, plan: &str) -> bool {
    s.query(
        "on_plan",
        vec![
            entity(guard_id()),
            RunValue::SubEntry("character".to_owned(), "guard".to_owned(), plan.to_owned()),
        ],
    ) == RunValue::Bool(true)
}

fn set_var(s: &mut Sim, name: &str, value: bool) {
    s.f.world
        .resource_mut::<WorldVars>()
        .0
        .insert(format!("vars.world.{name}"), RunValue::Bool(value));
}

// req: ENG-SIM-006, ENG-SIM-010
#[test]
fn a_live_npcs_plan_is_rechecked_at_period_changes_and_refreshes_only() {
    let mut s = at_home(&region(PLANS, PLAN_ROLES, ""), 6, 0);
    s.player(Vec3::new(0.0, 0.0, 300.0));
    s.tick();
    assert!(on_plan(&mut s, "normal"));
    // A variable changed mid-period changes nothing until a refresh.
    set_var(&mut s, "festival", true);
    s.ticks(120);
    assert!(on_plan(&mut s, "normal"));
    let rechecks = |s: &Sim| s.f.world.resource::<SimState>().rechecks;
    assert_eq!(rechecks(&s), 1, "only its first update");
    s.effect("refresh_routine", vec![entity(guard_id())]);
    s.tick();
    assert!(on_plan(&mut s, "festival"));
    // The first plan whose condition holds wins.
    set_var(&mut s, "siege", true);
    s.effect("refresh_routine", vec![entity(guard_id())]);
    s.tick();
    assert!(on_plan(&mut s, "siege"));
    set_var(&mut s, "siege", false);
    set_var(&mut s, "festival", false);
    s.effect("refresh_routine", vec![entity(guard_id())]);
    s.tick();
    assert!(on_plan(&mut s, "normal"));
    // Or until the next period: 22:00 on the normal plan.
    set_var(&mut s, "festival", true);
    s.set_time(21, 59);
    s.ticks(60);
    assert!(on_plan(&mut s, "normal"));
    s.ticks(120);
    assert!(
        on_plan(&mut s, "festival"),
        "rechecked at the period change"
    );
    // Its first update, three refreshes, and the period change: at no other time.
    assert_eq!(rechecks(&s), 5);
    // An unloaded NPC shows the new plan at once.
    s.f.update(5000.0);
    s.f.settle();
    assert_eq!(s.f.streaming.resolve(guard_id()), Resolved::NotLoaded);
    set_var(&mut s, "festival", false);
    assert!(on_plan(&mut s, "normal"));
    set_var(&mut s, "siege", true);
    assert!(on_plan(&mut s, "siege"));
}

// req: ENG-SIM-029, ENG-SIM-030, ENG-SIM-032, ENG-SIM-043
#[test]
fn a_suspended_routine_moves_its_npc_no_longer_until_released() {
    let mut s = at_home(&region(GUARD, ROLES, ""), 5, 0);
    s.player(Vec3::new(0.0, 0.0, 300.0));
    s.ticks(120);
    let g = guard_id();
    let e = s.live(g);
    // Suspending twice is the same as once.
    s.effect("suspend_routine", vec![entity(g)]);
    s.effect("suspend_routine", vec![entity(g)]);
    assert_eq!(
        s.query("routine_suspended", vec![entity(g)]),
        RunValue::Bool(true)
    );
    // A full in-game day at reduced simulation: a day passes in 1,800 ticks at this rate.
    set_clock_rate_hook(&s.f.world, 2880);
    let before = s.at(g);
    logs::start();
    s.ticks(1900);
    assert_eq!(s.at(g), before, "it doesn't move");
    let warned: Vec<String> = logs::at(log::Level::Warn)
        .into_iter()
        .filter(|w| w.contains("suspended for longer"))
        .collect();
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(warned[0].contains(&format!("{g:#x}")));
    set_clock_rate_hook(&s.f.world, 30);
    // Released 30 m off its route, it walks to its marker.
    s.set_time(5, 0);
    s.f.world.get_mut::<Transform>(e).unwrap().translation = Vec3::new(0.0, 0.0, 30.0);
    s.effect("release_routine", vec![entity(g)]);
    assert_eq!(
        s.query("routine_suspended", vec![entity(g)]),
        RunValue::Bool(false)
    );
    let mut last = s.at(g);
    for _ in 0..(30 * 60) {
        s.tick();
        let p = s.at(g);
        assert!(p.distance(last) <= 1.0);
        assert!(!s.f.world.has::<Teleported>(e));
        last = p;
    }
    assert_eq!(s.at(g), Vec3::ZERO, "at its bed");
    // Releasing it again changes no world state.
    let state = capture(&s.f.world, &s.f.streaming, "vale", 0);
    s.effect("release_routine", vec![entity(g)]);
    assert_eq!(capture(&s.f.world, &s.f.streaming, "vale", 0), state);
}

// req: ENG-SIM-031, ENG-SIM-052
#[test]
fn suspension_and_inertness_survive_a_save_and_load() {
    let content = region(GUARD, ROLES, "").replace(
        "{ id = \"g\", position = [0, 0, 1]",
        "{ id = \"h\", position = [0, 0, 2], defines = \"guard\", roles = { post = \"work#post\", bed = \"bed\" } }, { id = \"g\", position = [0, 0, 1]",
    );
    let mut s = at_home(&content, 5, 0);
    let (g, h) = (guard_id(), placed_id("home", "h"));
    s.effect("suspend_routine", vec![entity(g)]);
    s.effect("set_inert", vec![entity(h)]);
    let answers = |s: &mut Sim| {
        [
            s.query("routine_suspended", vec![entity(g)]),
            s.query("routine_suspended", vec![entity(h)]),
            s.query("is_inert", vec![entity(g)]),
            s.query("is_inert", vec![entity(h)]),
        ]
    };
    let before = answers(&mut s);
    assert_eq!(before, [true, false, false, true].map(RunValue::Bool));
    let schema = schema_of(&s.f.world);
    let state = capture(&s.f.world, &s.f.streaming, "vale", 0);
    let decoded = decode_body(&encode_body(&state, &schema).unwrap(), &schema).unwrap();
    let mut loaded = Sim::new(&content);
    let table = loaded.f.tables["vale"].clone();
    assert!(
        install(
            &decoded,
            &mut loaded.f.world,
            &mut loaded.f.streaming,
            &table
        )
        .is_empty()
    );
    // Before its area loads, and after.
    assert_eq!(answers(&mut loaded), before);
    loaded.f.update(0.0);
    loaded.f.settle();
    assert_eq!(answers(&mut loaded), before);
    // An inert NPC doesn't move over a day, and `clear_inert` restores its routine.
    loaded.player(Vec3::new(0.0, 0.0, 300.0));
    set_clock_rate_hook(&loaded.f.world, 2880);
    let at = loaded.at(h);
    loaded.ticks(1900);
    assert_eq!(loaded.at(h), at);
    set_clock_rate_hook(&loaded.f.world, 30);
    loaded.set_time(5, 0);
    loaded.effect("clear_inert", vec![entity(h)]);
    loaded.ticks(240);
    assert_eq!(loaded.at(h), Vec3::ZERO, "back on its routine, in bed");
}

// req: ENG-SIM-037
#[test]
fn an_npc_in_another_region_than_its_markers_stays_with_one_warning() {
    let cave = "[[place]]\nid = \"den\"\nregion = \"cave\"\nentities = [{ id = \"nook\", position = [0, 0, 0] }]\n";
    let mut s = at_home(&region(GUARD, ROLES, cave), 6, 0);
    s.player(Vec3::new(0.0, 0.0, 300.0));
    // An effect moved it into the cave region: the region switches under the live NPC.
    let table = s.f.tables["cave"].clone();
    let active = table.areas.keys().cloned().collect();
    s.f.streaming.switch_region(table, active);
    let before = s.at(guard_id());
    logs::start();
    s.ticks(300);
    assert_eq!(s.at(guard_id()), before);
    let w: Vec<String> = logs::at(log::Level::Warn)
        .into_iter()
        .filter(|w| w.contains("away from its markers"))
        .collect();
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("`home#g`"));
}

// req: ENG-SIM-039
#[test]
fn a_spawned_npc_ignores_the_routine_of_its_entry() {
    let mut s = at_home(&region(GUARD, ROLES, ""), 6, 0);
    s.player(Vec3::new(0.0, 0.0, 300.0));
    let spawned = s.crowd(1, |_| 20.0)[0];
    logs::start();
    s.ticks(600);
    assert_eq!(
        s.f.world.get::<Transform>(spawned.1).unwrap().translation,
        Vec3::new(20.0, 0.0, 0.0),
        "it doesn't move on its own"
    );
    assert!(
        s.at(guard_id()).x > 10.0,
        "the placed one follows the routine"
    );
    assert!(logs::at(log::Level::Warn).is_empty() && logs::at(log::Level::Error).is_empty());
}

// req: ENG-SIM-019
#[test]
fn reduced_simulation_of_200_npcs_fits_its_budget() {
    let many: Vec<String> = (0..200)
        .map(|i| {
            format!(
                "{{ id = \"n{i}\", position = [0, 0, {}], defines = \"guard\", roles = {ROLES} }}",
                1 + i % 10
            )
        })
        .collect();
    let content = region(GUARD, ROLES, "").replace(
        "{ id = \"g\", position = [0, 0, 1]",
        &format!("{}, {{ id = \"g\", position = [0, 0, 1]", many.join(", ")),
    );
    let mut s = at_home(&content, 6, 0);
    s.player(Vec3::new(0.0, 0.0, 300.0));
    s.ticks(30);
    let start = std::time::Instant::now();
    s.ticks(600);
    let per_tick = start.elapsed() / 600;
    crate::testkit::within_budget(
        "a tick with 201 reduced NPCs",
        per_tick,
        std::time::Duration::from_micros(300),
    );
    assert!(s.full().is_empty());
    // Staggered: about a fifteenth of them update in a tick.
    let before = s.f.world.resource::<SimState>().reduced_updates;
    s.tick();
    let in_one = s.f.world.resource::<SimState>().reduced_updates - before;
    assert!((5..=30).contains(&in_one), "{in_one} updates in one tick");
}

mod unloaded {
    use super::*;

    fn sim_at(content: &str, hours: u64, minutes: u64) -> Sim {
        let mut s = Sim::new(content);
        s.set_time(hours, minutes);
        s
    }

    fn visit(s: &mut Sim, x: f32) {
        s.f.update(x);
        s.f.settle();
    }

    fn is_live(s: &Sim, id: u64) -> bool {
        matches!(s.f.streaming.resolve(id), Resolved::Live(_))
    }

    // req: ENG-SIM-022
    #[test]
    fn an_area_that_spawns_holds_the_npcs_whose_routine_places_them_there() {
        let g = guard_id();
        // At night the guard is at home, and never at work.
        let mut s = sim_at(&region(GUARD, ROLES, ""), 3, 0);
        visit(&mut s, 400.0);
        assert!(!is_live(&s, g), "not at work at night");
        visit(&mut s, 0.0);
        assert_eq!(s.at(g), Vec3::ZERO, "in bed");
        // At noon it is at work, and never at home.
        let mut s = sim_at(&region(GUARD, ROLES, ""), 12, 0);
        visit(&mut s, 0.0);
        assert!(!is_live(&s, g), "not at home at noon");
        visit(&mut s, 400.0);
        assert_eq!(s.at(g), Vec3::new(400.0, 0.0, 0.0), "at its post");
        assert_eq!(
            s.f.streaming.holder(g),
            Some(crate::holder::Holder::Area("work".to_owned()))
        );
    }

    // req: ENG-SIM-023, ENG-SIM-040
    #[test]
    fn an_npc_on_its_way_spawns_at_the_point_its_pace_gives() {
        // 60 s of real time into the walk: 30 clock minutes at the default rate.
        let mut s = sim_at(&region(GUARD, ROLES, ""), 6, 30);
        visit(&mut s, 0.0);
        let g = guard_id();
        let p = s.at(g);
        assert!(p.distance(Vec3::new(84.0, 0.0, 0.0)) <= 2.0, "{p:?}");
        // It is walking from its first tick.
        s.tick();
        let state = s.f.world.get::<RoutineState>(s.live(g)).unwrap().clone();
        assert!(!state.at_rest && state.activity.is_none());
        // One that spawns at its marker has its period's activity in its first tick.
        let mut s = sim_at(&region(GUARD, ROLES, ""), 3, 0);
        visit(&mut s, 0.0);
        s.tick();
        let state = s.f.world.get::<RoutineState>(s.live(g)).unwrap().clone();
        assert!(state.at_rest);
        assert_eq!(state.activity.as_deref(), Some("sleep"));
        assert_eq!(s.at(g), Vec3::ZERO);
    }

    /// The region with `n` more guards whose beds are on the far farm and whose posts are
    /// at work, so they are on the work area's visitor list.
    fn crowded(n: usize) -> String {
        let many: Vec<String> = (0..n)
            .map(|i| {
                format!(
                    "{{ id = \"f{i}\", position = [3000, 0, {i}], defines = \"guard\", roles = {{ post = \"work#desk\", bed = \"barn\" }} }}"
                )
            })
            .collect();
        region(GUARD, ROLES, "").replace(
            "{ id = \"barn\", position = [3000, 0, 0] }",
            &format!(
                "{{ id = \"barn\", position = [3000, 0, 0] }}, {}",
                many.join(", ")
            ),
        )
    }

    // req: ENG-SIM-024, ENG-SIM-048
    #[test]
    fn a_listed_npc_arrives_when_its_route_reaches_the_arrival_distance() {
        // The guard is 126 m along its way at 06:45; the arrival distance from the market
        // at x = 400 is the view distance of 250 m plus 10 m, which it reaches at 140 m.
        let mut s = sim_at(&crowded(299), 6, 45);
        visit(&mut s, 400.0);
        let g = guard_id();
        assert_eq!(s.f.tables["vale"].areas["work"].visitors.len(), 300);
        assert!(!is_live(&s, g));
        let reaches = ((140.0 - 126.0) / 1.4 * 60.0) as usize;
        let mut spawned_at = None;
        let mut most = 0;
        let mut spent = std::time::Duration::ZERO;
        let ticks = reaches + 400;
        for tick in 0..ticks {
            let before = s.f.streaming.derivations();
            let start = std::time::Instant::now();
            s.tick();
            spent += start.elapsed();
            let ran = s.f.streaming.derivations() - before;
            most = most.max(ran);
            assert!(ran <= 5, "{ran} derivations in a tick");
            if spawned_at.is_none() && is_live(&s, g) {
                spawned_at = Some((tick, s.at(g)));
            }
        }
        assert_eq!(most, 5);
        // The whole tick, the rolling check included, stays under the check's 0.1 ms.
        let per_tick = spent / ticks as u32;
        eprintln!("a tick with 300 listed NPCs takes {per_tick:?}");
        crate::testkit::within_budget(
            "a tick with 300 listed NPCs",
            per_tick,
            std::time::Duration::from_micros(100),
        );
        let (tick, at) = spawned_at.expect("it arrives");
        // Within 2 s of its route reaching the arrival distance.
        assert!(
            tick + 2 >= reaches && tick <= reaches + 120,
            "tick {tick}, reaches at {reaches}"
        );
        let from_player = at.distance(Vec3::new(400.0, 0.0, 0.0));
        assert!(
            (250.0..=260.0).contains(&from_player),
            "{from_player} m from the player"
        );
        // It walks on to its marker; it didn't appear there.
        let later = s.at(g);
        assert!(later.x > at.x && later.x < 399.0, "{at:?} -> {later:?}");
        let state = s.f.world.get::<RoutineState>(s.live(g)).unwrap().clone();
        assert!(!state.at_rest);
    }

    // req: ENG-SIM-045
    #[test]
    fn an_arriving_npc_spawns_with_its_mesh_and_reads_nothing() {
        // The guard is on its way to work, which the player is at; its body is on the work
        // area's visitor list, so it loaded with the area.
        let mut s = Sim::with_assets(&region(GUARD, ROLES, ""), |_, _| {}, Some(Vec::new()));
        s.set_time(6, 45);
        visit(&mut s, 400.0);
        let g = guard_id();
        assert!(!is_live(&s, g));
        let mut models = crate::models::Models::new();
        models.step(&mut s.f.world, &mut s.f.assets, &s.f.streaming);
        let read = s.f.bytes_read();
        let mut arrived = None;
        for _ in 0..2000 {
            s.tick();
            models.step(&mut s.f.world, &mut s.f.assets, &s.f.streaming);
            if let Resolved::Live(e) = s.f.streaming.resolve(g) {
                arrived = Some(e);
                break;
            }
        }
        let e = arrived.expect("it arrives");
        // It has its model in the step it spawns, its own mesh rather than the placeholder.
        let model =
            s.f.world
                .get::<crate::extract::Model>(e)
                .expect("its model")
                .clone();
        assert_ne!(Some(model.mesh), models.placeholder_mesh());
        assert_eq!(s.f.bytes_read(), read, "no read after the area loaded");
        assert_eq!(s.f.pool.pending(), 0);
    }

    // req: ENG-SIM-026
    #[test]
    fn derivation_changes_no_state_for_an_npc_it_hasnt_moved_into_a_loaded_area() {
        // 100 NPCs between the farm and a camp far west, which the player never comes near,
        // over a full day. Their route crosses work, so they are on its visitor list and
        // derived all day.
        let content = crowded(100).replace(
            "post = \"work#desk\", bed = \"barn\"",
            "post = \"west#camp\", bed = \"barn\"",
        ) + &place(
            "west",
            -2000.0,
            "load_distance = 50\n",
            "{ id = \"camp\", position = [-2000, 0, 0] }",
            "tex/other",
        );
        let mut s = sim_at(&content, 6, 0);
        s.player(Vec3::new(400.0, 0.0, 0.0));
        visit(&mut s, 400.0);
        set_clock_rate_hook(&s.f.world, 2880);
        s.ticks(1900);
        assert!(s.f.streaming.derivations() > 1000);
        let state = capture(&s.f.world, &s.f.streaming, "vale", 0);
        let farm: Vec<u64> = (0..100)
            .map(|i| placed_id("farm", &format!("f{i}")))
            .collect();
        // At this rate each period's walk covers about 44 m from its first marker, so none
        // comes within the arrival distance: none has an entry or stored state.
        let untouched: Vec<&u64> = farm.iter().filter(|id| !is_live(&s, **id)).collect();
        assert_eq!(untouched.len(), 100);
        for id in &untouched {
            assert!(!state.area_record.contains_key(*id));
            assert!(state.entities().all(|r| r.id != **id));
        }
        // A stored NPC held by A whose derived position lies in unloaded B: when A spawns,
        // the area record is unchanged, and it doesn't spawn.
        let mut s = sim_at(&region(GUARD, ROLES, ""), 3, 0);
        let g = guard_id();
        visit(&mut s, 0.0);
        s.tick();
        s.f.world.insert(s.live(g), crate::items::Carrier {});
        visit(&mut s, 5000.0);
        assert_eq!(s.f.streaming.resolve(g), Resolved::NotLoaded);
        assert!(s.f.streaming.state_of(g).is_some() || s.f.streaming.extras.contains_key(&g));
        s.set_time(12, 0);
        let before = capture(&s.f.world, &s.f.streaming, "vale", 0);
        visit(&mut s, 0.0);
        assert!(!is_live(&s, g), "it belongs at work now");
        assert_eq!(capture(&s.f.world, &s.f.streaming, "vale", 0), before);
    }

    // req: ENG-SIM-029, ENG-SIM-030
    #[test]
    fn a_suspended_stored_npc_stays_where_it_was_stored_until_released() {
        let mut s = sim_at(&region(GUARD, ROLES, ""), 3, 0);
        let g = guard_id();
        visit(&mut s, 0.0);
        s.tick();
        // Suspended away from its bed, then left unloaded over a full in-game day.
        s.f.world
            .get_mut::<Transform>(s.live(g))
            .unwrap()
            .translation = Vec3::new(7.0, 0.0, 7.0);
        s.effect("suspend_routine", vec![entity(g)]);
        visit(&mut s, 5000.0);
        set_clock_rate_hook(&s.f.world, 2880);
        s.ticks(1900);
        set_clock_rate_hook(&s.f.world, 30);
        s.set_time(12, 0);
        visit(&mut s, 0.0);
        assert_eq!(s.at(g), Vec3::new(7.0, 0.0, 7.0), "where it was stored");
        // Released while unloaded, it is at its derived position when its area next spawns.
        visit(&mut s, 5000.0);
        s.effect("release_routine", vec![entity(g)]);
        assert_eq!(
            s.query("routine_suspended", vec![entity(g)]),
            RunValue::Bool(false)
        );
        visit(&mut s, 0.0);
        assert!(!is_live(&s, g), "at noon it isn't at home");
        visit(&mut s, 400.0);
        assert_eq!(
            s.at(g),
            Vec3::new(400.0, 0.0, 0.0),
            "at its post, with no walk"
        );
    }

    // req: ENG-SIM-021
    #[test]
    fn nothing_runs_for_unloaded_npcs_on_no_loaded_areas_list() {
        // 1,000 NPCs who live and work on the far farm; the player is at home.
        let many: Vec<String> = (0..1000)
            .map(|i| {
                format!(
                    "{{ id = \"f{i}\", position = [3000, 0, {i}], defines = \"guard\", roles = {{ post = \"barn\", bed = \"barn\" }} }}"
                )
            })
            .collect();
        let with = region(GUARD, ROLES, "").replace(
            "{ id = \"barn\", position = [3000, 0, 0] }",
            &format!(
                "{{ id = \"barn\", position = [3000, 0, 0] }}, {}",
                many.join(", ")
            ),
        );
        let per_tick = |content: &str| {
            let mut s = sim_at(content, 3, 0);
            s.player(Vec3::ZERO);
            visit(&mut s, 0.0);
            s.ticks(60);
            let before = s.f.streaming.derivations();
            let start = std::time::Instant::now();
            s.ticks(2000);
            (start.elapsed() / 2000, s.f.streaming.derivations() - before)
        };
        let (base, _) = per_tick(&region(GUARD, ROLES, ""));
        let (crowded, derivations) = per_tick(&with);
        eprintln!("a tick takes {base:?} without and {crowded:?} with 1,000 unlisted NPCs");
        assert_eq!(derivations, 0, "none of them is derived");
        crate::testkit::within_budget(
            "what 1,000 unlisted NPCs add to a tick",
            crowded.saturating_sub(base),
            std::time::Duration::from_micros(50),
        );
    }

    // req: ENG-SIM-047
    #[test]
    fn derivation_at_an_areas_spawn_runs_in_the_slices_of_spawning() {
        // 300 visitors listed at work, all asleep on the farm, so each is derived and none
        // spawns here.
        let mut s = sim_at(&crowded(300), 3, 0);
        s.f.update(400.0);
        for _ in 0..1000 {
            mudwright_assets::step2(&mut s.f.pool, &mut s.f.assets);
            if s.f.pool.pending() == 0 {
                break;
            }
            s.f.pool.wait_for_results(1);
        }
        mudwright_assets::step2(&mut s.f.pool, &mut s.f.assets);
        let mut frames = Vec::new();
        while s.f.stage("work") != Some(crate::stream::AreaStage::Loaded) {
            let start = std::time::Instant::now();
            s.f.streaming.step(
                &mut s.f.world,
                &s.f.assets,
                crate::stream::Slice::Budget(std::time::Duration::from_micros(100)),
            );
            frames.push(start.elapsed());
            assert!(frames.len() < 10_000);
        }
        // Every frame counts on the quiet dev server; a shared machine may take the thread off
        // its core during one, which the slowest 1 % absorbs.
        let count = frames.len();
        let (name, tail) = crate::testkit::job_tail(frames);
        assert!(
            tail < std::time::Duration::from_millis(16),
            "the {name} percentile of {count} frames took {tail:?}"
        );
        assert!(
            count > 1,
            "the derivations are spread over the spawn's slices"
        );
        assert!(s.f.streaming.derivations() >= 300);
    }

    // req: ENG-SIM-025
    #[test]
    fn an_unloaded_npcs_position_reads_as_its_derived_one() {
        // Live, 30 clock minutes into its walk.
        let mut s = at_home(&region(GUARD, ROLES, ""), 6, 0);
        s.player(Vec3::new(0.0, 0.0, 300.0));
        s.ticks(3600);
        let g = guard_id();
        let read = |s: &mut Sim| {
            lend(&mut s.f.world, &mut s.f.streaming, |world| {
                crate::access::read_as::<Transform>(world, g, "transform").map(|t| t.translation)
            })
            .unwrap()
        };
        let live = read(&mut s);
        // Unloaded, at the same clock time.
        let mut u = sim_at(&region(GUARD, ROLES, ""), 6, 30);
        assert_eq!(u.f.streaming.resolve(g), Resolved::NotLoaded);
        let unloaded = read(&mut u);
        assert!(live.distance(unloaded) <= 2.0, "{live:?} vs {unloaded:?}");
        assert!((unloaded.x - 84.0).abs() < 0.1);
        // A plan's condition that reads its own NPC's position terminates, and reads the
        // stored position, where content places it, not the derived one.
        let own = GUARD.replace(
            "[[character.plans]]\nid = \"normal\"",
            "[[character.plans]]\nid = \"near\"\nwhen = \"x_below(home#g, 50)\"\nperiods = [{ at = \"00:00\", role = \"bed\", activity = \"sleep\" }]\n\n[[character.plans]]\nid = \"normal\"",
        );
        let mut u = sim_at(&region(&own, ROLES, ""), 6, 30);
        let on_near = u.query(
            "on_plan",
            vec![
                entity(g),
                RunValue::SubEntry(
                    "character".to_owned(),
                    "guard".to_owned(),
                    "near".to_owned(),
                ),
            ],
        );
        assert_eq!(on_near, RunValue::Bool(true));
        assert_eq!(u.f.world.resource::<Probes>().0, [Vec3::new(0.0, 0.0, 1.0)]);
    }
}

mod doorway;
mod interface;
mod unobserved;
