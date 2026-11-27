//! Path planning and the crowd (ENG-PHYS, Navmesh tiles and Local avoidance): every character
//! is a crowd agent. One with a navigation target, or stepping aside, gets a path, planned in
//! P2 within the per-tick limit and in persistent-ID order, and the crowd steers it along that
//! path around the others; the rest are obstacles that move by their own intent. One that
//! reaches the start of a navigation link on its path crosses it by the link's movement, which
//! the caller runs, and is an obstacle meanwhile. Blocked characters are resolved in
//! [`blocking`].

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use mudwright_core::math::Vec3;
use mudwright_navigation as recast;
use rapier3d::prelude as rp;

use super::{LinkCrossing, Navmesh, PATH_EXTENTS, TILE_SIZE, TileCoord, mesh_or_new};
use crate::shape::vec3;
use crate::world::{BodyId, PhysicsWorld, body_id, rapier_handle};
use blocking::Aside;

/// The most paths planned in one tick; the rest wait for the next, in persistent-ID order.
pub const PLANS_PER_TICK: usize = 10;

/// How close to its path's end a navigating character stops, in meters.
pub const ARRIVAL_DISTANCE: f32 = 0.1;

/// How far beyond its capsule's radius an agent's avoidance keeps others, in meters, so
/// capsules pass with a gap instead of grazing.
pub(in crate::nav) const CLEARANCE: f32 = 0.1;

/// How far an arrived or waiting character may be pushed from its path's end before it walks
/// back, in meters.
const STRAY: f32 = 0.5;

/// How far from the nearest navmesh point, seen from above, a swimming character is off the
/// navmesh, in meters: it swims straight there before it plans a path (ENG-PHYS, Deep water),
/// so it leaves the water there rather than swimming along its path's first leg.
const OFF_NAVMESH: f32 = 0.05;

/// How far a target with no navmesh point nearby is looked for, along each axis: a target on
/// a tile that isn't built yet leads to the built navmesh nearest it.
const FAR_EXTENTS: [f32; 3] = [TILE_SIZE, 8.0, TILE_SIZE];

/// The crowd's avoidance: DetourCrowd's sample settings for good quality, with its maximum
/// acceleration.
const AVOIDANCE: recast::Avoidance = recast::Avoidance {
    max_acceleration: 8.0,
    vel_bias: 0.4,
    weight_desired: 2.0,
    weight_current: 0.75,
    weight_side: 0.75,
    weight_impact: 2.5,
    horizon: 2.5,
    divisions: 7,
    rings: 2,
    depth: 5,
};

/// Where a character with a navigation target stands with it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NavState {
    /// Its path waits to be planned.
    Planning,
    /// Walking its path, or swimming straight to the nearest navmesh point first, from deep
    /// water off the navmesh (ENG-PHYS, Deep water).
    Walking,
    /// At the end of a path that doesn't reach the target, or with no path: waiting for a
    /// tile, or for a way to open (ENG-SIM-033).
    Waiting,
    /// At the target.
    Arrived,
    /// Stepping aside for a blocked character, waiting beside its path, or walking back
    /// (ENG-PHYS, Local avoidance), whether it has a navigation target or not.
    SteppingAside,
    /// Crossing a navigation link by the movement of its kind (ENG-PHYS, Navigation links).
    CrossingLink,
}

/// The crowd's agents, and the tiles and doors that changed since the last
/// [`PhysicsWorld::navigate`].
#[derive(Default)]
pub(crate) struct Crowd {
    agents: HashMap<rp::RigidBodyHandle, Agent>,
    changed: BTreeSet<TileCoord>,
    doors_changed: bool,
    /// How long the last [`PhysicsWorld::navigate`] spent planning paths.
    planning: Duration,
}

impl Crowd {
    /// Records that a tile was added, replaced, or removed.
    pub(crate) fn tile_changed(&mut self, coord: TileCoord) {
        self.changed.insert(coord);
    }

