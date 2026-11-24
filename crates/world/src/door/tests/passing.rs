//! NPCs passing doors over the navmesh: a 1.6 m door in a wall that splits the floor in two.

use mudwright_assets::step2;
use mudwright_physics::{NavAgent, NavState, TileCoord};

use super::*;
use crate::npc::{FullySimulated, Npc, SimSettings};
use crate::physics::{NavTarget, step_navigation};
use crate::stream::Slice;

/// The opening of the NPC tests' door: a 1 m one has no navmesh through it for the default
/// agent.
pub(super) const WIDE: f32 = 1.6;
const SOUTH: Vec3 = Vec3::new(0.8, 0.0, -5.0);
const NORTH: Vec3 = Vec3::new(0.8, 0.0, 5.0);
const CENTER: Vec3 = Vec3::new(0.8, 0.0, 0.0);
/// The default capsule's radius.
const RADIUS: f32 = 0.3;
/// Half the doorway's depth: half the 0.2 m opening, and the margin.
const DEPTH: f32 = 0.6;

fn wide_door(state: &str, locked: bool) -> String {
    format!(
        "{{ id = \"door\", position = [0, 0, 0], components = {{ door = {{ state = \"{state}\", locked = {locked}, opening_center = [0.8, 1, 0], opening_size = [1.6, 2, 0.2], open_rotation = {QUARTER} }} }} }}"
    )
}

/// Whether a capsule standing at `p` overlaps the doorway.
fn in_doorway(p: Vec3) -> bool {
    p.z.abs() < DEPTH + RADIUS && p.x > -0.5 - RADIUS && p.x < WIDE + 0.5 + RADIUS
}

fn flat(a: Vec3, b: Vec3) -> f32 {
    (a.x - b.x).hypot(a.z - b.z)
}

impl Sim {
    fn walled(door: &str, game: Game) -> Self {
        Self::build(&yard(&[door.to_owned()]), game, true, None)
    }

    /// A tick, which gives the navmesh the doorway, then the tiles around the door, built as
    /// frame step 2 would before the scene's next tick.
    fn navmesh(&mut self) {
        self.tick();
        let mut p = self.f.world.resource_mut::<Physics>();
        for (x, z) in [(-1, -1), (-1, 0), (0, -1), (0, 0)] {
            let input = p.world.tile_input(TileCoord { x, z }, NavAgent::default());
            p.world.insert_tile(input.build().unwrap()).unwrap();
        }
    }

    /// A fully simulated NPC at `at`, walking to `target`.
    fn npc(&mut self, id: u64, at: Vec3, target: Vec3) -> Entity {
        let w = &mut self.f.world;
        let e = w.spawn();
        w.insert(e, Persistent(id));
        w.insert(e, Transform::from_translation(at));
        w.insert(e, Npc);
        w.insert(e, FullySimulated);
        w.insert(e, NavTarget(target));
        e
    }

    fn nav_state(&self, e: Entity) -> Option<NavState> {
        self.f.world.resource::<Physics>().nav_state(e)
    }

    /// The requests since the last call: open or not, and who sent it.
    fn requests(&mut self) -> Vec<(bool, Option<Entity>)> {
        let seen = std::mem::take(&mut self.f.world.resource_mut::<Seen>().requests);
        seen.into_iter().map(|r| (r.open, r.requester)).collect()
    }

    /// Ticks until `e` arrives, asserting the door is Open whenever a capsule of `watched` is
    /// in the doorway; at most `seconds`.
    fn walk_watching(&mut self, e: Entity, watched: &[Entity], seconds: usize) {
        for _ in 0..seconds * 60 {
            self.tick();
            for &w in watched {
                let p = self.at(w);
                if in_doorway(p) {
                    assert_eq!(self.state(), DoorState::Open, "{w:?} in the doorway at {p}");
                }
            }
            if self.nav_state(e) == Some(NavState::Arrived) {
                return;
            }
        }
        panic!("never arrived: {:?} at {}", self.nav_state(e), self.at(e));
    }
}

