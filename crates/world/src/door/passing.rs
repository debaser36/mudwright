//! NPCs passing doors (ENG-PHYS, Doors): in P2, after the crowd steers, a navigating NPC whose
//! path crosses a closed door that isn't effectively locked sends it an open request, unless
//! one is pending, and waits outside the doorway until the door is Open. The NPC that sent a
//! door's open request closes it again once the doorway is clear and no other NPC whose path
//! crosses it is near.

use std::collections::{BTreeMap, BTreeSet};

use mudwright_core::math::Vec3;
use mudwright_ecs::{Entity, Transform, World};
use mudwright_physics::Doorway;

use super::{Door, DoorClosedPose, DoorRequest, DoorState, occupied};
use crate::physics::{CharacterDefaults, Physics};
use crate::stream::Persistent;

/// How near the doorway of a closed door on its path an NPC's capsule comes before the NPC
/// sends its open request, in meters.
pub const OPEN_DISTANCE: f32 = 1.0;

/// How far outside the doorway a waiting NPC's capsule stays, in meters.
const WAIT_GAP: f32 = 0.1;

/// Another NPC whose path crosses the doorway within this distance of the doorway's center
/// keeps the opener from closing the door, in meters.
pub const CLOSE_CLEARANCE: f32 = 3.0;

/// An opener farther than this from the doorway's center leaves the door open, in meters.
pub const CLOSE_REACH: f32 = 5.0;

/// A door as NPCs see it.
struct Seen {
    door: Door,
    doorway: Doorway,
}

impl Seen {
    fn of(world: &World, e: Entity) -> Option<Seen> {
        let door = world.get::<Door>(e)?.clone();
        let closed = *world.get::<DoorClosedPose>(e)?;
        let scale = world.get::<Transform>(e)?.scale;
        let doorway = closed.nav_doorway(&door, scale);
        Some(Seen { door, doorway })
    }

    /// How far `p` lies outside the doorway, seen from above; 0 in it.
    fn gap(&self, p: Vec3) -> f32 {
        let pose = self.doorway.pose;
        let local = pose.rotation.inverse() * (p - pose.position);
        let h = self.doorway.half_extents;
        let dx = (local.x.abs() - h.x).max(0.0);
        let dz = (local.z.abs() - h.z).max(0.0);
        dx.hypot(dz)
    }

    /// How far `p` lies from the doorway's center, seen from above.
    fn to_center(&self, p: Vec3) -> f32 {
        let c = self.doorway.pose.position;
        (p.x - c.x).hypot(p.z - c.z)
    }
}

/// P2's part of doors, after the crowd steers. `steered` holds each NPC the crowd steers and
/// the velocity it gives it; an NPC that waits for a door gets none.
pub(crate) fn pass_doors(world: &World, physics: &mut Physics, steered: &mut [(Entity, Vec3)]) {
    let radius = world
        .try_resource::<CharacterDefaults>()
        .map(|d| d.0)
        .unwrap_or_default()
        .radius;
    let at = |e: Entity| world.get::<Transform>(e).map(|t| t.translation);
    let mut order: Vec<(u64, usize)> = steered
        .iter()
        .enumerate()
        .filter_map(|(i, (e, _))| Some((world.get::<Persistent>(*e)?.0, i)))
        .collect();
    order.sort_unstable();
    // The NPCs whose paths cross each door, and the doors asked to open in this tick.
    let mut crossing: BTreeMap<Entity, Vec<Entity>> = BTreeMap::new();
    let mut requested: BTreeSet<Entity> = BTreeSet::new();
    for (_, i) in order {
        let (npc, velocity) = &mut steered[i];
        let next = physics
            .capsule(*npc)
            .and_then(|b| physics.world.nav_next_door(b));
        let Some(door) = next.map(Entity::from_bits) else {
            continue;
        };
        let (Some(seen), Some(p)) = (Seen::of(world, door), at(*npc)) else {
            continue;
        };
        crossing.entry(door).or_default().push(*npc);
        let state = seen.door.state();
        if state == DoorState::Open {
            continue;
        }
        let gap = seen.gap(p);
        // A request in Opening is pending: the NPC waits for it.
        if matches!(state, DoorState::Closed | DoorState::Closing)
            && !seen.door.effectively_locked()
            && gap <= radius + OPEN_DISTANCE
            && requested.insert(door)
        {
            world.send_event(DoorRequest {
                door,
                requester: Some(*npc),
                open: true,
            });
            if let Some(d) = physics.doors.get_mut(&door) {
                d.opener = Some(*npc);
            }
        }
        // It waits outside the doorway; one already in it passes.
        if gap > 0.0 && gap <= radius + WAIT_GAP {
            *velocity = Vec3::ZERO;
        }
    }
    // Openers close their doors once no one needs them.
    for (&door, d) in &mut physics.doors {
        let Some(opener) = d.opener else {
            continue;
        };
        let Some(seen) = Seen::of(world, door).filter(|s| s.door.state() == DoorState::Open) else {
            continue;
        };
        let users = crossing.get(&door).map_or(&[][..], Vec::as_slice);
        if users.contains(&opener) {
            continue;
        }
        if at(opener).is_none_or(|p| seen.to_center(p) > CLOSE_REACH) {
            d.opener = None;
            continue;
        }
        let needed = users
            .iter()
            .filter_map(|&u| at(u))
            .any(|p| seen.to_center(p) <= CLOSE_CLEARANCE);
        if needed || occupied(&physics.world, &seen.doorway) {
            continue;
        }
        world.send_event(DoorRequest {
            door,
            requester: Some(opener),
            open: false,
        });
        d.opener = None;
    }
}
