use std::sync::Arc;

use mudwright_assets::AssetId;
use mudwright_ecs::{Phase, Schedule, ScheduleBuilder};
use mudwright_physics::{Layers, MovementIntent, Shape};

use super::*;
use crate::access::lend;
use crate::ids::placed_id;
use crate::physics::{DynamicBody, SYNC_IN, register_physics};
use crate::state::{WorldState, capture, decode_body, encode_body, install, schema_of};
use crate::testkit::*;

const TICK: f32 = 1.0 / 60.0;
const PLAYER: u64 = 1;
/// A quarter turn about Y, as content writes it: x, y, z, w.
const QUARTER: &str = "[0, 0.70710677, 0, 0.70710677]";

/// The test door, standing at the origin: a 1 × 2 m leaf hinged at its left edge, whose
/// opening runs from x 0 to 1 and which swings a quarter turn about its hinge, toward -z.
fn door_entry(state: &str, locked: bool) -> String {
    format!(
        "{{ id = \"door\", position = [0, 0, 0], components = {{ door = {{ state = \"{state}\", locked = {locked}, opening_center = [0.5, 1, 0], opening_size = [1, 2, 0.2], open_rotation = {QUARTER} }} }} }}"
    )
}

/// The door leaf's collision: a `width` × 2 × 0.1 m box beside the hinge.
fn leaf(width: f32) -> BodyCollision {
    let parts = vec![(
        Pose::at(Vec3::new(width * 0.5, 1.0, 0.0)),
        Shape::Box {
            half_extents: Vec3::new(width * 0.5, 1.0, 0.05),
        },
    )];
    BodyCollision {
        asset: AssetId::of("models/door#collision"),
        parts: parts.into(),
        surface: None,
    }
}

/// A static floor whose top is at height 0.
fn floor(w: &mut PhysicsWorld) {
    let owner = Owner::Scenery {
        area: Arc::from("test"),
        item: 0,
        asset: AssetId::of("floor.glb"),
    };
    let shape = Shape::Box {
        half_extents: Vec3::new(30.0, 0.1, 30.0),
    };
    w.add_body(BodyDesc::new(
        BodyKind::Static,
        Pose::at(Vec3::new(0.0, -0.1, 0.0)),
        shape,
        Layer::WORLD,
        owner,
    ))
    .unwrap();
}

/// How the test game handles swings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Game {
    /// It doesn't animate doors.
    Snaps,
    /// It animates doors and reports each swing done this many ticks after it starts.
    Reports(u32),
    /// It animates doors and never reports.
    Never,
}

/// The test game's swings in progress, and the door events it saw.
#[derive(Default)]
struct Seen {
    swinging: BTreeMap<Entity, (bool, u32)>,
    swings: Vec<DoorSwing>,
    locked: Vec<DoorLocked>,
    requests: Vec<DoorRequest>,
}

/// A static wall 3 m high and 0.2 m thick, along X at z 0, from x -30 to 0 and from `gap`
/// to 30: the floor's two halves meet only in the gap.
fn wall(w: &mut PhysicsWorld, gap: f32) {
    for (x0, x1) in [(-30.0, 0.0), (gap, 30.0)] {
        let owner = Owner::Scenery {
            area: Arc::from("test"),
            item: 1,
            asset: AssetId::of("wall.glb"),
        };
        let shape = Shape::Box {
            half_extents: Vec3::new((x1 - x0) * 0.5, 1.5, 0.1),
        };
        let at = Pose::at(Vec3::new((x0 + x1) * 0.5, 1.5, 0.0));
        let desc = BodyDesc::new(BodyKind::Static, at, shape, Layer::WORLD, owner);
        w.add_body(desc).unwrap();
    }
}

/// A world with the test content, physics over a floor, and the test game, loaded around the
/// origin; with `state`, loaded from that save. A walled one has a wall with a gap as wide as
/// the door's opening.
struct Sim {
    f: Fixture,
    schedule: Schedule,
    game: Game,
    walled: bool,
}

