use std::sync::Arc;

use mudwright_assets::AssetId;
use mudwright_core::math::{Quat, Vec2, Vec3};
use mudwright_ecs::{Phase, Schedule, ScheduleBuilder, Teleported, Transform, World};
use mudwright_physics::{
    BodyDesc, BodyKind, Layer, Layers, MAX_PUSH_OUT_SPEED, MovementIntent, MovementMode, NavAgent,
    NavState, Owner, PhysicsWorld, Pose, Shape, TileCoord,
};
use mudwright_platform::{ActionRegistry, ActionValue, ButtonState, InputSnapshot, ValueType};

use super::*;
use crate::npc::{FullySimulated, Inert, Npc};
use crate::stream::{Persistent, register_components};

const TICK: f32 = 1.0 / 60.0;
/// The gap a resting capsule keeps above the ground.
const SKIN: f32 = 0.01;

/// A static box of scenery from `min` to `max`.
fn block(w: &mut PhysicsWorld, min: Vec3, max: Vec3) {
    let owner = Owner::Scenery {
        area: Arc::from("test"),
        item: 0,
        asset: AssetId::of("block.glb"),
    };
    let shape = Shape::Box {
        half_extents: (max - min) * 0.5,
    };
    let pose = Pose::at((min + max) * 0.5);
    w.add_body(BodyDesc::new(
        BodyKind::Static,
        pose,
        shape,
        Layer::WORLD,
        owner,
    ))
    .unwrap();
}

/// A floor whose top is at height 0.
fn floor(w: &mut PhysicsWorld) {
    block(w, Vec3::new(-30.0, -0.2, -30.0), Vec3::new(30.0, 0.0, 30.0));
}

/// A world with the world layer's components, the scenery `scene` builds, whatever `setup`
/// registers before the engine's physics systems, and those systems.
fn sim(
    scene: impl FnOnce(&mut PhysicsWorld),
    setup: impl FnOnce(&mut World, &mut ScheduleBuilder),
) -> (World, Schedule) {
    let mut world = World::new();
    let mut b = ScheduleBuilder::new();
    register_components(&mut world);
    let mut p = PhysicsWorld::new(Layers::new(), TICK);
    scene(&mut p);
    setup(&mut world, &mut b);
    register_physics(&mut world, &mut b, p);
    world.end_startup();
    let schedule = b.build(&mut world);
    (world, schedule)
}

fn tick(world: &mut World, schedule: &mut Schedule) {
    for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
        schedule.run_phase(world, phase);
    }
}

fn spawn(world: &mut World, id: u64, at: Vec3) -> Entity {
    let e = world.spawn();
    world.insert(e, Persistent(id));
    world.insert(e, Transform::from_translation(at));
    e
}

fn player(world: &mut World, at: Vec3) -> Entity {
    let e = spawn(world, 1, at);
    world.insert(e, Player);
    e
}

fn npc(world: &mut World, id: u64, at: Vec3, full: bool) -> Entity {
    let e = spawn(world, id, at);
    world.insert(e, Npc);
    if full {
        world.insert(e, FullySimulated);
    }
    e
}

fn at(world: &World, e: Entity) -> Vec3 {
    world.get::<Transform>(e).unwrap().translation
}

fn walk(velocity: Vec3) -> MovementIntent {
    MovementIntent {
        velocity,
        ..MovementIntent::default()
    }
}

fn actions() -> (ActionRegistry, PlayerActions) {
    let mut r = ActionRegistry::new();
    let set = r.add_set("on_foot");
    let movement = r.add_action(set, "move", ValueType::Axis2, false);
    let jump = r.add_action(set, "jump", ValueType::Button, false);
    let crouch = r.add_action(set, "crouch", ValueType::Button, false);
    let run = r.add_action(set, "run", ValueType::Button, false);
    let actions = PlayerActions {
        movement,
        jump,
        crouch,
        run,
    };
    (r, actions)
}

fn button(down: bool, presses: u32) -> ActionValue {
    ActionValue::Button(ButtonState {
        down,
        presses,
        ..ButtonState::default()
    })
}