    /// Records that a door's polygons became passable or blocked.
    pub(crate) fn doors_changed(&mut self) {
        self.doors_changed = true;
    }

    /// The crowd slot of a character that the crowd walks along a path.
    pub(crate) fn slot_with_path(&self, h: rp::RigidBodyHandle) -> Option<recast::AgentSlot> {
        let agent = self.agents.get(&h)?;
        agent.aim()?;
        agent.path.as_ref()?;
        agent.slot
    }

    /// The link a character crosses.
    pub(crate) fn crossing(&self, h: rp::RigidBodyHandle) -> Option<LinkCrossing> {
        self.agents.get(&h)?.crossing
    }

    /// Ends a character's crossing; its crowd slot if it crossed a link.
    pub(crate) fn end_crossing(&mut self, h: rp::RigidBodyHandle) -> Option<recast::AgentSlot> {
        let agent = self.agents.get_mut(&h)?;
        agent.crossing.take()?;
        agent.slot
    }
}

#[derive(Default)]
struct Agent {
    slot: Option<recast::AgentSlot>,
    /// Its persistent ID and capsule radius.
    id: u64,
    radius: f32,
    /// Where it stood at the last navigate, and how it moved in the tick before.
    last: Option<Vec3>,
    moved: Vec3,
    /// Whether the crowd steers it along its path in this navigate.
    walks: bool,
    target: Option<Vec3>,
    /// The player or an engaged NPC: never asked to step aside, but planned around.
    fixed: bool,
    aside: Option<Aside>,
    /// Its stepping aside just ended: its velocity is reported once more, as zero.
    released: bool,
    /// The character blocking it, and for how long, in seconds.
    blocked: Option<(rp::RigidBodyHandle, f32)>,
    queued: bool,
    path: Option<Path>,
    /// The link it crosses, handed over by the crowd: its plans wait until the crossing ends.
    crossing: Option<LinkCrossing>,
    /// Swimming off the navmesh: the velocity that takes it to the nearest navmesh point. Its
    /// plans wait until it is there.
    ashore: Option<Vec3>,
    velocity: Vec3,
    plans: u32,
    detours: u32,
}

struct Path {
    end: Vec3,
    complete: bool,
    state: NavState,
    /// The unbuilt tiles whose arrival plans an incomplete path again.
    awaited: BTreeSet<TileCoord>,
}

impl Agent {
    /// Where its path leads: to its stepping-aside spot or back, or to its target.
    fn aim(&self) -> Option<Vec3> {
        self.aside.as_ref().map(Aside::aim).or(self.target)
    }

    fn state(&self) -> Option<NavState> {
        if self.crossing.is_some() {
            return Some(NavState::CrossingLink);
        }
        if self.aside.is_some() {
            return Some(NavState::SteppingAside);
        }
        self.target?;
        Some(match &self.path {
            _ if self.ashore.is_some() => NavState::Walking,
            _ if self.queued => NavState::Planning,
            Some(p) => p.state,
            None => NavState::Planning,
        })
    }
}

impl PhysicsWorld {
    /// Sets or clears a character's navigation target. A new target queues a plan; without
    /// one, the crowd no longer steers the character.
    pub fn set_nav_target(&mut self, id: BodyId, target: Option<Vec3>) {
        let h = rapier_handle(id);
        if !self.characters.contains_key(&h) {
            return;
        }
        let nav = &mut self.navmesh;
        let agent = nav.crowd.agents.entry(h).or_default();
        if agent.target == target {
            return;
        }
        agent.target = target;
        // Stepping aside keeps its path; its end plans one to the new target.
        if agent.aside.is_some() {
            return;
        }
        agent.queued = target.is_some();
        agent.velocity = Vec3::ZERO;
        if agent.path.take().is_some()
            && let (Some(slot), Some(mesh)) = (agent.slot, nav.mesh.as_mut())
        {
            mesh.clear_path(slot);
        }
    }

    /// A character's navigation target.
    pub fn nav_target(&self, id: BodyId) -> Option<Vec3> {
        self.navmesh.crowd.agents.get(&rapier_handle(id))?.target
    }

