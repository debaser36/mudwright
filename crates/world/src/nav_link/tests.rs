//! NPCs crossing navigation links: a ledge 3 m high with a long ramp down its north side, a
//! one-way jump link down its east edge, and a one-way ladder link of the test game's kind up
//! the same edge.

use std::sync::Arc;

use mudwright_assets::AssetId;
use mudwright_core::math::Quat;
use mudwright_ecs::{Context, Phase, Schedule, ScheduleBuilder};
use mudwright_physics::{
    BodyDesc, BodyKind, Layer, Layers, NavAgent, NavState, Owner, PhysicsWorld, Pose, Shape,
    TileCoord,
};

use super::*;
use crate::access::lend;
use crate::ids::placed_id;
use crate::npc::{FullySimulated, Npc};
use crate::physics::{NavTarget, SYNC_IN, register_physics};
use crate::stream::Persistent;
use crate::testkit::{Fixture, place};

const TICK: f32 = 1.0 / 60.0;
/// The ledge's top.
const HIGH: f32 = 3.0;
/// The ramp's side of the ledge: a walked path north of this used the ramp.
const RAMP_Z: f32 = 19.0;
const TOP: Vec3 = Vec3::new(6.0, HIGH, 10.0);
const BOTTOM: Vec3 = Vec3::new(20.0, 0.0, 10.0);
/// The test game's climbing speed, in m/s.
const CLIMB: f32 = 1.0;

/// The jump link down the ledge's east edge at z 10, and the ladder up it at z 4.
fn links() -> String {
    let jump = "{ id = \"drop\", position = [11.8, 3, 10], components = { nav_link = { end = [1.7, -3, 0], kind = \"jump\", bidirectional = false } } }";
    let ladder = "{ id = \"ladder\", position = [12.5, 0, 4], components = { nav_link = { end = [-0.8, 3, 0], kind = \"ladder\", bidirectional = false } } }";
    place("yard", 0.0, "", &format!("{jump}, {ladder}"), "tex/shared")
}

fn scenery(item: u32) -> Owner {
    Owner::Scenery {
        area: Arc::from("test"),
        item,
        asset: AssetId::of("cliff.glb"),
    }
}

fn add(w: &mut PhysicsWorld, item: u32, pose: Pose, half_extents: Vec3) {
    let shape = Shape::Box { half_extents };
    let desc = BodyDesc::new(BodyKind::Static, pose, shape, Layer::WORLD, scenery(item));
    w.add_body(desc).unwrap();
}

/// Ground at height 0; the ledge over x -5–12, z 0–20; and a ramp 6 m wide from the ledge's
/// north side at z 20 down to the ground at z 27.
fn cliffs(w: &mut PhysicsWorld) {
    add(
        w,
        0,
        Pose::at(Vec3::new(0.0, -0.1, 0.0)),
        Vec3::new(30.0, 0.1, 30.0),
    );
    add(
        w,
        1,
        Pose::at(Vec3::new(3.5, 1.5, 10.0)),
        Vec3::new(8.5, 1.5, 10.0),
    );
    let angle = HIGH.atan2(7.0);
    let rotation = Quat::from_rotation_x(angle);
    let thick = 0.25;
    let top_center = Vec3::new(5.0, HIGH * 0.5, 23.5);
    let pose = Pose {
        position: top_center - rotation * Vec3::Y * thick,
        rotation,
    };
    add(w, 2, pose, Vec3::new(3.0, thick, 4.1));
}

/// What the test game's climbing system saw and did.
#[derive(Default)]
struct Climbs {
    /// The position it moved each climber to, by tick.
    moves: Vec<(Entity, Vec3)>,
}

