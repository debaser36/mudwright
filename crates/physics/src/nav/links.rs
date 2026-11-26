//! Navigation links on the navmesh (ENG-PHYS, Navigation links): the tile that holds a link's
//! start builds it in, and the crowd hands a character that reaches the start to the link's
//! movement, which the caller runs, until the caller reports the crossing done.

use std::collections::{BTreeMap, HashMap};

use mudwright_core::math::Vec3;
use mudwright_navigation as recast;

use super::TileCoord;
use crate::world::{BodyId, PhysicsWorld, rapier_handle};

/// How far horizontally a link's end may lie from the navmesh and still join it, in meters:
/// an end at a ledge's edge lies beyond the navmesh, which keeps the navigation agent's
/// radius from the edge. Vertically, an end joins within the agent's step height.
pub const LINK_REACH: f32 = 1.0;

/// How far outside a tile a link's start may lie and still be offered to its build, in
/// meters, so a start on a tile's edge is built in although rounding moves the edge.
const EDGE_SLACK: f32 = 0.01;

/// A navigation link as the navmesh sees it: a connection generation can't infer, crossed by
/// the movement of its kind.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct NavLink {
    /// Where it starts, in region space.
    pub start: Vec3,
    /// Where it ends, in region space.
    pub end: Vec3,
    /// Whether it may be crossed from its end to its start too.
    pub bidirectional: bool,
}

/// A character crossing a navigation link, handed to the link's movement by the crowd.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LinkCrossing {
    /// The link's key, as given to [`PhysicsWorld::set_nav_link`].
    pub link: u64,
    /// Where it starts in the direction crossed, on the navmesh.
    pub from: Vec3,
    /// Where it ends in the direction crossed, on the navmesh: where the movement takes the
    /// character.
    pub to: Vec3,
}

/// The links the navmesh knows, each with the id its builds name it by.
#[derive(Default)]
pub(crate) struct NavLinks {
    links: BTreeMap<u64, (NavLink, u32)>,
    keys: HashMap<u32, u64>,
    next: u32,
}

impl NavLinks {
    /// The links whose start lies in tile `coord`, as its build takes them.
    pub(super) fn starting_in(&self, coord: TileCoord) -> Vec<recast::Link> {
        let [x0, z0, x1, z1] = coord.rect(EDGE_SLACK);
        self.links
            .values()
            .filter(|(l, _)| {
                l.start.x >= x0 && l.start.x <= x1 && l.start.z >= z0 && l.start.z <= z1
            })
            .map(|&(l, id)| recast::Link {
                start: l.start.to_array(),
                end: l.end.to_array(),
                reach: LINK_REACH,
                bidirectional: l.bidirectional,
                id,
            })
            .collect()
    }

    /// Both ends of every link.
    pub(super) fn ends(&self) -> impl Iterator<Item = Vec3> + '_ {
        self.links.values().flat_map(|(l, _)| [l.start, l.end])
    }

    /// The key of the link a build names `id`; `None` once it is gone.
    pub(super) fn key(&self, id: u32) -> Option<u64> {
        self.keys.get(&id).copied()
    }
}

impl PhysicsWorld {
    /// Sets, moves, or removes navigation link `link`, a key the caller chooses. A link that
    /// appears, moves, or goes changes the inputs of the tile its start lies in, which is
    /// built again with it (ENG-PHYS, Tile inputs and staleness).
    pub fn set_nav_link(&mut self, link: u64, nav_link: Option<NavLink>) {
        let links = &mut self.navmesh.links;
        let old = links.links.get(&link).map(|(l, _)| *l);
        if old == nav_link {
            return;
        }
        match nav_link {
            Some(l) => {
                let id = match links.links.get(&link) {
                    Some(&(_, id)) => id,
                    None => {
                        // Ids aren't reused while a tile built with the old one may remain.
                        let id = links.next;
                        links.next = links.next.wrapping_add(1);
                        links.keys.insert(id, link);
                        id
                    }
                };
                links.links.insert(link, (l, id));
            }
            None => {
                if let Some((_, id)) = links.links.remove(&link) {
                    links.keys.remove(&id);
                }
            }
        }
        for start in old.iter().chain(&nav_link).map(|l| l.start) {
            self.note_nav_rect([start.x, start.z, start.x, start.z]);
        }
    }

    /// The navigation link a character crosses: the crowd hands a navigating character that
    /// reaches the start of a link on its path to the link, and no longer steers it until
    /// [`Self::finish_link`]. The caller moves it by the link kind's movement meanwhile.
    pub fn nav_link_crossing(&self, id: BodyId) -> Option<LinkCrossing> {
        self.navmesh.crowd.crossing(rapier_handle(id))
    }

    /// Ends a character's crossing of a link, where it stands: the crowd steers it along the
    /// rest of its path from the next [`Self::navigate`] on, and plans its path again if it
    /// ended up more than 1 m from it.
    pub fn finish_link(&mut self, id: BodyId) {
        let nav = &mut self.navmesh;
        if let Some(slot) = nav.crowd.end_crossing(rapier_handle(id))
            && let Some(mesh) = &mut nav.mesh
        {
            mesh.finish_link(slot);
        }
    }
}

#[cfg(test)]
mod tests;