    /// Where a character with a navigation target stands with it; `None` without one.
    pub fn nav_state(&self, id: BodyId) -> Option<NavState> {
        self.navmesh.crowd.agents.get(&rapier_handle(id))?.state()
    }

    /// Marks a character as the player or an engaged NPC: one the crowd never asks to step
    /// aside, and that a navigating character blocked by it plans around instead
    /// (ENG-PHYS, Local avoidance).
    pub fn set_nav_fixed(&mut self, id: BodyId, fixed: bool) {
        let h = rapier_handle(id);
        if self.characters.contains_key(&h) {
            self.navmesh.crowd.agents.entry(h).or_default().fixed = fixed;
        }
    }

    /// The velocity the crowd gave a character in the last [`Self::navigate`], which becomes
    /// its movement intent: one with a navigation target, one stepping aside, which replaces
    /// whatever intent its AI sets, and one whose stepping aside just ended, as zero. `None`
    /// otherwise, and while it crosses a link, whose movement sets its intent.
    pub fn nav_velocity(&self, id: BodyId) -> Option<Vec3> {
        let agent = self.navmesh.crowd.agents.get(&rapier_handle(id))?;
        (agent.crossing.is_none() && (agent.aim().is_some() || agent.released))
            .then_some(agent.velocity)
    }