/// The scripted input of a player's run of 600 ticks: walking, then running up a step,
/// jumping, sliding along a wall, turning the camera, crouching, and strafing.
fn scripted(r: &ActionRegistry, a: &PlayerActions, t: u64) -> InputSnapshot {
    let mut s = InputSnapshot::at_rest(r);
    let axis = match t {
        0..120 => Vec2::new(0.0, 1.0),
        120..300 => Vec2::new(0.8, 0.6),
        300..500 => Vec2::new(0.0, 1.0),
        _ => Vec2::new(-1.0, 0.0),
    };
    s.set(a.movement, ActionValue::Axis2(axis));
    s.set(a.run, button(t == 60, u32::from(t == 60)));
    s.set(
        a.jump,
        button(t == 150 || t == 400, u32::from(t == 150 || t == 400)),
    );
    s.set(a.crouch, button((450..500).contains(&t), 0));
    s
}

/// A floor, a 0.3 m step from z = −4 on, and a wall at x = 6.
fn course(w: &mut PhysicsWorld) {
    floor(w);
    block(w, Vec3::new(-20.0, -0.1, -28.0), Vec3::new(20.0, 0.3, -4.0));
    block(w, Vec3::new(6.0, -0.1, -28.0), Vec3::new(7.0, 3.0, 0.0));
}

/// The movement intents the systems before P1 left on `entity` in each tick, and its
/// transform after each tick.
#[derive(Default)]
struct Recorded {
    intents: Vec<MovementIntent>,
    path: Vec<Transform>,
}

// req: ENG-PHYS-017
#[test]
fn an_npc_given_a_players_recorded_intents_follows_the_same_path() {
    let (r, a) = actions();
    // The player's run, driven by the player-movement system.
    let (mut world, mut schedule) = sim(course, |world, b| {
        world.insert_resource(Recorded::default());
        register_player_movement(b, a);
        b.add(Phase::Tick, "record", |world, _| {
            let intents: Vec<MovementIntent> = world
                .query::<(&MovementIntent, &Player)>()
                .map(|(i, _)| *i)
                .collect();
            world.resource_mut::<Recorded>().intents.extend(intents);
        })
        .after(PLAYER_MOVEMENT);
    });
    let p = player(&mut world, Vec3::new(0.0, SKIN, 0.0));
    let mut highest = 0.0f32;
    for t in 0..600 {
        if t == 300 {
            world.insert_resource(MovementCamera(Quat::from_rotation_y(0.5)));
        }
        world.insert_resource(TickInput(scripted(&r, &a, t)));
        tick(&mut world, &mut schedule);
        let transform = *world.get::<Transform>(p).unwrap();
        highest = highest.max(transform.translation.y);
        world.resource_mut::<Recorded>().path.push(transform);
    }
    let recorded = world.remove_resource::<Recorded>().unwrap();
    assert_eq!(recorded.intents.len(), 600);
    let end = recorded.path[599].translation;
    // The run climbed the step, jumped, and was stopped by the wall.
    assert!(highest > 0.8, "never jumped: highest {highest}");
    assert!(end.y > 0.25 && end.z < -8.0, "{end}");
    assert!(
        recorded
            .path
            .iter()
            .all(|t| t.translation.x <= 5.7 + 1.0e-3),
        "passed the wall"
    );
    assert!(recorded.path.iter().any(|t| t.translation.x > 5.6));

    // The NPC, given the same intents by a system of the game's.
    let intents = recorded.intents.clone();
    let (mut world, mut schedule) = sim(course, move |_, b| {
        let mut tick = 0;
        b.add(Phase::Tick, "replay", move |world, _| {
            let npcs: Vec<Entity> = world.query::<(Entity, &Npc)>().map(|(e, _)| e).collect();
            for e in npcs {
                world.insert(e, intents[tick]);
            }
            tick += 1;
        });
    });
    let n = npc(&mut world, 2, Vec3::new(0.0, SKIN, 0.0), true);
    for t in 0..600 {
        tick(&mut world, &mut schedule);
        let theirs = recorded.path[t].translation;
        let ours = at(&world, n);
        assert!(
            ours.distance(theirs) <= 1.0e-3,
            "tick {t}: NPC at {ours}, player at {theirs}"
        );
    }
}

