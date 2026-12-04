//! NPCs on the reduced update in hit tests (ENG-CMB, Hit targets; Engagement). Such an NPC has
//! no capsule in the physics world, so combat keeps capsules of its character entry's size at
//! the positions of their last reduced update in a coarse grid, which every hit test also
//! tests. A hit engages such an NPC for a second, so it reaches full simulation and can react.

use std::collections::{BTreeMap, BTreeSet};

use mudwright_core::math::Vec3;
use mudwright_ecs::{Entity, Transform, World};
use mudwright_physics::{Contact, Pose, QueryShape};

use super::attack::{Body, HitEvent, HitTarget, sync_engagement};
use super::perception::{hostile, live, position};
use super::swept::extent;
use super::tracking::{add_opponent, release, ticks_of};
use crate::npc::{FullySimulated, Inert, Npc};
use crate::physics::{CharacterDefaults, character_settings};
use crate::stream::Persistent;

/// The side of the grid's square cells, in meters.
pub const GRID_CELL: f32 = 8.0;
/// How long a hit engages an NPC from the reduced update, in seconds.
pub const STRUCK_TIME: f32 = 1.0;

/// Marks an NPC from the reduced update that a hit struck: combat's engagement reason holds on
/// it for the ticks left. Transient.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Struck {
    /// The ticks it stays engaged.
    pub(crate) ticks: u32,
}

/// A reduced NPC as hit tests see it: its capsule where its last reduced update put it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Proxy {
    /// Its persistent ID.
    pub(super) id: u64,
    pub(super) e: Entity,
    /// Its capsule's lowest point.
    feet: Vec3,
    radius: f32,
    height: f32,
}

impl Proxy {
    fn shape(&self) -> QueryShape {
        QueryShape::Capsule {
            half_height: (self.height * 0.5 - self.radius).max(0.0),
            radius: self.radius,
        }
    }

    fn pose(&self) -> Pose {
        Pose::at(self.feet + Vec3::Y * (self.height * 0.5))
    }

    /// Its body, as hit tests measure a capsule's.
    pub(super) fn body(&self) -> Body {
        Body::capsule(self.feet, self.height)
    }

    /// The point of its capsule nearest `point`.
    pub(super) fn nearest_point(&self, point: Vec3) -> Vec3 {
        self.shape().nearest_point(self.pose(), point)
    }
}

/// The grid of the reduced NPCs' capsules, in cells of [`GRID_CELL`] by their feet; transient,
/// and kept up to date as their reduced updates move them.
#[derive(Debug, Default)]
pub(crate) struct ReducedGrid {
    npcs: BTreeMap<Entity, Proxy>,
    cells: BTreeMap<(i32, i32), Vec<Entity>>,
    /// The largest capsule radius in the grid, by which a search reaches into further cells.
    reach: f32,
}

fn cell(p: Vec3) -> (i32, i32) {
    (
        (p.x / GRID_CELL).floor() as i32,
        (p.z / GRID_CELL).floor() as i32,
    )
}

impl ReducedGrid {
    fn remove(&mut self, e: Entity) {
        let Some(p) = self.npcs.remove(&e) else {
            return;
        };
        let at = cell(p.feet);
        if let Some(list) = self.cells.get_mut(&at) {
            list.retain(|x| *x != e);
            if list.is_empty() {
                self.cells.remove(&at);
            }
        }
    }

    fn insert(&mut self, p: Proxy) {
        self.remove(p.e);
        self.reach = self.reach.max(p.radius);
        self.cells.entry(cell(p.feet)).or_default().push(p.e);
        self.npcs.insert(p.e, p);
    }

    /// The NPCs whose cells a capsule reaching into the box from `min` to `max` can stand in,
    /// by persistent ID.
    fn near(&self, min: Vec3, max: Vec3) -> Vec<Proxy> {
        let (x0, z0) = cell(min - Vec3::splat(self.reach));
        let (x1, z1) = cell(max + Vec3::splat(self.reach));
        let inside = |&(x, z): &(i32, i32)| (x0..=x1).contains(&x) && (z0..=z1).contains(&z);
        let span = (i64::from(x1) - i64::from(x0) + 1) * (i64::from(z1) - i64::from(z0) + 1);
        let lists: Vec<&Vec<Entity>> = if span > self.cells.len() as i64 {
            self.cells
                .iter()
                .filter(|(c, _)| inside(c))
                .map(|(_, l)| l)
                .collect()
        } else {
            (x0..=x1)
                .flat_map(|x| (z0..=z1).map(move |z| (x, z)))
                .filter_map(|c| self.cells.get(&c))
                .collect()
        };
        let mut out: Vec<Proxy> = lists
            .into_iter()
            .flatten()
            .filter_map(|e| self.npcs.get(e).copied())
            .collect();
        out.sort_by_key(|p| p.id);
        out
    }
}

/// Brings the grid up to date with the reduced NPCs, live, neither fully simulated nor inert:
/// one moves only at its reduced update, so the grid holds each where its last one put it.
pub(super) fn sync(world: &World) {
    let reduced: Vec<(Entity, u64, Vec3)> = world
        .query::<(Entity, &Persistent, &Npc, &Transform)>()
        .filter(|(e, ..)| !world.has::<FullySimulated>(*e) && !world.has::<Inert>(*e))
        .map(|(e, p, _, t)| (e, p.0, t.translation))
        .collect();
    let defaults = world
        .try_resource::<CharacterDefaults>()
        .map(|d| d.0)
        .unwrap_or_default();
    let Some(mut grid) = world.try_resource_mut::<ReducedGrid>() else {
        return;
    };
    let live: BTreeSet<Entity> = reduced.iter().map(|(e, ..)| *e).collect();
    let gone: Vec<Entity> = grid
        .npcs
        .keys()
        .filter(|e| !live.contains(e))
        .copied()
        .collect();
    for e in gone {
        grid.remove(e);
    }
    for (e, id, feet) in reduced {
        if grid
            .npcs
            .get(&e)
            .is_some_and(|p| p.feet == feet && p.id == id)
        {
            continue;
        }
        let size = character_settings(world, id, defaults);
        grid.insert(Proxy {
            id,
            e,
            feet,
            radius: size.radius,
            height: size.height,
        });
    }
}