    /// P2's path planning and crowd update. A navigating character swimming off the navmesh
    /// swims straight to the nearest navmesh point, and its path is planned from there. Paths
    /// through tiles that changed are planned again, and so are incomplete ones whose awaited
    /// tile arrived. At most [`PLANS_PER_TICK`] queued paths are planned, in persistent-ID
    /// order, except those of characters crossing a link or swimming to the navmesh. Blocked
    /// characters are resolved, and then the crowd steers each walking character along its
    /// path around the others, in persistent-ID order, and [`Self::nav_velocity`] gives the
    /// result. A character that reaches the start of a link on its path crosses it from then
    /// on ([`Self::nav_link_crossing`]).
    pub fn navigate(&mut self) {
        self.navmesh.crowd.planning = Duration::ZERO;
        let tick = self.tick_length();
        let mut order: Vec<_> = self
            .characters
            .iter()
            .map(|(&h, c)| (c.order(h), h))
            .collect();
        order.sort_unstable_by_key(|(key, _)| *key);
        let order: Vec<rp::RigidBodyHandle> = order.into_iter().map(|(_, h)| h).collect();
        let Navmesh {
            mesh,
            built,
            crowd,
            links,
            ..
        } = &mut self.navmesh;
        let mesh = match mesh_or_new(mesh) {
            Ok(mesh) => mesh,
            Err(e) => {
                log::warn!("the crowd has no navmesh: {e}");
                return;
            }
        };
        crowd.agents.retain(|h, a| {
            let kept = self.characters.contains_key(h);
            if !kept && let Some(slot) = a.slot {
                mesh.remove_agent(slot);
            }
            kept
        });
        let changed = std::mem::take(&mut crowd.changed);
        let doors_changed = std::mem::take(&mut crowd.doors_changed);
        // Agents of new characters, paths that changed tiles invalidate, and, after a door
        // changed, paths through polygons it blocked and paths that don't reach their target.
        for &h in &order {
            let agent = crowd.agents.entry(h).or_default();
            if agent.slot.is_none() {
                let s = self.characters[&h].settings();
                match mesh.add_agent(s.radius + CLEARANCE, s.radius, s.height) {
                    Ok(slot) => agent.slot = Some(slot),
                    Err(e) => log::warn!("a character couldn't join the crowd: {e}"),
                }
            }
            let (Some(slot), Some(path)) = (agent.slot, &agent.path) else {
                continue;
            };
            let tiles = !changed.is_empty() && !path.awaited.is_disjoint(&changed);
            let doors = doors_changed && !path.complete;
            if tiles || doors || ((doors_changed || !changed.is_empty()) && !mesh.path_valid(slot))
            {
                agent.queued = true;
            }
        }
        // A navigating character swimming off the navmesh, as one knocked into deep water,
        // swims straight to the navmesh point nearest it, and plans its path from there.
        for &h in &order {
            let (Some(agent), Some(c), Some(body)) = (
                crowd.agents.get_mut(&h),
                self.characters.get(&h),
                self.rapier.bodies.get(h),
            ) else {
                continue;
            };
            let at = vec3(body.translation());
            let shore = if agent.aim().is_some() && agent.crossing.is_none() && c.is_swimming() {
                mesh.nearest_point(at.to_array(), FAR_EXTENTS)
                    .map(Vec3::from_array)
                    .filter(|&p| flat_distance(at, p) > OFF_NAVMESH)
            } else {
                None
            };
            match (agent.ashore.is_some(), shore) {
                (false, Some(_)) => {
                    agent.queued = false;
                    if agent.path.take().is_some()
                        && let Some(slot) = agent.slot
                    {
                        mesh.clear_path(slot);
                    }
                }
                (true, None) => agent.queued = agent.aim().is_some(),
                _ => {}
            }
            agent.ashore = shore.map(|p| {
                let way = Vec3::new(p.x - at.x, 0.0, p.z - at.z);
                way.normalize_or_zero() * c.settings().swimming_speed
            });
        }
        // Plans, at most PLANS_PER_TICK, in persistent-ID order.
        let planning = Instant::now();
        let mut planned = 0;
        for &h in &order {
            if planned == PLANS_PER_TICK {
                break;
            }
            let Some(agent) = crowd.agents.get_mut(&h) else {
                continue;
            };
            let (Some(slot), Some(target), true, None, None) = (
                agent.slot,
                agent.aim(),
                agent.queued,
                agent.crossing,
                agent.ashore,
            ) else {
                continue;
            };
            let Some(start) = self.rapier.bodies.get(h).map(|b| vec3(b.translation())) else {
                continue;
            };
            planned += 1;
            agent.plans += 1;
            agent.queued = false;
            let plan = mesh.plan(
                slot,
                start.to_array(),
                target.to_array(),
                PATH_EXTENTS,
                FAR_EXTENTS,
            );
            agent.path = Some(match plan {
                Some(p) => {
                    let end = Vec3::from_array(p.end);
                    Path {
                        end,
                        complete: p.complete,
                        state: NavState::Walking,
                        awaited: if p.complete {
                            BTreeSet::new()
                        } else {
                            awaited(built, start, target, end)
                        },
                    }
                }
                None => Path {
                    end: start,
                    complete: false,
                    state: NavState::Waiting,
                    awaited: awaited(built, start, target, start),
                },
            });
        }
        crowd.planning = planning.elapsed();
        // Where each agent stands, and whether it walks this tick.
        let mut steer = Vec::with_capacity(order.len());
        for &h in &order {
            let (Some(agent), Some(body), Some(c)) = (
                crowd.agents.get_mut(&h),
                self.rapier.bodies.get(h),
                self.characters.get(&h),
            ) else {
                continue;
            };
            let Some(slot) = agent.slot else {
                continue;
            };
            let at = vec3(body.translation());
            let velocity = match agent.last {
                Some(last) if !c.is_held() => (at - last) / tick,
                _ => Vec3::ZERO,
            };
            agent.last = Some(at);
            agent.moved = velocity;
            agent.id = c.order(h).0;
            agent.radius = c.settings().radius;
            agent.released = false;
            let on_path = mesh.sync_agent(
                slot,
                at.to_array(),
                velocity.to_array(),
                c.settings().walking_speed,
            );
            let mut walks = false;
            if agent.aim().is_some()
                && agent.crossing.is_none()
                && let Some(path) = &mut agent.path
            {
                let off = flat_distance(at, path.end);
                path.state = match path.state {
                    NavState::Walking if off <= ARRIVAL_DISTANCE && path.complete => {
                        NavState::Arrived
                    }
                    NavState::Walking if off <= ARRIVAL_DISTANCE => NavState::Waiting,
                    NavState::Arrived | NavState::Waiting if off > STRAY => NavState::Walking,
                    state => state,
                };
                if !on_path {
                    agent.queued = true;
                }
                walks = path.state == NavState::Walking && on_path && !agent.queued;
            }
            agent.walks = walks;
            steer.push((h, slot, walks));
        }
        blocking::resolve(mesh, &mut crowd.agents, &order, tick);
        let slots: Vec<(recast::AgentSlot, bool)> = steer
            .iter()
            .map(|&(_, slot, walks)| (slot, walks))
            .collect();
        mesh.steer(&slots, tick, &AVOIDANCE);
        for (h, slot, walks) in steer {
            let Some(agent) = crowd.agents.get_mut(&h) else {
                continue;
            };
            agent.velocity = match agent.ashore {
                Some(swim) => swim,
                None if walks => {
                    let v = Vec3::from_array(mesh.agent_velocity(slot));
                    Vec3::new(v.x, 0.0, v.z)
                }
                None => Vec3::ZERO,
            };
            // Handed to a link: its movement takes over. A link that is gone, while its tile
            // waits to be built again, leads nowhere, so the path is planned again.
            if walks && let Some(c) = mesh.agent_link(slot) {
                agent.velocity = Vec3::ZERO;
                match links.key(c.id) {
                    Some(link) => {
                        agent.crossing = Some(LinkCrossing {
                            link,
                            from: Vec3::from_array(c.from),
                            to: Vec3::from_array(c.to),
                        });
                    }
                    None => {
                        mesh.finish_link(slot);
                        agent.queued = true;
                    }
                }
            }
        }
    }