// req: ENG-PHYS-016
#[test]
fn a_game_system_in_place_of_the_player_movement_system_alone_sets_the_intent() {
    let (r, a) = actions();
    let (mut world, mut schedule) = sim(floor, |_, b| {
        register_player_movement(b, a);
        // The game's replacement: it moves the player sideways, whatever the input.
        b.remove(PLAYER_MOVEMENT);
        b.add(Phase::Tick, "game_movement", |world, _| {
            let players: Vec<Entity> = world.query::<(Entity, &Player)>().map(|(e, _)| e).collect();
            for e in players {
                world.insert(e, walk(Vec3::new(1.0, 0.0, 0.0)));
            }
        });
    });
    assert!(
        schedule
            .order(Phase::Tick)
            .all(|(n, _)| n != PLAYER_MOVEMENT),
        "{}",
        schedule.describe(Phase::Tick)
    );
    let p = player(&mut world, Vec3::new(0.0, SKIN, 0.0));
    for t in 0..120 {
        // The engine's bindings ask to run forward and jump.
        let mut input = InputSnapshot::at_rest(&r);
        input.set(a.movement, ActionValue::Axis2(Vec2::new(0.0, 1.0)));
        input.set(a.run, button(t == 0, u32::from(t == 0)));
        input.set(a.jump, button(true, u32::from(t % 30 == 0)));
        world.insert_resource(TickInput(input));
        tick(&mut world, &mut schedule);
        assert_eq!(
            *world.get::<MovementIntent>(p).unwrap(),
            walk(Vec3::new(1.0, 0.0, 0.0))
        );
    }
    let end = at(&world, p);
    assert!((end.x - 2.0).abs() < 0.02, "{end}");
    assert!(end.z.abs() < 0.01 && end.y < 0.05, "{end}");
}

#[test]
fn the_player_movement_system_moves_relative_to_the_camera_and_toggles_running() {
    let (r, a) = actions();
    let (mut world, mut schedule) = sim(floor, |_, b| register_player_movement(b, a));
    let p = player(&mut world, Vec3::new(0.0, SKIN, 0.0));
    // A camera turned 90° to the left looks along −x.
    world.insert_resource(MovementCamera(Quat::from_rotation_y(
        std::f32::consts::FRAC_PI_2,
    )));
    let run = |world: &mut World, schedule: &mut Schedule, ticks: u64, toggle: bool| {
        let start = at(world, p);
        for t in 0..ticks {
            let mut input = InputSnapshot::at_rest(&r);
            input.set(a.movement, ActionValue::Axis2(Vec2::new(0.0, 1.0)));
            input.set(a.run, button(toggle && t == 0, u32::from(toggle && t == 0)));
            world.insert_resource(TickInput(input));
            tick(world, schedule);
        }
        (at(world, p) - start) / (ticks as f32 * TICK)
    };
    run(&mut world, &mut schedule, 30, false);
    let walking = run(&mut world, &mut schedule, 60, false);
    assert!(
        (walking.x + 1.4).abs() < 0.02 && walking.z.abs() < 1.0e-3,
        "{walking}"
    );
    run(&mut world, &mut schedule, 30, true);
    let running = run(&mut world, &mut schedule, 60, false);
    assert!((running.x + 5.0).abs() < 0.05, "{running}");
    run(&mut world, &mut schedule, 30, true);
    let walking = run(&mut world, &mut schedule, 60, false);
    assert!((walking.x + 1.4).abs() < 0.02, "{walking}");
}

/// A corridor 1 m wide along −z, from z = 0 to z = −20.
fn corridor(w: &mut PhysicsWorld) {
    floor(w);
    block(w, Vec3::new(-1.5, -0.1, -20.0), Vec3::new(-0.5, 3.0, 0.0));
    block(w, Vec3::new(0.5, -0.1, -20.0), Vec3::new(1.5, 3.0, 0.0));
}