// req: ENG-PHYS-025
#[test]
fn a_lone_npc_opens_a_closed_door_before_its_doorway_and_closes_it_once_clear() {
    let mut s = Sim::walled(&wide_door("closed", false), Game::Snaps);
    s.navmesh();
    let n = s.npc(10, SOUTH, NORTH);
    let mut cleared = None;
    let mut closed = None;
    for t in 0..12 * 60 {
        s.tick();
        let p = s.at(n);
        if in_doorway(p) {
            assert_eq!(s.state(), DoorState::Open, "in the doorway at {p}");
        }
        if cleared.is_none() && p.z >= DEPTH + RADIUS {
            cleared = Some(t);
        }
        if cleared.is_some() && closed.is_none() && s.state() == DoorState::Closed {
            closed = Some(t);
        }
    }
    assert_eq!(s.nav_state(n), Some(NavState::Arrived));
    assert_eq!(s.requests(), [(true, Some(n)), (false, Some(n))]);
    let after = closed.unwrap() - cleared.unwrap();
    assert!(after <= 5, "closed {after} ticks after the doorway cleared");
    // A door it found open is left open.
    let mut s = Sim::walled(&wide_door("open", false), Game::Snaps);
    s.navmesh();
    let n = s.npc(10, SOUTH, NORTH);
    s.walk_watching(n, &[n], 12);
    s.ticks(60);
    assert_eq!(s.requests(), []);
    assert_eq!(s.state(), DoorState::Open);
}

// req: ENG-PHYS-075
#[test]
fn two_npcs_1_s_apart_cause_one_open_request_and_the_door_never_closes_on_the_second() {
    let mut s = Sim::walled(&wide_door("closed", false), Game::Snaps);
    s.navmesh();
    let a = s.npc(10, SOUTH, Vec3::new(0.8, 0.0, 6.0));
    // 1 s behind, at the walking speed of 1.4 m/s.
    let b = s.npc(11, SOUTH - Vec3::Z * 1.4, Vec3::new(0.8, 0.0, 4.5));
    let mut opened = false;
    for _ in 0..15 * 60 {
        s.tick();
        let (pa, pb) = (s.at(a), s.at(b));
        let state = s.state();
        opened |= state == DoorState::Open;
        for p in [pa, pb] {
            if in_doorway(p) {
                assert_eq!(state, DoorState::Open, "a capsule in the doorway at {p}");
            }
        }
        // b's path crosses the doorway until it is through it.
        if opened && pb.z < DEPTH && flat(pb, CENTER) <= CLOSE_CLEARANCE {
            assert_eq!(state, DoorState::Open, "b at {pb}");
        }
    }
    assert_eq!(s.nav_state(a), Some(NavState::Arrived));
    assert_eq!(s.nav_state(b), Some(NavState::Arrived));
    let requests = s.requests();
    let open: Vec<_> = requests.iter().filter(|r| r.0).collect();
    assert_eq!(open, [&(true, Some(a))], "{requests:?}");

    // One arriving while the door is Closing reverses it with its open request, and passes.
    let mut s = Sim::walled(&wide_door("open", false), Game::Reports(30));
    s.navmesh();
    let n = s.npc(10, Vec3::new(0.8, 0.0, -4.0), NORTH);
    while s.at(n).z < -2.2 {
        s.tick();
    }
    s.request(false, None);
    s.tick();
    assert_eq!(s.state(), DoorState::Closing);
    s.walk_watching(n, &[n], 12);
    assert_eq!(s.requests()[..2], [(false, None), (true, Some(n))]);
    assert_eq!(s.swings()[..2], [false, true]);
}

// req: ENG-PHYS-057, ENG-SIM-033
#[test]
fn a_door_locked_with_an_npc_in_its_doorway_lets_a_second_pass_and_then_locks_out_a_third() {
    let mut s = Sim::walled(&wide_door("closed", false), Game::Snaps);
    s.navmesh();
    let a = s.npc(10, SOUTH, Vec3::new(0.8, 0.0, 6.0));
    let b = s.npc(11, SOUTH - Vec3::Z * 2.0, Vec3::new(0.8, 0.0, 4.0));
    let mut locked = false;
    for _ in 0..15 * 60 {
        s.tick();
        if !locked && in_doorway(s.at(a)) {
            s.set_locked(true);
            locked = true;
        }
        for p in [s.at(a), s.at(b)] {
            if in_doorway(p) {
                assert_eq!(
                    s.state(),
                    DoorState::Open,
                    "a capsule in the doorway at {p}"
                );
            }
        }
    }
    assert!(locked);
    assert_eq!(s.nav_state(a), Some(NavState::Arrived));
    assert_eq!(s.nav_state(b), Some(NavState::Arrived));
    // a closed it once the doorway was clear, and it is locked now.
    assert_eq!(s.requests(), [(true, Some(a)), (false, Some(a))]);
    s.assert_at_rest(false);
    assert!(
        s.f.world
            .get::<Door>(s.door())
            .unwrap()
            .effectively_locked()
    );

    // The third finds no way but the locked door: it stops within 2 m of the door without
    // asking it to open.
    let c = s.npc(12, SOUTH, Vec3::new(0.8, 0.0, 3.0));
    let mut north = f32::MIN;
    for _ in 0..10 * 60 {
        s.tick();
        north = north.max(s.at(c).z);
    }
    assert!(north < -0.1, "passed the door: {north}");
    assert_eq!(s.nav_state(c), Some(NavState::Waiting));
    assert!(flat(s.at(c), CENTER) <= 2.0, "waits at {}", s.at(c));
    assert_eq!(s.requests(), []);
    assert_eq!(s.locked_events(), []);
}

