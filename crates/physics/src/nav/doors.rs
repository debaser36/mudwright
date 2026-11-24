//! Doorways on the navmesh (ENG-PHYS, Doors): a tile build marks the floors in each door's
//! doorway as polygons of their own, and their passability follows whether the door is
//! effectively locked, set on the polygons with no rebuild.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use mudwright_core::math::Vec3;
use mudwright_navigation as recast;

use super::{TileCoord, hull_2d, mesh_or_new};
use crate::shape::Pose;
use crate::world::{BodyId, PhysicsWorld, rapier_handle};

/// How many polygons of a path, from the one its character stands on, are looked through for
/// the next door.
pub const DOOR_LOOKAHEAD: usize = 32;

/// How far below a doorway's floor polygons are still found, in meters.
const FLOOR_REACH: f32 = 0.5;

/// A door's doorway as the navmesh sees it: a box whose floors become the door's polygons.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Doorway {
    /// The box's center and rotation, in region space.
    pub pose: Pose,
    /// Half its size along each of its axes.
    pub half_extents: Vec3,
}

impl Doorway {
    fn corners(&self) -> impl Iterator<Item = Vec3> + '_ {
        let h = self.half_extents.abs();
        (0..8).map(move |i| {
            let sign = |bit: u32| if i & bit == 0 { -1.0 } else { 1.0 };
            let local = Vec3::new(h.x * sign(1), h.y * sign(2), h.z * sign(4));
            self.pose.position + self.pose.rotation * local
        })
    }

    /// Its bounds, as (min, max).
    fn bounds(&self) -> (Vec3, Vec3) {
        self.corners().fold(
            (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
            |(lo, hi), c| (lo.min(c), hi.max(c)),
        )
    }

    /// Its bounds seen from above, as (min x, min z, max x, max z).
    pub(super) fn rect(&self) -> [f32; 4] {
        let (lo, hi) = self.bounds();
        [lo.x, lo.z, hi.x, hi.z]
    }

    /// What a tile build marks: the floors in its outline seen from above, from `step` below
    /// its bottom to its top, so a floor just below the opening counts.
    pub(super) fn volume(&self, step: f32) -> recast::Volume {
        let (lo, hi) = self.bounds();
        recast::Volume {
            outline: hull_2d(self.corners().map(|c| [c.x, c.z]).collect()),
            min_y: lo.y - step,
            max_y: hi.y,
        }
    }
}

/// The doors the navmesh knows, and their polygons.
#[derive(Default)]
pub(crate) struct NavDoors {
    doors: BTreeMap<u64, NavDoor>,
    /// Each doorway polygon, with the doors whose doorways it lies in.
    polys: HashMap<recast::PolyRef, BTreeSet<u64>>,
}

struct NavDoor {
    doorway: Doorway,
    passable: bool,
    polys: Vec<recast::PolyRef>,
}

impl NavDoors {
    /// The doorways that overlap a rectangle seen from above.
    pub(super) fn doorways_in(&self, rect: [f32; 4]) -> impl Iterator<Item = &Doorway> + '_ {
        self.doors
            .values()
            .map(|d| &d.doorway)
            .filter(move |d| super::overlaps(d.rect(), rect))
    }

    /// Finds a door's polygons again, and sets their passability.
    fn refresh(&mut self, mesh: &mut recast::NavMesh, key: u64) {
        let Some(door) = self.doors.get_mut(&key) else {
            return;
        };
        for p in door.polys.drain(..) {
            if let Some(doors) = self.polys.get_mut(&p) {
                doors.remove(&key);
                if doors.is_empty() {
                    self.polys.remove(&p);
                }
            }
        }
        let (lo, hi) = door.doorway.bounds();
        let lo = lo - Vec3::Y * FLOOR_REACH;
        let center = (lo + hi) * 0.5;
        door.polys = mesh.door_polys(center.to_array(), ((hi - lo) * 0.5).to_array());
        let polys = door.polys.clone();
        for &p in &polys {
            self.polys.entry(p).or_default().insert(key);
        }
        self.apply(mesh, &polys);
    }

    /// Blocks each polygon that lies in the doorway of a door that isn't passable, and makes
    /// the others passable.
    fn apply(&self, mesh: &mut recast::NavMesh, polys: &[recast::PolyRef]) {
        for &p in polys {
            let blocked = self.polys.get(&p).is_some_and(|doors| {
                doors
                    .iter()
                    .any(|k| self.doors.get(k).is_some_and(|d| !d.passable))
            });
            mesh.set_blocked(p, blocked);
        }
    }

    /// The door whose doorway a polygon lies in; the lowest key if several.
    fn door_of(&self, poly: recast::PolyRef) -> Option<u64> {
        self.polys.get(&poly)?.first().copied()
    }
}