    /// How long the last [`Self::navigate`] spent planning paths, the part of P2 that the
    /// budget counts with NPC door use (ENG-PHYS, Budget).
    pub fn nav_planning_time(&self) -> Duration {
        self.navmesh.crowd.planning
    }

    /// How many paths were planned for a character: a test hook.
    #[doc(hidden)]
    pub fn nav_plans(&self, id: BodyId) -> u32 {
        self.navmesh
            .crowd
            .agents
            .get(&rapier_handle(id))
            .map_or(0, |a| a.plans)
    }

    /// How many times a character blocked by a fixed one planned around it: a test hook.
    #[doc(hidden)]
    pub fn nav_detours(&self, id: BodyId) -> u32 {
        self.navmesh
            .crowd
            .agents
            .get(&rapier_handle(id))
            .map_or(0, |a| a.detours)
    }

    /// The characters the crowd walks, with a navigation target or stepping aside, in no
    /// order: a test hook.
    #[doc(hidden)]
    pub fn navigating(&self) -> Vec<BodyId> {
        self.navmesh
            .crowd
            .agents
            .iter()
            .filter(|(_, a)| a.aim().is_some() || a.released)
            .map(|(&h, _)| body_id(h))
            .collect()
    }
}

/// The tiles an incomplete path waits for: the start's and the target's, and those around
/// where the path ends, that aren't built.
fn awaited(
    built: &BTreeSet<TileCoord>,
    start: Vec3,
    target: Vec3,
    end: Vec3,
) -> BTreeSet<TileCoord> {
    let e = TileCoord::containing(end);
    let around = (-1..=1).flat_map(|x| {
        (-1..=1).map(move |z| TileCoord {
            x: e.x + x,
            z: e.z + z,
        })
    });
    [TileCoord::containing(start), TileCoord::containing(target)]
        .into_iter()
        .chain(around)
        .filter(|c| !built.contains(c))
        .collect()
}

/// The distance between two points seen from above.
fn flat_distance(a: Vec3, b: Vec3) -> f32 {
    (a.x - b.x).hypot(a.z - b.z)
}

mod blocking;

#[cfg(test)]
pub(in crate::nav) mod tests;