/// Where a character walking at 5 m/s for 90 ticks along the corridor from z = −1 ends, with
/// a fully simulated NPC standing in its middle at z = −5, and whether that NPC has a capsule.
fn through_corridor(inert: bool, as_player: bool) -> (f32, bool) {
    let (mut world, mut schedule) = sim(corridor, |_, _| {});
    let corpse = npc(&mut world, 5, Vec3::new(0.0, SKIN, -5.0), true);
    if inert {
        world.insert(corpse, Inert {});
    }
    let start = Vec3::new(0.0, SKIN, -1.0);
    let walker = if as_player {
        player(&mut world, start)
    } else {
        npc(&mut world, 6, start, true)
    };
    world.insert(walker, walk(Vec3::new(0.0, 0.0, -5.0)));
    for _ in 0..90 {
        tick(&mut world, &mut schedule);
    }
    let capsule = world.resource::<Physics>().capsule(corpse).is_some();
    (at(&world, walker).z, capsule)
}

// req: ENG-PHYS-076
#[test]
fn an_inert_npc_in_a_corridor_blocks_no_one() {
    for as_player in [true, false] {
        let (z, capsule) = through_corridor(true, as_player);
        assert!(!capsule);
        assert!(z < -8.0, "stopped at {z}");
        // Without the mark, its capsule stops them in front of it.
        let (z, capsule) = through_corridor(false, as_player);
        assert!(capsule);
        assert!(z > -4.4 - 1.0e-3, "passed: {z}");
    }
}

// req: ENG-PHYS-076
#[test]
fn an_npc_loses_its_capsule_when_marked_inert_or_reduced() {
    let (mut world, mut schedule) = sim(floor, |_, _| {});
    let n = npc(&mut world, 5, Vec3::new(0.0, SKIN, 0.0), true);
    tick(&mut world, &mut schedule);
    assert!(world.resource::<Physics>().capsule(n).is_some());
    world.insert(n, Inert {});
    tick(&mut world, &mut schedule);
    assert!(world.resource::<Physics>().capsule(n).is_none());
    world.remove::<Inert>(n);
    tick(&mut world, &mut schedule);
    assert!(world.resource::<Physics>().capsule(n).is_some());
    world.remove::<FullySimulated>(n);
    tick(&mut world, &mut schedule);
    assert!(world.resource::<Physics>().capsule(n).is_none());
    assert_eq!(world.resource::<Physics>().world.body_count(), 1);
}

// req: ENG-PHYS-076
#[test]
fn a_navigating_npc_walks_through_an_inert_one_in_a_corridor() {
    let run = |inert: bool| {
        let (mut world, mut schedule) = sim(corridor, |_, _| {});
        build_tiles(&mut world, [(-1, -1), (0, -1)]);
        let corpse = npc(&mut world, 5, Vec3::new(0.0, SKIN, -5.0), true);
        if inert {
            world.insert(corpse, Inert {});
        }
        let walker = npc(&mut world, 6, Vec3::new(0.0, SKIN, -1.0), true);
        let target = Vec3::new(0.0, 0.0, -12.0);
        world.insert(walker, NavTarget(target));
        for _ in 0..12 * 60 {
            tick(&mut world, &mut schedule);
        }
        let state = world.resource::<Physics>().nav_state(walker);
        (state, at(&world, walker))
    };
    let (state, p) = run(true);
    assert_eq!(state, Some(NavState::Arrived), "at {p}");
    // A standing NPC with a capsule holds it up: the corridor has no room to step aside.
    let (state, p) = run(false);
    assert_ne!(state, Some(NavState::Arrived));
    assert!(p.z > -5.0 + 0.6, "passed it: {p}");
}

/// Runs `ticks` ticks and checks that no tick moves any of `entities` faster than the
/// push-out limit.
fn run_slowly(world: &mut World, schedule: &mut Schedule, entities: &[Entity], ticks: usize) {
    let limit = MAX_PUSH_OUT_SPEED * TICK + 1.0e-4;
    for t in 0..ticks {
        let before: Vec<Vec3> = entities.iter().map(|&e| at(world, e)).collect();
        tick(world, schedule);
        for (&e, b) in entities.iter().zip(before) {
            let moved = (at(world, e) - b).length();
            assert!(moved <= limit, "tick {t}: moved {moved} m");
        }
    }
}

