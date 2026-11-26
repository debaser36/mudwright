//! Blocked characters (ENG-PHYS, Local avoidance): a navigating character that hardly moves
//! toward its next path point with another character just ahead on its path is blocked. A
//! standing NPC in its way steps aside after a second; the player or an engaged NPC is planned
//! around after 3 s; and of two navigating characters that block each other for 3 s, the one
//! with the higher persistent ID steps aside.

use std::collections::{HashMap, HashSet};

use mudwright_core::math::Vec3;
use mudwright_navigation as recast;
use rapier3d::prelude as rp;

use super::{Agent, CLEARANCE, NavState, PATH_EXTENTS, flat_distance};

/// Slower than this toward its next path point, in m/s, a navigating character with another
/// character ahead on its path is blocked.
pub const BLOCKED_SPEED: f32 = 0.1;

/// How far ahead on its path a character blocks another, as the gap between their capsules,
/// in meters.
pub const BLOCKED_REACH: f32 = 1.0;

/// How long a character is blocked by a standing NPC before it asks it to step aside, in
/// seconds.
pub const ASK_AFTER: f32 = 1.0;

/// How long a character is blocked by the player or an engaged NPC before it plans around
/// them, and how long two navigating characters block each other before one steps aside, in
/// seconds.
pub const RESOLVE_AFTER: f32 = 3.0;

/// How far apart, beyond their capsules, the centers of two characters stay as one passes the
/// other, in meters: both their avoidance clearances, and a margin.
const PASS_GAP: f32 = 3.0 * CLEARANCE;

/// The farthest a stepping-aside spot lies from the blocked path, in meters.
pub const SPOT_REACH: f32 = 2.0;

/// How far along the blocked path, from beside the one asked, spots are looked for, back and
/// ahead, in meters.
const SPOT_BACK: f32 = 1.0;
const SPOT_AHEAD: f32 = 8.0;

/// The spacing of the spots tried, along the path and away from it, in meters.
const SPOT_STEP: f32 = 0.25;

/// How far along the navmesh a spot may lie from the one stepping aside, in meters.
const SEARCH_RADIUS: f32 = 12.0;

/// The most spots whose way there is planned, nearest first.
const SPOT_TRIES: usize = 8;

/// How long one stepping aside waits at its spot at most, in seconds, in case the other
/// never passes.
const MAX_WAIT: f32 = 10.0;

/// How many path corners give a character's path ahead.
const CORNERS: usize = 8;

/// How far up and down a point beside a path looks for the navmesh, in meters.
const SNAP: [f32; 3] = [0.1, 1.0, 0.1];

/// Where a spot may lie from the navmesh point found for it, seen from above, in meters.
const SNAP_TOLERANCE: f32 = 0.05;