impl Sim {
    fn new(content: &str, game: Game) -> Self {
        Self::build(content, game, false, None)
    }

    fn build(content: &str, game: Game, walled: bool, state: Option<&WorldState>) -> Self {
        let mut b = ScheduleBuilder::new();
        let mut f = Fixture::new_with(content, |w| {
            w.insert_resource(Seen::default());
            if game != Game::Snaps {
                w.insert_resource(AnimatedDoors);
            }
            if let Game::Reports(after) = game {
                b.add(Phase::Tick, "animate_doors", move |world, cx| {
                    animate(world, cx, after);
                });
            }
            let mut p = PhysicsWorld::new(Layers::new(), TICK);
            floor(&mut p);
            if walled {
                wall(&mut p, passing::WIDE);
            }
            register_physics(w, &mut b, p);
            b.add(Phase::Tick, "door_events", |world, cx| {
                let swings: Vec<DoorSwing> = cx.read_events(world).iter().copied().collect();
                let locked: Vec<DoorLocked> = cx.read_events(world).iter().copied().collect();
                let requests: Vec<DoorRequest> = cx.read_events(world).iter().copied().collect();
                let mut seen = world.resource_mut::<Seen>();
                seen.swings.extend(swings);
                seen.locked.extend(locked);
                seen.requests.extend(requests);
            })
            .after(SYNC_IN);
        });
        let schedule = b.build(&mut f.world);
        if let Some(state) = state {
            let table = f.tables["vale"].clone();
            let warnings = install(state, &mut f.world, &mut f.streaming, &table);
            assert!(warnings.is_empty(), "{warnings:?}");
        }
        f.update(0.0);
        f.settle();
        let mut s = Self {
            f,
            schedule,
            game,
            walled,
        };
        let door = s.door();
        let width = s.f.world.get::<Door>(door).unwrap().opening_size.x;
        s.f.world.insert(door, leaf(width));
        s
    }

    fn tick(&mut self) {
        let schedule = &mut self.schedule;
        lend(&mut self.f.world, &mut self.f.streaming, |w| {
            for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
                schedule.run_phase(w, phase);
            }
        });
    }

    fn ticks(&mut self, n: usize) {
        for _ in 0..n {
            self.tick();
        }
    }

    fn door(&self) -> Entity {
        self.f.streaming.entities[&placed_id("yard", "door")]
    }

    fn state(&self) -> DoorState {
        self.f.world.get::<Door>(self.door()).unwrap().state()
    }

    fn set_locked(&mut self, locked: bool) {
        let door = self.door();
        self.f.world.get_mut::<Door>(door).unwrap().locked = locked;
    }

    fn request(&mut self, open: bool, requester: Option<Entity>) {
        let door = self.door();
        self.f.world.send_event(DoorRequest {
            door,
            requester,
            open,
        });
    }

    /// The swing events since the last call: true toward open.
    fn swings(&mut self) -> Vec<bool> {
        let seen = std::mem::take(&mut self.f.world.resource_mut::<Seen>().swings);
        seen.into_iter().map(|s| s.opening).collect()
    }

    fn locked_events(&mut self) -> Vec<DoorLocked> {
        std::mem::take(&mut self.f.world.resource_mut::<Seen>().locked)
    }

    /// The door's transform and its body's pose.
    fn poses(&self) -> (Transform, Pose) {
        let door = self.door();
        let t = *self.f.world.get::<Transform>(door).unwrap();
        let physics = self.f.world.resource::<Physics>();
        let body = physics.door_body(door).expect("the door has a body");
        (t, physics.world.pose(body).unwrap())
    }

    /// Asserts the door, its transform, and its body are at rest open or closed.
    fn assert_at_rest(&self, open: bool) {
        let want = if open {
            DoorState::Open
        } else {
            DoorState::Closed
        };
        assert_eq!(self.state(), want);
        let door = self.door();
        let target = swing_target(&self.f.world, door, open).unwrap();
        let (t, body) = self.poses();
        assert_eq!(t, target);
        assert!(
            body.position.distance(target.translation) < 1.0e-4,
            "{body:?}"
        );
        assert!(
            body.rotation.angle_between(target.rotation) < 1.0e-3,
            "{body:?}"
        );
    }

    fn player(&mut self, at: Vec3) -> Entity {
        let t = Transform::from_translation(at);
        self.f.streaming.spawn_player(&mut self.f.world, PLAYER, t)
    }

    /// Walks `e` along z at 4 m/s for `ticks` ticks, then stops it.
    fn walk(&mut self, e: Entity, ticks: usize) {
        let walk = MovementIntent {
            velocity: Vec3::new(0.0, 0.0, 4.0),
            ..MovementIntent::default()
        };
        self.f.world.insert(e, walk);
        self.ticks(ticks);
        self.f.world.insert(e, MovementIntent::default());
    }

    fn at(&self, e: Entity) -> Vec3 {
        self.f.world.get::<Transform>(e).unwrap().translation
    }

    /// Saves the world, and loads the save into a new world of `content`.
    fn round_trip(&self, content: &str) -> Self {
        self.round_trip_as(content, self.game)
    }

    /// Saves the world, and loads the save into a new world of `content` and `game`.
    fn round_trip_as(&self, content: &str, game: Game) -> Self {
        let schema = schema_of(&self.f.world);
        let state = capture(&self.f.world, &self.f.streaming, "vale", PLAYER + 1);
        let decoded = decode_body(&encode_body(&state, &schema).unwrap(), &schema).unwrap();
        Self::build(content, game, self.walled, Some(&decoded))
    }
}