// req: ENG-PHYS-042
#[test]
fn an_npc_switched_to_full_simulation_inside_a_wall_leaves_it_within_1_s() {
    let (mut world, mut schedule) = sim(
        |w| {
            floor(w);
            block(w, Vec3::new(0.0, -0.1, -3.0), Vec3::new(2.0, 3.0, 3.0));
        },
        |_, _| {},
    );
    // Under reduced simulation it walked 0.2 m into the wall.
    let n = npc(&mut world, 5, Vec3::new(-0.1, SKIN, 0.0), false);
    run_slowly(&mut world, &mut schedule, &[n], 10);
    assert_eq!(at(&world, n), Vec3::new(-0.1, SKIN, 0.0));
    world.insert(n, FullySimulated);
    run_slowly(&mut world, &mut schedule, &[n], 60);
    let end = at(&world, n);
    assert!(end.x <= -0.3 + 1.0e-3, "still in the wall at {end}");
    assert!(end.y.abs() < 0.05, "{end}");
}

// req: ENG-PHYS-042
#[test]
fn a_player_teleported_onto_a_standing_npc_separates_within_1_s() {
    let (mut world, mut schedule) = sim(floor, |_, _| {});
    let n = npc(&mut world, 7, Vec3::new(0.3, SKIN, 0.0), true);
    let p = player(&mut world, Vec3::new(5.0, SKIN, 0.0));
    tick(&mut world, &mut schedule);
    world.teleport(p, Transform::from_translation(Vec3::new(0.0, SKIN, 0.0)));
    run_slowly(&mut world, &mut schedule, &[n, p], 60);
    let (nx, px) = (at(&world, n), at(&world, p));
    assert!(nx.distance(px) >= 0.6 - 1.0e-3, "not apart: {nx} and {px}");
}

/// The landing events a system after P6 read.
#[derive(Default)]
struct Landings(Vec<Landed>);

#[test]
fn a_landing_sends_an_event_naming_the_character() {
    let (mut world, mut schedule) = sim(floor, |world, b| {
        world.insert_resource(Landings::default());
        b.add(Phase::Tick, "landings", |world, cx| {
            let read: Vec<Landed> = cx.read_events::<Landed>(world).iter().copied().collect();
            world.resource_mut::<Landings>().0.extend(read);
        })
        .after(SYNC_OUT);
    });
    // A fall of 2 m lands at about 6.3 m/s.
    let p = player(&mut world, Vec3::new(0.0, 2.0, 0.0));
    for _ in 0..60 {
        tick(&mut world, &mut schedule);
    }
    let landed = &world.resource::<Landings>().0;
    assert_eq!(landed.len(), 1, "{landed:?}");
    assert_eq!(landed[0].entity, p);
    assert!((landed[0].impact_speed - 6.2).abs() < 0.3, "{landed:?}");
    let physics = world.resource::<Physics>();
    let mode = physics
        .world
        .character(physics.capsule(p).unwrap())
        .map(|s| s.mode);
    assert_eq!(mode, Some(MovementMode::Grounded));
}

/// Builds navmesh tiles from the static collision there, as frame step 2 would add them.
fn build_tiles(world: &mut World, coords: impl IntoIterator<Item = (i32, i32)>) {
    let mut p = world.resource_mut::<Physics>();
    for (x, z) in coords {
        let input = p.world.tile_input(TileCoord { x, z }, NavAgent::default());
        p.world.insert_tile(input.build().unwrap()).unwrap();
    }
}