// req: ENG-PHYS-063
#[test]
fn an_npc_waiting_at_a_door_saved_in_a_swing_walks_on_within_1_s_of_the_load() {
    // Saved Opening, and loaded in the same game; saved Closing, and loaded in a game that
    // doesn't animate doors, so the NPC's open request opens it at once.
    for (from, open, game) in [("closed", true, Game::Never), ("open", false, Game::Snaps)] {
        let content = yard(&[wide_door(from, false)]);
        let mut s = Sim::build(&content, Game::Never, true, None);
        s.player(Vec3::new(10.0, 0.0, -10.0));
        s.navmesh();
        s.request(open, None);
        s.ticks(10);
        let mut l = s.round_trip_as(&content, game);
        // An NPC waits outside the doorway, as it would have before the save.
        let n = l.npc(10, Vec3::new(0.8, 0.0, -1.0), NORTH);
        // The load's first tick, then the rest of 1 s.
        l.navmesh();
        let at_rest = if open {
            DoorState::Open
        } else {
            DoorState::Closed
        };
        assert_eq!(l.state(), at_rest);
        let mut entered = None;
        for t in 1..60 {
            l.tick();
            if entered.is_none() && in_doorway(l.at(n)) {
                entered = Some(t);
            }
        }
        assert!(entered.is_some(), "{from}: still at {}", l.at(n));
        l.walk_watching(n, &[n], 10);
    }
}

// req: ENG-PHYS-064
#[test]
fn an_npc_whose_door_swing_is_never_reported_walks_through_once_the_engine_completes_it() {
    logs::start();
    let mut s = Sim::walled(&wide_door("closed", false), Game::Never);
    s.navmesh();
    let n = s.npc(10, SOUTH, NORTH);
    while s.state() == DoorState::Closed {
        s.tick();
    }
    // Opening: the NPC that asked waits outside the doorway for 3 s.
    for _ in 0..179 {
        s.tick();
        assert_eq!(s.state(), DoorState::Opening);
        assert!(!in_doorway(s.at(n)), "at {}", s.at(n));
    }
    s.tick();
    s.assert_at_rest(true);
    let warnings = logs::at(log::Level::Warn);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let id = placed_id("yard", "door");
    assert!(warnings[0].contains(&format!("{id:#x}")), "{warnings:?}");
    for _ in 0..3 * 60 {
        s.tick();
        if s.at(n).z > DEPTH + RADIUS {
            return;
        }
    }
    panic!("never walked through: at {}", s.at(n));
}

// req: ENG-PHYS-026
#[test]
fn locking_and_unlocking_a_door_100_times_starts_no_tile_build_and_paths_follow_it() {
    let mut s = Sim::walled(&wide_door("closed", false), Game::Snaps);
    s.f.world.insert_resource(SimSettings {
        radius: 0.0,
        ..SimSettings::default()
    });
    s.player(Vec3::new(0.8, 0.0, -3.0));
    s.tick();
    // Frame step 2 builds the tiles around the player, with the doorway marked.
    let frame = |s: &mut Sim| {
        step2(&mut s.f.pool, &mut s.f.assets);
        step_navigation(
            &mut s.f.world,
            &s.f.streaming,
            &mut s.f.pool,
            Slice::Unlimited,
        );
    };
    let settle = |s: &mut Sim| {
        for _ in 0..10_000 {
            frame(s);
            let p = s.f.world.resource::<Physics>();
            if p.nav.building() == 0 && p.nav.is_current() {
                return;
            }
            drop(p);
            if s.f.pool.pending() > 0 {
                s.f.pool.wait_for_results(1);
            }
        }
        panic!("tiles never settled");
    };
    settle(&mut s);
    assert_eq!(s.f.world.resource::<Physics>().nav.tiles().count(), 4);
    s.f.world.resource_mut::<Physics>().nav.record_builds();
    let through = |s: &Sim| {
        let mut p = s.f.world.resource_mut::<Physics>();
        p.world.find_path(SOUTH, NORTH).unwrap().complete
    };
    assert!(through(&s));
    for _ in 0..100 {
        s.set_locked(true);
        s.tick();
        assert!(!through(&s), "locked: no way north");
        frame(&mut s);
        s.set_locked(false);
        s.tick();
        assert!(through(&s), "unlocked: through the door");
        frame(&mut s);
    }
    settle(&mut s);
    let builds = s.f.world.resource_mut::<Physics>().nav.take_builds();
    assert!(builds.is_empty(), "{builds:?}");
}