/// The test game's door animation: each swing ends `after` ticks after it starts, when the
/// game puts the door at the swing's end and reports it done.
fn animate(world: &mut World, cx: &mut Context<'_>, after: u32) {
    let started: Vec<DoorSwing> = cx.read_events(world).iter().copied().collect();
    let mut seen = world.resource_mut::<Seen>();
    for s in started {
        seen.swinging.insert(s.door, (s.opening, after));
    }
    let mut done = Vec::new();
    for (&door, (opening, left)) in &mut seen.swinging {
        *left = left.saturating_sub(1);
        if *left == 0 {
            done.push(DoorSwingDone {
                door,
                opening: *opening,
            });
        }
    }
    for d in &done {
        seen.swinging.remove(&d.door);
    }
    drop(seen);
    for d in done {
        if let Some(target) = swing_target(world, d.door, d.opening) {
            world.insert(d.door, target);
        }
        world.send_event(d);
    }
}

/// The place `yard` holding `entities`.
fn yard(entities: &[String]) -> String {
    place("yard", 0.0, "", &entities.join(", "), "tex/shared")
}

// req: ENG-PHYS-090
#[test]
fn the_player_s_open_request_to_a_closed_locked_door_is_rejected_with_one_door_locked_event() {
    let mut s = Sim::new(&yard(&[door_entry("closed", true)]), Game::Snaps);
    let p = s.player(Vec3::new(0.5, 0.0, -2.0));
    s.ticks(3);
    s.request(true, Some(p));
    s.ticks(3);
    s.assert_at_rest(false);
    let door = s.door();
    assert_eq!(
        s.locked_events(),
        [DoorLocked {
            door,
            requester: Some(p)
        }]
    );
    assert!(s.swings().is_empty(), "a rejected request swings nothing");
    // Unlocked, the same request opens it with a swing event.
    s.set_locked(false);
    s.request(true, Some(p));
    s.tick();
    s.assert_at_rest(true);
    assert_eq!(s.swings(), [true]);
    assert_eq!(s.locked_events(), []);
}