#[test]
fn the_crowd_walks_an_npc_to_its_navigation_target_and_ignores_the_players() {
    let (mut world, mut schedule) = sim(floor, |_, _| {});
    build_tiles(&mut world, [(-1, -1), (-1, 0), (0, -1), (0, 0)]);
    let n = npc(&mut world, 5, Vec3::new(-4.0, SKIN, -4.0), true);
    let target = Vec3::new(6.0, 0.0, 3.0);
    world.insert(n, NavTarget(target));
    let p = player(&mut world, Vec3::new(10.0, SKIN, -10.0));
    world.insert(p, NavTarget(Vec3::new(0.0, 0.0, 0.0)));
    tick(&mut world, &mut schedule);
    assert!(world.get::<MovementIntent>(n).unwrap().velocity.length() > 0.0);
    for _ in 0..20 * 60 {
        tick(&mut world, &mut schedule);
    }
    let physics = world.resource::<Physics>();
    assert_eq!(physics.nav_state(n), Some(NavState::Arrived));
    assert_eq!(physics.nav_state(p), None);
    drop(physics);
    let at_n = at(&world, n);
    assert!((at_n - target).with_y(0.0).length() <= 0.1, "at {at_n}");
    assert_eq!(at(&world, p).with_y(0.0), Vec3::new(10.0, 0.0, -10.0));
    // Without its target, the crowd no longer sets its intent.
    world.remove::<NavTarget>(n);
    world.insert(n, walk(Vec3::new(1.0, 0.0, 0.0)));
    tick(&mut world, &mut schedule);
    assert_eq!(world.get::<MovementIntent>(n).unwrap().velocity, Vec3::X);
}

/// Walks an NPC from `start` toward `target` past a `Player` standing at the origin, in at most
/// 30 s, and returns the ticks at which it first stood still and first planned around, if they
/// came. Asserts that they never touch and the player never moves.
fn walk_past_the_player(start: Vec3, target: Vec3) -> (Option<usize>, Option<usize>) {
    let (mut world, mut schedule) = sim(floor, |_, _| {});
    build_tiles(&mut world, [(-1, -1), (-1, 0), (0, -1), (0, 0)]);
    let spot = Vec3::new(0.0, SKIN, 0.0);
    let p = player(&mut world, spot);
    let n = npc(&mut world, 5, start, true);
    world.insert(n, NavTarget(target));
    let reach = 2.0 * mudwright_physics::CharacterSettings::default().radius;
    let flat = |a: Vec3, b: Vec3| (a - b).with_y(0.0).length();
    let (mut stopped, mut detoured) = (None, None);
    for t in 0..30 * 60 {
        let before = at(&world, n);
        tick(&mut world, &mut schedule);
        let gap = flat(at(&world, n), at(&world, p)) - reach;
        assert!(gap >= -1.0e-3, "tick {t}: a gap of {gap} m");
        assert_eq!(at(&world, p).with_y(0.0), spot.with_y(0.0), "tick {t}");
        let physics = world.resource::<Physics>();
        let body = physics.capsule(n).unwrap();
        if stopped.is_none() && t > 0 && flat(at(&world, n), before) / TICK < 0.1 {
            stopped = Some(t);
        }
        if detoured.is_none() && physics.world.nav_detours(body) > 0 {
            detoured = Some(t);
        }
        if physics.nav_state(n) == Some(NavState::Arrived) {
            break;
        }
    }
    let state = world.resource::<Physics>().nav_state(n);
    assert_eq!(state, Some(NavState::Arrived), "at {}", at(&world, n));
    assert!(flat(at(&world, n), target) <= 0.1, "at {}", at(&world, n));
    (stopped, detoured)
}

// req: ENG-PHYS-029
#[test]
fn an_npc_walking_past_the_standing_player_never_touches_them_and_arrives() {
    walk_past_the_player(Vec3::new(-3.0, SKIN, 0.0), Vec3::new(6.0, 0.0, 0.0));
}

// req: ENG-PHYS-092
#[test]
fn an_npc_held_up_by_the_standing_player_plans_around_them_after_3_s() {
    // It starts just in front of the player, heading straight at them.
    let (stopped, detoured) =
        walk_past_the_player(Vec3::new(-0.8, SKIN, 0.0), Vec3::new(6.0, 0.0, 0.0));
    let after = (detoured.unwrap() - stopped.unwrap()) as f32 / 60.0;
    assert!(
        (2.95..=3.1).contains(&after),
        "planned around {after} s after it stopped"
    );
}