/// A character stepping aside for another.
pub(super) struct Aside {
    /// The one it makes way for.
    pub(super) beneficiary: rp::RigidBodyHandle,
    /// Where it waits.
    pub(super) spot: Vec3,
    /// Where it stood when asked.
    pub(super) from: Vec3,
    /// Whether it walks back there afterwards: a standing NPC does, a navigating one walks on
    /// to its target.
    pub(super) returns: bool,
    pub(super) phase: Phase,
    /// How long it has waited at its spot, in seconds.
    pub(super) waited: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Phase {
    Going,
    Waiting,
    Returning,
}

impl Aside {
    pub(super) fn aim(&self) -> Vec3 {
        match self.phase {
            Phase::Going | Phase::Waiting => self.spot,
            Phase::Returning => self.from,
        }
    }
}

/// A walking character's way ahead: where it stands, then its path's corners.
struct Ahead {
    line: Vec<Vec3>,
    /// The direction to its next path point, seen from above.
    dir: Vec3,
}

/// Resolves blocked characters, after the crowd synced where each stands and before it
/// steers: stepping aside moves on, blocked characters are found, and those blocked long
/// enough ask the blocker to step aside, plan around it, or settle who steps aside.
pub(super) fn resolve(
    mesh: &mut recast::NavMesh,
    agents: &mut HashMap<rp::RigidBodyHandle, Agent>,
    order: &[rp::RigidBodyHandle],
    tick: f32,
) {
    let mut ahead = HashMap::new();
    for &h in order {
        if let Some(a) = agents.get(&h)
            && a.walks
            && let Some(slot) = a.slot
            && let Some(at) = a.last
        {
            let corners = mesh.agent_corners(slot, CORNERS);
            let mut line = vec![at];
            line.extend(corners.into_iter().map(Vec3::from_array));
            let next = line[1..].iter().find(|&&c| flat_distance(at, c) > 0.05);
            if let Some(dir) = next.and_then(|&c| flat(c - at).try_normalize()) {
                ahead.insert(h, Ahead { line, dir });
            }
        }
    }
    move_asides(mesh, agents, order, &ahead, tick);
    find_blocked(agents, order, &ahead, tick);
    let helped: HashSet<rp::RigidBodyHandle> = agents
        .values()
        .filter_map(|a| a.aside.as_ref().map(|s| s.beneficiary))
        .collect();
    for &h in order {
        let Some((by, time)) = agents.get(&h).and_then(|a| a.blocked) else {
            continue;
        };
        let Some(b) = agents.get(&by) else {
            continue;
        };
        if b.fixed {
            if time >= RESOLVE_AFTER {
                detour(mesh, agents, h, by, &ahead);
                set_blocked_time(agents, h, 0.0);
            }
        } else if standing(b) && !helped.contains(&by) {
            if flat(b.moved).length() < BLOCKED_SPEED && time >= ASK_AFTER {
                step_aside(mesh, agents, by, h, &ahead);
                set_blocked_time(agents, h, 0.0);
            }
        } else if b.walks
            && b.aside.is_none()
            && let Some((other, t)) = b.blocked
            && other == h
            && time >= RESOLVE_AFTER
            && t >= RESOLVE_AFTER
            && agents.get(&h).is_some_and(|a| a.aside.is_none())
        {
            let higher = agents.get(&h).is_some_and(|a| a.id > b.id);
            let (yields, passes) = if higher { (h, by) } else { (by, h) };
            step_aside(mesh, agents, yields, passes, &ahead);
            set_blocked_time(agents, h, 0.0);
            set_blocked_time(agents, by, 0.0);
        }
    }
}

/// Whether a character stands, so it may be asked to step aside: one without a navigation
/// target, standing at its marker or driven by its AI, or one at its target. One waiting for
/// a tile or a door, or crossing a link, navigates still.
fn standing(a: &Agent) -> bool {
    let arrived = a
        .path
        .as_ref()
        .is_some_and(|p| p.state == NavState::Arrived);
    !a.walks && a.aside.is_none() && a.crossing.is_none() && (a.target.is_none() || arrived)
}

fn set_blocked_time(
    agents: &mut HashMap<rp::RigidBodyHandle, Agent>,
    h: rp::RigidBodyHandle,
    time: f32,
) {
    if let Some(a) = agents.get_mut(&h)
        && let Some((_, t)) = &mut a.blocked
    {
        *t = time;
    }
}

/// Moves each character stepping aside on: one at its spot waits there until the other has
/// passed, then walks back or on, and one back where it stood stops stepping aside.
fn move_asides(
    mesh: &mut recast::NavMesh,
    agents: &mut HashMap<rp::RigidBodyHandle, Agent>,
    order: &[rp::RigidBodyHandle],
    ahead: &HashMap<rp::RigidBodyHandle, Ahead>,
    tick: f32,
) {
    for &h in order {
        let Some(a) = agents.get(&h) else {
            continue;
        };
        let Some(aside) = &a.aside else {
            continue;
        };
        let there = a
            .path
            .as_ref()
            .is_some_and(|p| matches!(p.state, NavState::Arrived | NavState::Waiting))
            && !a.queued;
        let passed = || {
            let Some(b) = agents.get(&aside.beneficiary) else {
                return true;
            };
            let (Some(way), Some(at)) = (ahead.get(&aside.beneficiary), b.last) else {
                // Not walking: it arrived, waits, or lost its target.
                return !b.walks;
            };
            // Past both where this one waits and where it stood.
            let past = (at - aside.from)
                .dot(way.dir)
                .min((at - aside.spot).dot(way.dir));
            past > a.radius + b.radius + CLEARANCE
        };
        let (phase, ends) = match aside.phase {
            Phase::Going if there => (Phase::Waiting, false),
            Phase::Waiting if aside.waited >= MAX_WAIT || passed() => {
                if aside.returns {
                    (Phase::Returning, false)
                } else {
                    (Phase::Waiting, true)
                }
            }
            Phase::Returning if there => (Phase::Returning, true),
            phase => (phase, false),
        };
        let Some(a) = agents.get_mut(&h) else {
            continue;
        };
        if ends {
            a.aside = None;
            a.released = true;
            a.queued = a.target.is_some();
            a.path = None;
            if let Some(slot) = a.slot {
                mesh.clear_path(slot);
            }
            continue;
        }
        if let Some(aside) = &mut a.aside {
            if phase == Phase::Waiting {
                aside.waited += tick;
            }
            if phase != aside.phase {
                aside.phase = phase;
                if phase == Phase::Returning {
                    a.queued = true;
                }
            }
        }
    }
}

/// Finds who blocks each walking character, and for how long.
fn find_blocked(
    agents: &mut HashMap<rp::RigidBodyHandle, Agent>,
    order: &[rp::RigidBodyHandle],
    ahead: &HashMap<rp::RigidBodyHandle, Ahead>,
    tick: f32,
) {
    let mut found = Vec::with_capacity(order.len());
    for &h in order {
        let Some(a) = agents.get(&h) else {
            continue;
        };
        let blocker = ahead.get(&h).and_then(|way| {
            if a.moved.dot(way.dir) >= BLOCKED_SPEED {
                return None;
            }
            let at = a.last?;
            order
                .iter()
                .filter(|&&o| o != h)
                .filter_map(|&o| {
                    let b = agents.get(&o)?;
                    let p = b.last?;
                    let reach = a.radius + b.radius;
                    let gap = flat_distance(at, p) - reach;
                    let on_path = (p - at).dot(way.dir) > 0.0
                        && polyline_distance(&way.line, p, reach + BLOCKED_REACH) < reach;
                    (gap <= BLOCKED_REACH && on_path).then_some((gap, o))
                })
                .min_by(|x, y| x.0.total_cmp(&y.0))
                .map(|(_, o)| o)
        });
        found.push((h, blocker));
    }
    for (h, blocker) in found {
        if let Some(a) = agents.get_mut(&h) {
            a.blocked = match (blocker, a.blocked) {
                (Some(b), Some((was, t))) if b == was => Some((b, t + tick)),
                (Some(b), _) => Some((b, tick)),
                (None, _) => None,
            };
        }
    }
}

/// Asks `yields` to step aside for `passes`: it walks to the free spot nearest it beside the
/// other's path. False if there is none (ENG-SIM-033's waiting then applies).
fn step_aside(
    mesh: &mut recast::NavMesh,
    agents: &mut HashMap<rp::RigidBodyHandle, Agent>,
    yields: rp::RigidBodyHandle,
    passes: rp::RigidBodyHandle,
    ahead: &HashMap<rp::RigidBodyHandle, Ahead>,
) -> bool {
    let (Some(s), Some(f), Some(way)) =
        (agents.get(&yields), agents.get(&passes), ahead.get(&passes))
    else {
        return false;
    };
    let (Some(from), Some(f_at)) = (s.last, f.last) else {
        return false;
    };
    let clear = s.radius + f.radius + PASS_GAP;
    let others: Vec<(Vec3, f32)> = agents
        .iter()
        .filter(|&(&h, _)| h != yields && h != passes)
        .filter_map(|(_, o)| Some((o.last?, o.radius)))
        .collect();
    let mut spots = Vec::new();
    let along = arc_of(&way.line, from);
    let mut arc = (along - SPOT_BACK).max(0.0);
    while arc <= along + SPOT_AHEAD {
        let Some((p, dir)) = point_at(&way.line, arc) else {
            break;
        };
        let side = Vec3::new(-dir.z, 0.0, dir.x);
        let mut off = clear;
        while off <= SPOT_REACH + 1e-3 {
            for sign in [1.0, -1.0] {
                let x = p + side * (sign * off);
                let d = polyline_distance(&way.line, x, f32::MAX);
                if d < clear - 1e-3 || d > SPOT_REACH + 1e-3 {
                    continue;
                }
                let Some(n) = mesh.nearest_point(x.to_array(), SNAP).map(Vec3::from_array) else {
                    continue;
                };
                let free = others
                    .iter()
                    .all(|&(o, r)| flat_distance(o, n) >= s.radius + r + CLEARANCE);
                // Beside the path: in a straight line from it, not behind a wall.
                if flat_distance(n, x) <= SNAP_TOLERANCE
                    && free
                    && mesh.clear(n.to_array(), n.to_array(), SNAP, s.radius)
                    && mesh.clear(p.to_array(), n.to_array(), SNAP, 0.0)
                {
                    spots.push(n);
                }
            }
            off += SPOT_STEP;
        }
        arc += SPOT_STEP;
    }
    // Only spots it can walk to: thick solid scenery hides navmesh islands inside it.
    let points: Vec<[f32; 3]> = spots.iter().map(|p| p.to_array()).collect();
    let reach = mesh.reachable(from.to_array(), PATH_EXTENTS, SEARCH_RADIUS, &points, SNAP);
    let mut spots: Vec<Vec3> = spots
        .into_iter()
        .zip(reach)
        .filter_map(|(p, r)| r.then_some(p))
        .collect();
    spots.sort_by(|a, b| flat_distance(from, *a).total_cmp(&flat_distance(from, *b)));
    let spot = spots.into_iter().take(SPOT_TRIES).find(|&spot| {
        mesh.find_path(from.to_array(), spot.to_array(), PATH_EXTENTS)
            .is_some_and(|p| {
                let line: Vec<Vec3> = p.points.into_iter().map(Vec3::from_array).collect();
                p.complete && polyline_distance(&line, f_at, f32::MAX) >= s.radius + f.radius
            })
    });
    let Some(spot) = spot else {
        return false;
    };
    let Some(s) = agents.get_mut(&yields) else {
        return false;
    };
    let returns = s.target.is_none() || !s.walks;
    s.aside = Some(Aside {
        beneficiary: passes,
        spot,
        from,
        returns,
        phase: Phase::Going,
        waited: 0.0,
    });
    s.blocked = None;
    s.queued = true;
    true
}

/// Makes `a`, blocked by the fixed `b`, steer past it on whichever side has room for its
/// capsule, the side it already leans to first. False if neither has, so it waits.
fn detour(
    mesh: &mut recast::NavMesh,
    agents: &mut HashMap<rp::RigidBodyHandle, Agent>,
    a: rp::RigidBodyHandle,
    b: rp::RigidBodyHandle,
    ahead: &HashMap<rp::RigidBodyHandle, Ahead>,
) -> bool {
    let (Some(x), Some(y), Some(way)) = (agents.get(&a), agents.get(&b), ahead.get(&a)) else {
        return false;
    };
    let (Some(slot), Some(at), Some(blocker)) = (x.slot, x.last, y.last) else {
        return false;
    };
    let need = x.radius + y.radius + PASS_GAP;
    let side = Vec3::new(-way.dir.z, 0.0, way.dir.x);
    let lean = (at - blocker).dot(side);
    let signs = if lean >= 0.0 {
        [1.0, -1.0]
    } else {
        [-1.0, 1.0]
    };
    let others: Vec<(Vec3, f32)> = agents
        .iter()
        .filter(|&(&h, _)| h != a && h != b)
        .filter_map(|(_, o)| Some((o.last?, o.radius)))
        .collect();
    let radius = x.radius;
    let touch = x.radius + y.radius + CLEARANCE;
    // Beside the blocker, or a little short of it where the way there would touch it.
    let vias = signs.into_iter().flat_map(|sign| {
        (0..)
            .map(|k| k as f32 * SPOT_STEP)
            .take_while(move |&k| k <= need)
            .map(move |k| {
                let beside = Vec3::new(blocker.x, at.y, blocker.z) + side * (sign * need);
                beside - way.dir * k
            })
    });
    let mut found = None;
    for via in vias {
        let beyond = via + way.dir * need;
        let free = others
            .iter()
            .all(|&(o, r)| flat_distance(o, via) >= radius + r + CLEARANCE);
        if free
            && polyline_distance(&[at, via], blocker, f32::MAX) >= touch
            && mesh.clear(at.to_array(), via.to_array(), SNAP, radius)
            && mesh.clear(via.to_array(), beyond.to_array(), SNAP, radius)
        {
            found = Some(via);
            break;
        }
    }
    let via = found;
    let Some(via) = via else {
        return false;
    };
    mesh.set_via(slot, Some(via.to_array()));
    if let Some(x) = agents.get_mut(&a) {
        x.detours += 1;
    }
    true
}

/// A vector seen from above.
fn flat(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z)
}