/// The test game's ladder movement, before the physics steps: straight up from where the
/// crossing starts to the height of the ladder's end, then across to the end, at 1 m/s; once
/// there, it reports the crossing done.
fn climb(world: &mut World, _: &mut Context<'_>) {
    let climbers: Vec<(Entity, CrossingLink, Vec3)> = world
        .query::<(Entity, &CrossingLink, &Transform)>()
        .filter(|(_, c, _)| c.kind == "ladder")
        .map(|(e, c, t)| (e, c.clone(), t.translation))
        .collect();
    for (e, c, at) in climbers {
        let step = CLIMB * TICK;
        let next = if at.y < c.to.y {
            Vec3::new(at.x, (at.y + step).min(c.to.y), at.z)
        } else {
            let way = Vec3::new(c.to.x - at.x, 0.0, c.to.z - at.z);
            at + way.clamp_length_max(step)
        };
        world.get_mut::<Transform>(e).unwrap().translation = next;
        world.resource_mut::<Climbs>().moves.push((e, next));
        if next.distance(c.to) < 1.0e-4 {
            world.send_event(LinkCrossed { entity: e });
        }
    }
}

struct Sim {
    f: Fixture,
    schedule: Schedule,
}

impl Sim {
    /// The yard over the cliffs, with the test game's ladder kind and movement; the tiles
    /// around the ledge are built after a first tick, which gives the navmesh the links.
    fn new() -> Self {
        let mut b = ScheduleBuilder::new();
        let mut f = Fixture::new_with(&links(), |w| {
            assert!(register_link_kind(w, "ladder"));
            assert!(!register_link_kind(w, JUMP_LINK));
            w.insert_resource(Climbs::default());
            b.add(Phase::Tick, "climb", climb).before(SYNC_IN);
            let mut p = PhysicsWorld::new(Layers::new(), TICK);
            cliffs(&mut p);
            register_physics(w, &mut b, p);
        });
        let schedule = b.build(&mut f.world);
        f.update(0.0);
        f.settle();
        let mut s = Sim { f, schedule };
        s.tick();
        s.build_tiles();
        s
    }

    /// Builds the tiles around the ledge, as frame step 2 would.
    fn build_tiles(&mut self) {
        let mut p = self.f.world.resource_mut::<Physics>();
        for x in -1..=0 {
            for z in -1..=1 {
                let input = p.world.tile_input(TileCoord { x, z }, NavAgent::default());
                p.world.insert_tile(input.build().unwrap()).unwrap();
            }
        }
    }

    fn tick(&mut self) {
        let schedule = &mut self.schedule;
        lend(&mut self.f.world, &mut self.f.streaming, |w| {
            for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
                schedule.run_phase(w, phase);
            }
        });
    }

    fn link(&self, id: &str) -> Entity {
        self.f.streaming.entities[&placed_id("yard", id)]
    }

    /// A fully simulated NPC at `at`, walking to `target`.
    fn npc(&mut self, at: Vec3, target: Vec3) -> Entity {
        let w = &mut self.f.world;
        let e = w.spawn();
        w.insert(e, Persistent(10));
        w.insert(e, Transform::from_translation(at + Vec3::Y * 0.01));
        w.insert(e, Npc);
        w.insert(e, FullySimulated);
        w.insert(e, NavTarget(target));
        e
    }

    fn at(&self, e: Entity) -> Vec3 {
        self.f.world.get::<Transform>(e).unwrap().translation
    }

    fn nav_state(&self, e: Entity) -> Option<NavState> {
        self.f.world.resource::<Physics>().nav_state(e)
    }

    /// Ticks until `e` arrives, at most 60 s, asserting it never walks the ramp; returns
    /// the crossing it had and where it stood on each tick of it.
    fn walk(&mut self, e: Entity) -> (CrossingLink, Vec<Vec3>) {
        let mut crossing: Option<CrossingLink> = None;
        let mut during = Vec::new();
        for _ in 0..60 * 60 {
            self.tick();
            let p = self.at(e);
            assert!(p.z < RAMP_Z, "on the ramp at {p}");
            if let Some(c) = self.f.world.get::<CrossingLink>(e) {
                assert_eq!(self.nav_state(e), Some(NavState::CrossingLink));
                crossing.get_or_insert_with(|| c.clone());
                during.push(p);
            }
            if self.nav_state(e) == Some(NavState::Arrived) {
                let c = crossing.expect("crossed a link");
                return (c, during);
            }
        }
        panic!("never arrived: {:?} at {}", self.nav_state(e), self.at(e));
    }

    /// The length of the complete path from `from` to `to`, if there is one.
    fn path_length(&self, from: Vec3, to: Vec3) -> Option<f32> {
        let mut p = self.f.world.resource_mut::<Physics>();
        let path = p.world.find_path(from, to).filter(|p| p.complete)?;
        Some(path.points.windows(2).map(|w| w[0].distance(w[1])).sum())
    }
}