/// A floor, and on it a wall 12 m thick and 10 m high from x = 0: at 2 m/s, 2 s of push-out
/// leave a capsule placed at [`INSIDE`] still in the wall.
fn walled(w: &mut PhysicsWorld) {
    floor(w);
    block(w, Vec3::new(0.0, -0.1, -10.0), Vec3::new(12.0, 10.0, 10.0));
}

const INSIDE: Vec3 = Vec3::new(5.0, SKIN, 0.0);

/// The warnings about characters that couldn't get free of an overlap.
fn stuck_warnings() -> Vec<String> {
    crate::testkit::logs::at(log::Level::Warn)
        .into_iter()
        .filter(|w| w.contains("couldn't get free"))
        .collect()
}

/// Runs the ticks after which characters placed in an overlap in the first of them count as
/// stuck, checking that none of `watched` is moved before the last.
fn until_stuck(run: &mut dyn FnMut(), watched: &dyn Fn() -> bool) {
    let ticks = (mudwright_physics::STUCK_AFTER / TICK).round() as usize;
    for t in 1..ticks {
        run();
        assert!(!watched(), "teleported in tick {t}");
    }
    assert!(stuck_warnings().is_empty());
    run();
}

// req: ENG-PHYS-091
#[test]
fn an_npc_still_in_a_wall_after_2_s_stands_at_the_nearest_navmesh_point() {
    crate::testkit::logs::start();
    let (mut world, mut schedule) = sim(walled, |_, _| {});
    build_tiles(&mut world, [(-1, -1), (-1, 0), (0, -1), (0, 0)]);
    let n = npc(&mut world, 5, INSIDE, true);
    world.remove::<Teleported>(n);
    let world = std::cell::RefCell::new(world);
    until_stuck(
        &mut || tick(&mut world.borrow_mut(), &mut schedule),
        &|| world.borrow().has::<Teleported>(n),
    );
    let mut world = world.into_inner();
    assert!(world.has::<Teleported>(n));
    // Pushed out of the wall downward and back up by the floor, it stayed where it was.
    // The navmesh ends a cell short of the wall's face at x = 0.
    let p = at(&world, n);
    assert!(p.x < 0.0 && p.x > -0.5, "at {p}");
    assert!(p.z.abs() < 0.2 && p.y.abs() < 0.1, "at {p}");
    let warnings = stuck_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("NPC 0x5 "), "{warnings:?}");
    // It stands there, out of the wall, and nothing more is reported.
    for _ in 0..60 {
        tick(&mut world, &mut schedule);
    }
    let p = at(&world, n);
    assert!(p.x <= -0.3 + 1.0e-3 && p.x > -0.5, "at {p}");
    let physics = world.resource::<Physics>();
    let state = physics.world.character(physics.capsule(n).unwrap());
    assert_eq!(state.map(|s| s.mode), Some(MovementMode::Grounded));
    assert_eq!(stuck_warnings().len(), 1);
}

// req: ENG-PHYS-091
#[test]
fn with_no_navmesh_within_10_m_a_stuck_npc_stays_and_the_session_returns_the_player() {
    crate::testkit::logs::start();
    let (mut world, mut schedule) = sim(walled, |_, _| {});
    // Navmesh only beyond x = -25.6, over 25 m from the wall.
    build_tiles(&mut world, [(-2, -1), (-2, 0)]);
    let n = npc(&mut world, 5, INSIDE, true);
    let p = player(&mut world, INSIDE + Vec3::new(0.0, 0.0, 4.0));
    world.remove::<Teleported>(n);
    world.remove::<Teleported>(p);
    let world = std::cell::RefCell::new(world);
    until_stuck(
        &mut || tick(&mut world.borrow_mut(), &mut schedule),
        &|| {
            let w = world.borrow();
            w.has::<Teleported>(n) || w.has::<Teleported>(p)
        },
    );
    let world = world.into_inner();
    // The NPC has no routine, so it stays, with the warning.
    assert!(!world.has::<Teleported>(n));
    assert!(at(&world, n).x > 0.3, "at {}", at(&world, n));
    let warnings = stuck_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("NPC 0x5 ") && warnings[0].contains("stays"),
        "{warnings:?}"
    );
    // The player is left to the session, which holds their last safe position and warns.
    assert!(!world.has::<Teleported>(p));
    assert_eq!(*world.resource::<PlayerStuck>(), PlayerStuck(true));
}