/// The distance seen from above from `p` to the polyline `line`, looking only along its first
/// `length` meters.
fn polyline_distance(line: &[Vec3], p: Vec3, length: f32) -> f32 {
    let mut best = match line.first() {
        Some(&q) => flat_distance(p, q),
        None => return f32::MAX,
    };
    let mut walked = 0.0;
    for pair in line.windows(2) {
        if walked >= length {
            break;
        }
        let (a, b) = (flat(pair[0]), flat(pair[1]));
        let ab = b - a;
        let len = ab.length();
        let limit = (length - walked).min(len);
        let t = if len > 1e-6 {
            ((flat(p) - a).dot(ab) / len).clamp(0.0, limit)
        } else {
            0.0
        };
        let q = if len > 1e-6 { a + ab * (t / len) } else { a };
        best = best.min((flat(p) - q).length());
        walked += len;
    }
    best
}

/// How far along `line` the point nearest `p` lies, seen from above.
fn arc_of(line: &[Vec3], p: Vec3) -> f32 {
    let (mut best, mut arc, mut walked) = (f32::MAX, 0.0, 0.0);
    for pair in line.windows(2) {
        let (a, b) = (flat(pair[0]), flat(pair[1]));
        let ab = b - a;
        let len = ab.length();
        let t = if len > 1e-6 {
            ((flat(p) - a).dot(ab) / len).clamp(0.0, len)
        } else {
            0.0
        };
        let q = if len > 1e-6 { a + ab * (t / len) } else { a };
        let d = (flat(p) - q).length();
        if d < best {
            best = d;
            arc = walked + t;
        }
        walked += len;
    }
    arc
}

/// The point `arc` meters along `line` and the direction there, seen from above; `None`
/// beyond its end.
fn point_at(line: &[Vec3], arc: f32) -> Option<(Vec3, Vec3)> {
    let mut walked = 0.0;
    for pair in line.windows(2) {
        let ab = flat(pair[1] - pair[0]);
        let len = ab.length();
        if len > 1e-6 && arc <= walked + len {
            let dir = ab / len;
            return Some((pair[0] + dir * (arc - walked), dir));
        }
        walked += len;
    }
    None
}

#[cfg(test)]
mod tests;