fn flat(a: Vec3, b: Vec3) -> f32 {
    (a.x - b.x).hypot(a.z - b.z)
}

// req: ENG-PHYS-027
#[test]
fn an_npc_whose_shortest_path_uses_a_jump_link_down_a_3_m_ledge_jumps_down_it() {
    let mut s = Sim::new();
    let via_link = s.path_length(TOP, BOTTOM).unwrap();
    let n = s.npc(TOP, BOTTOM);
    let (c, during) = s.walk(n);
    assert_eq!(c.link, s.link("drop"));
    assert_eq!(c.kind, JUMP_LINK);
    // It rose above the ledge before it fell, and landed at the link's end.
    let highest = during.iter().map(|p| p.y).fold(f32::MIN, f32::max);
    assert!(highest > HIGH + 0.5, "highest {highest}");
    let landed = *during.last().unwrap();
    assert!(
        flat(landed, c.to) < 0.3 && landed.y < 0.1,
        "landed at {landed}"
    );
    assert!(s.f.world.get::<CrossingLink>(n).is_none());
    assert!(flat(s.at(n), BOTTOM) <= ARRIVAL_DISTANCE);
    // Without the link, the way down is the ramp, which is longer.
    let drop = s.link("drop");
    s.f.world
        .resource_mut::<Physics>()
        .world
        .set_nav_link(drop.to_bits(), None);
    s.build_tiles();
    let via_ramp = s.path_length(TOP, BOTTOM).expect("the ramp leads down");
    assert!(
        via_ramp > via_link + 10.0,
        "{via_ramp} m by the ramp, {via_link} m by the link"
    );
}

// req: ENG-PHYS-027
#[test]
fn a_game_registered_ladder_link_is_crossed_by_the_game_s_movement() {
    let mut s = Sim::new();
    let start = Vec3::new(20.0, 0.0, 4.0);
    let target = Vec3::new(6.0, HIGH, 4.0);
    let n = s.npc(start, target);
    let (c, during) = s.walk(n);
    assert_eq!(c.link, s.link("ladder"));
    assert_eq!(c.kind, "ladder");
    // Each tick of the climb after the one that handed it over, the NPC stood where the game
    // put it: the engine held its capsule, so neither gravity nor its intent moved it.
    let moves: Vec<Vec3> =
        s.f.world
            .resource::<Climbs>()
            .moves
            .iter()
            .filter(|(e, _)| *e == n)
            .map(|(_, p)| *p)
            .collect();
    assert!(
        moves.len() as f32 >= HIGH / (CLIMB * TICK),
        "{} moves",
        moves.len()
    );
    for (seen, moved) in during.iter().skip(1).zip(&moves) {
        assert!(
            seen.distance(*moved) < 1.0e-4,
            "{seen} after the game's {moved}"
        );
    }
    assert!(during.windows(2).all(|w| w[1].y >= w[0].y));
    assert!(s.f.world.get::<CrossingLink>(n).is_none());
    let end = s.at(n);
    assert!(
        flat(end, target) <= ARRIVAL_DISTANCE && (end.y - HIGH).abs() < 0.1,
        "{end}"
    );
}