impl PhysicsWorld {
    /// Sets, moves, or removes the doorway of door `door`, a key the caller chooses. A
    /// doorway that appears, moves, or goes changes the inputs of the tiles under it, which
    /// are built again with its floors marked as its polygons; a door starts passable.
    pub fn set_nav_door(&mut self, door: u64, doorway: Option<Doorway>) {
        let nav = &mut self.navmesh;
        let old = nav.doors.doors.get(&door).map(|d| d.doorway);
        if old == doorway {
            return;
        }
        let rects: Vec<[f32; 4]> = old.iter().chain(&doorway).map(Doorway::rect).collect();
        for rect in rects {
            self.note_nav_rect(rect);
        }
        let nav = &mut self.navmesh;
        let doors = &mut nav.doors;
        match doorway {
            Some(doorway) => {
                let entry = doors.doors.entry(door).or_insert(NavDoor {
                    doorway,
                    passable: true,
                    polys: Vec::new(),
                });
                entry.doorway = doorway;
            }
            None => {
                // Its polygons stay doorway polygons until their tiles are built again, and
                // are passable meanwhile, unless another door's doorway holds them.
                if let Some(d) = doors.doors.remove(&door) {
                    for p in &d.polys {
                        if let Some(ds) = doors.polys.get_mut(p) {
                            ds.remove(&door);
                            if ds.is_empty() {
                                doors.polys.remove(p);
                            }
                        }
                    }
                    if let Some(mesh) = &mut nav.mesh {
                        doors.apply(mesh, &d.polys);
                    }
                    nav.crowd.doors_changed();
                }
                return;
            }
        }
        if let Some(mesh) = &mut nav.mesh {
            doors.refresh(mesh, door);
        }
    }

    /// Sets whether door `door`'s polygons are passable: false while it is effectively
    /// locked. No tile is built again: paths planned after follow it, and paths that cross the
    /// door, or that don't reach their target, are planned again (ENG-PHYS, Doors).
    pub fn set_door_passable(&mut self, door: u64, passable: bool) {
        let nav = &mut self.navmesh;
        let Some(d) = nav.doors.doors.get_mut(&door) else {
            return;
        };
        if d.passable == passable {
            return;
        }
        d.passable = passable;
        let polys = d.polys.clone();
        if let Some(mesh) = &mut nav.mesh {
            nav.doors.apply(mesh, &polys);
        }
        nav.crowd.doors_changed();
    }

    /// The first door on a navigating character's path, among the first [`DOOR_LOOKAHEAD`]
    /// polygons from the one it stands on, while its path crosses that door's doorway.
    pub fn nav_next_door(&mut self, id: BodyId) -> Option<u64> {
        let nav = &mut self.navmesh;
        let slot = nav.crowd.slot_with_path(rapier_handle(id))?;
        let mesh = mesh_or_new(&mut nav.mesh).ok()?;
        mesh.agent_corridor(slot, DOOR_LOOKAHEAD)
            .into_iter()
            .find_map(|p| nav.doors.door_of(p))
    }

    /// Finds the polygons of the doors over tile `coord` again, after its build was added
    /// or removed.
    pub(super) fn refresh_doors(&mut self, coord: TileCoord) {
        let nav = &mut self.navmesh;
        let Some(mesh) = &mut nav.mesh else {
            return;
        };
        let keys: Vec<u64> = nav
            .doors
            .doors
            .iter()
            .filter(|(_, d)| super::overlaps(d.doorway.rect(), coord.rect(0.0)))
            .map(|(&k, _)| k)
            .collect();
        for k in keys {
            nav.doors.refresh(mesh, k);
        }
    }
}

#[cfg(test)]
mod tests;