// req: ENG-PHYS-058
#[test]
fn a_door_told_to_close_with_a_barrel_in_its_doorway_goes_back_to_opening_and_ends_open() {
    for game in [Game::Snaps, Game::Reports(20)] {
        let mut s = Sim::new(&yard(&[door_entry("open", false)]), game);
        s.tick();
        s.assert_at_rest(true);
        let barrel = s.f.world.spawn();
        s.f.world.insert(barrel, Persistent(0x30));
        s.f.world.insert(
            barrel,
            Transform::from_translation(Vec3::new(0.5, 0.25, 0.0)),
        );
        s.f.world.insert(barrel, DynamicBody {});
        let half = Vec3::splat(0.25);
        let parts = vec![(Pose::IDENTITY, Shape::Box { half_extents: half })];
        s.f.world.insert(
            barrel,
            BodyCollision {
                asset: AssetId::of("models/barrel#collision"),
                parts: parts.into(),
                surface: None,
            },
        );
        s.ticks(30);
        s.swings();
        s.request(false, None);
        s.tick();
        let mut states = vec![s.state()];
        for _ in 0..40 {
            s.tick();
            states.push(s.state());
            // No collider but the floor's overlaps the barrel, which never moves.
            let physics = s.f.world.resource::<Physics>();
            let at = physics
                .world
                .pose(physics.loose_body(barrel).unwrap())
                .unwrap();
            let inner = QueryShape::Box {
                half_extents: half - Vec3::splat(0.02),
            };
            let hits = physics
                .world
                .overlap(inner, at, QueryFilter::layers(LayerMask::ALL));
            let others: Vec<_> = hits
                .iter()
                .filter(|(b, _)| Some(*b) != physics.loose_body(barrel))
                .collect();
            assert!(others.is_empty(), "{game:?}: {others:?}");
            assert!(
                at.position.distance(Vec3::new(0.5, 0.25, 0.0)) < 0.05,
                "{at:?}"
            );
        }
        s.assert_at_rest(true);
        assert_eq!(s.swings(), [false, true], "{game:?}: closing, then back");
        if game != Game::Snaps {
            assert_eq!(states[0], DoorState::Opening, "{game:?}");
        }
        // With the doorway clear, it closes.
        s.f.world.despawn(barrel);
        s.tick();
        s.request(false, None);
        s.ticks(30);
        s.assert_at_rest(false);
    }
}

// req: ENG-PHYS-056
#[test]
fn a_save_holds_a_door_open_with_its_locked_flag_set_and_it_locks_once_it_next_closes() {
    let content = yard(&[door_entry("closed", false)]);
    let mut s = Sim::new(&content, Game::Snaps);
    s.player(Vec3::new(0.5, 0.0, -5.0));
    s.request(true, None);
    s.tick();
    s.set_locked(true);
    s.tick();
    s.assert_at_rest(true);
    let mut l = s.round_trip(&content);
    l.tick();
    l.assert_at_rest(true);
    assert!(l.f.world.get::<Door>(l.door()).unwrap().locked);
    assert!(
        !l.f.world
            .get::<Door>(l.door())
            .unwrap()
            .effectively_locked()
    );
    l.request(true, None);
    l.tick();
    assert_eq!(l.locked_events(), [], "open: an open request is a no-op");
    l.request(false, None);
    l.tick();
    l.assert_at_rest(false);
    assert!(
        l.f.world
            .get::<Door>(l.door())
            .unwrap()
            .effectively_locked()
    );
    l.request(true, None);
    l.tick();
    l.assert_at_rest(false);
    assert_eq!(l.locked_events().len(), 1);
}

// req: ENG-PHYS-063
#[test]
fn a_door_saved_while_opening_or_closing_loads_in_the_state_it_was_moving_to() {
    for (from, open) in [("closed", true), ("open", false)] {
        let content = yard(&[door_entry(from, false)]);
        let mut s = Sim::new(&content, Game::Never);
        s.player(Vec3::new(0.5, 0.0, -5.0));
        s.tick();
        s.request(open, None);
        s.ticks(10);
        let swinging = if open {
            DoorState::Opening
        } else {
            DoorState::Closing
        };
        assert_eq!(s.state(), swinging);
        let mut l = s.round_trip(&content);
        assert_eq!(l.state(), swinging, "the save holds the swing");
        l.tick();
        l.assert_at_rest(open);
        assert!(l.swings().is_empty(), "loading starts no swing");
        // It stays there.
        l.ticks(200);
        l.assert_at_rest(open);
    }
}