// req: ENG-PHYS-091
#[test]
fn a_stuck_npc_with_a_routine_and_no_navmesh_near_goes_to_its_derived_position() {
    use crate::npc::Detained;
    use crate::npc::tests::Sim;
    use crate::sim::tests::{GUARD, ROLES, region};
    crate::testkit::logs::start();
    let mut s = Sim::with(&region(GUARD, ROLES, ""), |w, b| {
        let mut p = PhysicsWorld::new(Layers::new(), TICK);
        floor(&mut p);
        block(
            &mut p,
            Vec3::new(10.0, -0.1, -10.0),
            Vec3::new(22.0, 10.0, 10.0),
        );
        register_physics(w, b, p);
    });
    // Asleep in its bed at the origin, near the player.
    s.set_time(5, 0);
    s.f.update(0.0);
    s.f.settle();
    s.player(Vec3::new(0.0, SKIN, 10.0));
    s.ticks(120);
    let id = crate::ids::placed_id("home", "g");
    let e = s.live(id);
    assert!(s.f.world.has::<FullySimulated>(e));
    assert_eq!(s.at(id), Vec3::ZERO);
    // Detained, so its routine doesn't walk it, and put 5 m inside the wall.
    s.f.world.insert(e, Detained);
    s.f.world
        .teleport(e, Transform::from_translation(Vec3::new(15.0, SKIN, 0.0)));
    s.f.world.remove::<Teleported>(e);
    let s = std::cell::RefCell::new(s);
    until_stuck(&mut || s.borrow_mut().tick(), &|| {
        s.borrow().f.world.has::<Teleported>(e)
    });
    let s = s.into_inner();
    assert!(s.f.world.has::<Teleported>(e));
    assert!(s.at(id).distance(Vec3::ZERO) < 1.0e-3, "at {}", s.at(id));
    let warnings = stuck_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains(&format!("NPC {id:#x} ")) && warnings[0].contains("routine"),
        "{warnings:?}"
    );
}

#[test]
fn a_movement_table_of_a_character_entry_sets_its_capsule() {
    use crate::npc::tests::Sim;
    use crate::sim::tests::{GUARD, ROLES, region};
    let guard = GUARD.replace(
        "body = \"bodies/guard\"\n",
        "body = \"bodies/guard\"\nmovement = { radius = 0.5 }\n",
    );
    let mut s = Sim::with(&region(&guard, ROLES, ""), |w, b| {
        let mut p = PhysicsWorld::new(Layers::new(), TICK);
        floor(&mut p);
        register_physics(w, b, p);
    });
    s.set_time(5, 0);
    s.f.update(0.0);
    s.f.settle();
    let player = s.player(Vec3::new(0.0, SKIN, 10.0));
    s.ticks(120);
    let id = crate::ids::placed_id("home", "g");
    let guard = s.live(id);
    let physics = s.f.world.resource::<Physics>();
    let filter = || mudwright_physics::QueryFilter::layers(Layer::CHARACTER.mask());
    let probe = mudwright_physics::QueryShape::Sphere { radius: 0.01 };
    // A point 0.45 m from each capsule's axis, at its middle.
    let near = |e: Entity| {
        let p = physics.world.pose(physics.capsule(e).unwrap()).unwrap();
        let at = p.position + Vec3::new(0.45, 0.9, 0.0);
        !physics
            .world
            .overlap(probe, Pose::at(at), filter())
            .is_empty()
    };
    assert!(near(guard), "the guard's capsule is 0.5 m wide");
    assert!(!near(player), "the player's has the default 0.3 m");
}

mod budget;