/// The reduced NPCs near the box from `min` to `max`, other than `except`.
fn candidates(world: &World, min: Vec3, max: Vec3, except: Option<Entity>) -> Vec<Proxy> {
    let Some(grid) = world.try_resource::<ReducedGrid>() else {
        return Vec::new();
    };
    let mut out = grid.near(min, max);
    out.retain(|p| Some(p.e) != except);
    out
}

/// The reduced NPCs other than `except` whose capsules `shape` placed at `pose` overlaps, by
/// persistent ID.
pub(super) fn overlapping(
    world: &World,
    shape: QueryShape,
    pose: Pose,
    except: Option<Entity>,
) -> Vec<Proxy> {
    let r = Vec3::splat(extent(shape));
    let mut out = candidates(world, pose.position - r, pose.position + r, except);
    out.retain(|p| shape.overlaps(pose, p.shape(), p.pose()));
    out
}

/// The reduced NPC other than `except` that the segment from `from` along the unit vector
/// `direction`, `length` long, touches first, with the contact: as a ray for a `radius` of 0,
/// and as a cast sphere for any other.
pub(super) fn first_on_segment(
    world: &World,
    (from, direction, length): (Vec3, Vec3, f32),
    radius: f32,
    except: Entity,
) -> Option<(Proxy, Contact)> {
    let to = from + direction * length;
    let r = Vec3::splat(radius);
    let near = candidates(world, from.min(to) - r, from.max(to) + r, Some(except));
    let sphere = QueryShape::Sphere { radius };
    near.into_iter()
        .filter_map(|p| {
            let contact = if radius > 0.0 {
                sphere.cast_onto(Pose::at(from), direction, length, p.shape(), p.pose())?
            } else {
                let (distance, normal) = p.shape().ray_hit(p.pose(), from, direction, length)?;
                Contact {
                    distance,
                    point: from + direction * distance,
                    normal,
                    local: Vec3::ZERO,
                }
            };
            Some((p, contact))
        })
        .min_by(|a, b| a.1.distance.total_cmp(&b.1.distance))
}

/// Each reduced NPC other than `except` that `shape` moved along `path` touches, by persistent
/// ID, with where along the path it first does, as the index of its leg's first pose plus the
/// fraction of that leg, and the contact. Each leg is cast as in a physics sweep.
pub(super) fn swept(
    world: &World,
    shape: QueryShape,
    path: &[Pose],
    except: Entity,
) -> Vec<(f32, Proxy, Contact)> {
    let Some(first) = path.first() else {
        return Vec::new();
    };
    let (min, max) = path
        .iter()
        .fold((first.position, first.position), |(lo, hi), p| {
            (lo.min(p.position), hi.max(p.position))
        });
    let r = Vec3::splat(extent(shape));
    candidates(world, min - r, max + r, Some(except))
        .into_iter()
        .filter_map(|p| {
            path.windows(2).enumerate().find_map(|(i, leg)| {
                let d = leg[1].position - leg[0].position;
                let length = d.length();
                let direction = if length > f32::EPSILON {
                    d / length
                } else {
                    Vec3::Y
                };
                let c = shape.cast_onto(leg[0], direction, length, p.shape(), p.pose())?;
                let along = if length > f32::EPSILON {
                    c.distance / length
                } else {
                    0.0
                };
                Some((i as f32 + along, p, c))
            })
        })
        .collect()
}

/// Counts down the ticks each struck NPC stays engaged. Once they pass, combat's engagement
/// reason holds on it only for another of Engagement's conditions, and one still on the
/// reduced update returns to Calm, forgetting its opponents, as one that leaves full
/// simulation does.
pub(super) fn count_down(world: &mut World) {
    let struck: Vec<Entity> = world.query::<(Entity, &Struck)>().map(|(e, _)| e).collect();
    for e in struck {
        let done = world.get_mut::<Struck>(e).is_some_and(|mut s| {
            s.ticks = s.ticks.saturating_sub(1);
            s.ticks == 0
        });
        if !done {
            continue;
        }
        world.remove::<Struck>(e);
        if !world.has::<FullySimulated>(e) && !world.has::<Inert>(e) {
            release(world, e);
        }
        sync_engagement(world, e);
    }
}

/// Engages, for [`STRUCK_TIME`], each NPC on the reduced update that one of `events` hit, so
/// it is fully simulated from the next tick unless engaged NPCs nearer the player fill the NPC
/// budget, and makes the attacker its known opponent if the hostility check calls the attacker
/// hostile to it.
pub(super) fn strike(world: &mut World, events: &[HitEvent]) {
    let ticks = ticks_of(world)(STRUCK_TIME).max(1);
    for event in events {
        let HitTarget::Entity(id) = event.target else {
            continue;
        };
        let Some(e) = live(world, id) else {
            continue;
        };
        if !world.has::<Npc>(e) || world.has::<FullySimulated>(e) || world.has::<Inert>(e) {
            continue;
        }
        world.insert(e, Struck { ticks });
        if hostile(world, id, event.attacker)
            && let Some(at) = position(world, event.attacker)
        {
            add_opponent(world, e, event.attacker, at);
        }
        sync_engagement(world, e);
    }
}

#[cfg(test)]
#[path = "reduced_tests.rs"]
mod tests;