// req: ENG-PHYS-064
#[test]
fn a_swing_never_reported_done_is_completed_after_3_s_with_one_warning_naming_the_door() {
    logs::start();
    let mut s = Sim::new(&yard(&[door_entry("closed", false)]), Game::Never);
    s.tick();
    s.request(true, None);
    s.tick();
    assert_eq!(s.state(), DoorState::Opening);
    assert_eq!(s.swings(), [true]);
    // The game never moves it, so it stays closed while it waits.
    s.ticks(179);
    assert_eq!(s.state(), DoorState::Opening, "within 3 s");
    assert!(logs::at(log::Level::Warn).is_empty());
    s.tick();
    s.assert_at_rest(true);
    let id = placed_id("yard", "door");
    let warnings = logs::at(log::Level::Warn);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains(&format!("{id:#x}")), "{warnings:?}");
    // A game that reports in time gets no warning.
    logs::start();
    let mut s = Sim::new(&yard(&[door_entry("closed", false)]), Game::Reports(60));
    s.tick();
    s.request(true, None);
    s.ticks(61);
    s.assert_at_rest(true);
    assert!(logs::at(log::Level::Warn).is_empty());
}

// req: ENG-PHYS-057
#[test]
fn a_door_locked_while_open_stays_passable_until_it_next_closes() {
    let mut s = Sim::new(&yard(&[door_entry("closed", false)]), Game::Snaps);
    let p = s.player(Vec3::new(0.5, 0.0, -2.0));
    s.ticks(3);
    s.request(true, Some(p));
    s.tick();
    s.assert_at_rest(true);
    // The player steps into the doorway; the flag is set and a close request comes.
    s.walk(p, 30);
    assert!(s.at(p).z.abs() < 0.3, "in the doorway: {}", s.at(p));
    s.set_locked(true);
    s.request(false, None);
    s.tick();
    s.assert_at_rest(true);
    assert!(
        !s.f.world
            .get::<Door>(s.door())
            .unwrap()
            .effectively_locked()
    );
    s.request(true, Some(p));
    s.tick();
    assert_eq!(s.locked_events(), [], "passable while open");
    // The player passes, then the door closes and is locked.
    s.walk(p, 45);
    assert!(s.at(p).z > 2.0, "passed: {}", s.at(p));
    s.request(false, None);
    s.tick();
    s.assert_at_rest(false);
    assert!(
        s.f.world
            .get::<Door>(s.door())
            .unwrap()
            .effectively_locked()
    );
    // Walking back, the player is stopped by the closed door, and can't open it.
    s.request(true, Some(p));
    let back = MovementIntent {
        velocity: Vec3::new(0.0, 0.0, -4.0),
        ..MovementIntent::default()
    };
    s.f.world.insert(p, back);
    s.ticks(60);
    assert!(s.at(p).z > 0.3, "stopped at the door: {}", s.at(p));
    assert_eq!(s.locked_events().len(), 1);
    s.assert_at_rest(false);
}

#[test]
fn a_door_s_body_follows_the_transform_a_game_animates() {
    let mut s = Sim::new(&yard(&[door_entry("closed", false)]), Game::Reports(30));
    s.tick();
    let door = s.door();
    let body = s.f.world.resource::<Physics>().door_body(door).unwrap();
    // A game moving the transform during a swing moves the body with it.
    s.request(true, None);
    s.tick();
    let mid = Transform {
        rotation: Quat::from_rotation_y(0.4),
        ..Transform::IDENTITY
    };
    s.f.world.insert(door, mid);
    s.ticks(2);
    let at = s.f.world.resource::<Physics>().world.pose(body).unwrap();
    assert!(at.rotation.angle_between(mid.rotation) < 1.0e-3, "{at:?}");
    s.ticks(30);
    s.assert_at_rest(true);
}

mod passing;
