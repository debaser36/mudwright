//! Doors (ENG-PHYS, Doors): the door component and its saved closed pose, the requests and
//! events that drive a door, and its part of P1, which applies swing reports and requests,
//! rejects opening an effectively locked door, reverses a closing door whose doorway is
//! occupied, completes swings, keeps each door's kinematic body where its transform is, and
//! gives the navmesh its doorway and whether it is passable. NPCs pass doors in P2
//! ([`pass_doors`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mudwright_core::math::{Quat, Vec3};
use mudwright_core::serial_struct;
use mudwright_ecs::{Context, Entity, Transform, Without, World};
use mudwright_physics::{
    BodyDesc, BodyId, BodyKind, DEFAULT_MASS, Doorway, Layer, LayerMask, Owner, PhysicsWorld, Pose,
    QueryFilter, QueryShape,
};

use crate::physics::{BodyCollision, Parts, Physics};
use crate::stream::Persistent;

mod passing;

pub(crate) use passing::pass_doors;
pub use passing::{CLOSE_CLEARANCE, CLOSE_REACH, OPEN_DISTANCE};

/// The door component's registered name.
pub const DOOR_COMPONENT: &str = "door";
/// The registered name of the saved component that holds a door's closed pose.
pub const DOOR_CLOSED_POSE: &str = "door_closed_pose";
/// The longest a game may take to report a swing done, in seconds.
pub const MAX_SWING_TIME: f32 = 3.0;
/// How far the doorway extends the opening on each horizontal side, in m.
pub const DOORWAY_MARGIN: f32 = 0.5;

/// A door's state (ENG-PHYS, Doors).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoorState {
    /// Blocks the opening.
    Closed,
    /// Swinging open.
    Opening,
    /// Clear of the opening.
    Open,
    /// Swinging closed.
    Closing,
}

impl DoorState {
    /// Its name in the door component: `closed`, `opening`, `open`, or `closing`.
    pub fn name(self) -> &'static str {
        match self {
            DoorState::Closed => "closed",
            DoorState::Opening => "opening",
            DoorState::Open => "open",
            DoorState::Closing => "closing",
        }
    }

    /// The state named `name`, if any.
    pub fn parse(name: &str) -> Option<Self> {
        [
            DoorState::Closed,
            DoorState::Opening,
            DoorState::Open,
            DoorState::Closing,
        ]
        .into_iter()
        .find(|s| s.name() == name)
    }

    /// The state a swing in this state ends in; a state that isn't a swing is its own.
    pub fn settled(self) -> Self {
        match self {
            DoorState::Opening | DoorState::Open => DoorState::Open,
            DoorState::Closing | DoorState::Closed => DoorState::Closed,
        }
    }
}

serial_struct! {
    /// A door (ENG-PHYS, Doors). `state` is a [`DoorState`] name; an empty or unknown one is
    /// Closed. The opening is a box in the entity's space, centred at `opening_center`, with
    /// the full size `opening_size`. `open_position` and `open_rotation` are the door's pose
    /// when open, relative to its closed pose.
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct Door {
        pub state: String,
        pub locked: bool,
        pub opening_center: Vec3,
        pub opening_size: Vec3,
        pub open_position: Vec3,
        pub open_rotation: Quat,
    }
}

impl Door {
    /// Its state.
    pub fn state(&self) -> DoorState {
        DoorState::parse(&self.state).unwrap_or(DoorState::Closed)
    }

    /// Sets its state.
    pub fn set_state(&mut self, state: DoorState) {
        if self.state != state.name() {
            state.name().clone_into(&mut self.state);
        }
    }

    /// Whether it is effectively locked: its locked flag is set and it is Closed.
    pub fn effectively_locked(&self) -> bool {
        self.locked && self.state() == DoorState::Closed
    }
}

serial_struct! {
    /// A door's closed pose, in its parent's space. The engine records it from the door's
    /// transform where the door first appears.
    #[derive(Debug, Clone, Copy, PartialEq, Default)]
    pub struct DoorClosedPose {
        pub position: Vec3,
        pub rotation: Quat,
    }
}

impl DoorClosedPose {
    /// The door's transform when open (`open`) or closed, keeping `scale`.
    pub fn transform(&self, door: &Door, open: bool, scale: f32) -> Transform {
        let (translation, rotation) = if open {
            (
                self.position + self.rotation * (door.open_position * scale),
                self.rotation * door.open_rotation,
            )
        } else {
            (self.position, self.rotation)
        };
        Transform {
            translation,
            rotation,
            scale,
        }
    }

    /// The doorway: the door's opening, placed by the closed pose and extended by
    /// [`DOORWAY_MARGIN`] on each horizontal side.
    pub fn doorway(&self, door: &Door, scale: f32) -> (QueryShape, Pose) {
        let d = self.nav_doorway(door, scale);
        (
            QueryShape::Box {
                half_extents: d.half_extents,
            },
            d.pose,
        )
    }

    /// The doorway as the navmesh sees it.
    pub fn nav_doorway(&self, door: &Door, scale: f32) -> Doorway {
        let half_extents = door.opening_size.abs() * (0.5 * scale)
            + Vec3::new(DOORWAY_MARGIN, 0.0, DOORWAY_MARGIN);
        let pose = Pose {
            position: self.position + self.rotation * (door.opening_center * scale),
            rotation: self.rotation,
        };
        Doorway { pose, half_extents }
    }
}

/// A request to open or close a door, from an NPC, an effect, or a game system acting for
/// the player; P1 applies it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DoorRequest {
    /// The door.
    pub door: Entity,
    /// Who asks, if anyone.
    pub requester: Option<Entity>,
    /// Open, or close.
    pub open: bool,
}

/// An open request to an effectively locked door was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DoorLocked {
    /// The door.
    pub door: Entity,
    /// Who asked, if anyone.
    pub requester: Option<Entity>,
}

/// A door started swinging, toward open if `opening`. A game that animates doors moves the
/// door's transform toward [`swing_target`] and reports [`DoorSwingDone`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DoorSwing {
    /// The door.
    pub door: Entity,
    /// Toward open, or toward closed.
    pub opening: bool,
}

/// A game's report that a door's swing is done; one whose direction the door no longer
/// swings in is ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DoorSwingDone {
    /// The door.
    pub door: Entity,
    /// The direction of the swing it reports.
    pub opening: bool,
}

/// A game that animates door swings puts this resource in at registration. Without it, a
/// door snaps to its open transform or closed pose in the tick its swing starts.
#[derive(Debug, Clone, Copy, Default)]
pub struct AnimatedDoors;

/// The transform a swing of `door` toward open (`opening`) or closed ends at.
pub fn swing_target(world: &World, door: Entity, opening: bool) -> Option<Transform> {
    let closed = *world.get::<DoorClosedPose>(door)?;
    let scale = world.get::<Transform>(door)?.scale;
    Some(closed.transform(&*world.get::<Door>(door)?, opening, scale))
}

/// Registers the door components and events.
pub(crate) fn register_door_components(world: &mut World) {
    world.register_serial::<Door>(DOOR_COMPONENT);
    world.register_serial::<DoorClosedPose>(DOOR_CLOSED_POSE);
    world.register_event::<DoorRequest>("door_request");
    world.register_event::<DoorLocked>("door_locked");
    world.register_event::<DoorSwing>("door_swing");
    world.register_event::<DoorSwingDone>("door_swing_done");
}

/// A door's body and swing, which P1 keeps.
#[derive(Debug, Clone)]
pub(crate) struct DoorBody {
    /// The collision parts its body was made from, which a hot reload replaces.
    parts: Option<Parts>,
    /// Its kinematic body; none without collision, or if its shapes can't make one.
    body: Option<BodyId>,
    /// The transform the body was last moved to.
    written: Transform,
    /// The ticks since its swing started.
    swing_ticks: u32,
    /// The NPC that sent the open request of its open cycle, which may close it again.
    opener: Option<Entity>,
}

impl DoorBody {
    pub(crate) fn body(&self) -> Option<BodyId> {
        self.body
    }
}

/// The start of P1 for doors: records the closed pose of each door that has none, from its
/// transform where it first appears.
pub(crate) fn record_closed_poses(world: &mut World) {
    let new: Vec<(Entity, Transform)> = world
        .query::<(Entity, &Transform, &Door, Without<DoorClosedPose>)>()
        .map(|(e, t, ..)| (e, *t))
        .collect();
    for (e, t) in new {
        let pose = DoorClosedPose {
            position: t.translation,
            rotation: t.rotation,
        };
        world.insert(e, pose);
    }
}

fn pose_of(t: &Transform) -> Pose {
    Pose {
        position: t.translation,
        rotation: t.rotation,
    }
}

/// Whether a character or loose object is in the doorway.
fn occupied(physics: &PhysicsWorld, doorway: &Doorway) -> bool {
    let shape = QueryShape::Box {
        half_extents: doorway.half_extents,
    };
    let layers = LayerMask::of(&[Layer::CHARACTER, Layer::LOOSE_OBJECT]);
    !physics
        .overlap(shape, doorway.pose, QueryFilter::layers(layers))
        .is_empty()
}

/// P1's part of doors, in persistent ID order. A door that appears in a swing, loaded from a
/// save or respawned with its area, is in the state it was moving to; every door that
/// appears is snapped to the pose of its state.
pub(crate) fn sync_doors(world: &World, cx: &mut Context<'_>, physics: &mut Physics) {
    let requests: Vec<DoorRequest> = cx
        .read_events::<DoorRequest>(world)
        .iter()
        .copied()
        .collect();
    let reports: Vec<DoorSwingDone> = cx
        .read_events::<DoorSwingDone>(world)
        .iter()
        .copied()
        .collect();
    let animated = world.try_resource::<AnimatedDoors>().is_some();
    let max_ticks = (MAX_SWING_TIME / physics.world.tick_length()).round() as u32;
    let mut wanted: Vec<(u64, Entity)> = world
        .query::<(Entity, &Persistent, &Door, &DoorClosedPose)>()
        .map(|(e, p, ..)| (p.0, e))
        .collect();
    wanted.sort_unstable();
    let keep: BTreeSet<Entity> = wanted.iter().map(|(_, e)| *e).collect();
    let doors: &mut BTreeMap<Entity, DoorBody> = &mut physics.doors;
    doors.retain(|e, d| {
        let kept = keep.contains(e);
        if !kept {
            if let Some(body) = d.body() {
                physics.world.remove_body(body);
            }
            physics.world.set_nav_door(e.to_bits(), None);
        }
        kept
    });
    for (id, e) in wanted {
        let (Some(closed), Some(t), Some(before)) = (
            world.get::<DoorClosedPose>(e).map(|c| *c),
            world.get::<Transform>(e).map(|t| *t),
            world.get::<Door>(e).map(|d| d.clone()),
        ) else {
            continue;
        };
        let fresh = !doors.contains_key(&e);
        let d = doors.entry(e).or_insert(DoorBody {
            parts: None,
            body: None,
            written: t,
            swing_ticks: 0,
            opener: None,
        });
        let mut door = before.clone();
        let mut snap = fresh;
        if fresh {
            door.set_state(door.state().settled());
        }
        for r in reports.iter().filter(|r| r.door == e) {
            if matches!(
                (door.state(), r.opening),
                (DoorState::Opening, true) | (DoorState::Closing, false)
            ) {
                door.set_state(door.state().settled());
            }
        }
        let mut swings: Vec<bool> = Vec::new();
        for r in requests.iter().filter(|r| r.door == e) {
            match (door.state(), r.open) {
                (DoorState::Closed, true) if door.locked => world.send_event(DoorLocked {
                    door: e,
                    requester: r.requester,
                }),
                (DoorState::Closed | DoorState::Closing, true) => {
                    door.set_state(DoorState::Opening);
                    swings.push(true);
                }
                (DoorState::Open | DoorState::Opening, false) => {
                    door.set_state(DoorState::Closing);
                    swings.push(false);
                }
                _ => {}
            }
        }
        let doorway = closed.nav_doorway(&door, t.scale);
        if door.state() == DoorState::Closing && occupied(&physics.world, &doorway) {
            door.set_state(DoorState::Opening);
            swings.push(true);
        }
        if matches!(door.state(), DoorState::Opening | DoorState::Closing) {
            d.swing_ticks = if swings.is_empty() {
                d.swing_ticks + 1
            } else {
                0
            };
            if !animated {
                snap = true;
            } else if d.swing_ticks >= max_ticks {
                log::warn!(
                    "the door {id:#x} wasn't reported done within {MAX_SWING_TIME} s of its swing; it is snapped {}",
                    door.state().settled().name()
                );
                snap = true;
            }
            if snap {
                door.set_state(door.state().settled());
            }
        }
        let now = if snap {
            let target = closed.transform(&door, door.state() == DoorState::Open, t.scale);
            if target != t
                && let Some(mut tr) = world.get_mut::<Transform>(e)
            {
                *tr = target;
            }
            target
        } else {
            t
        };
        physics.world.set_nav_door(e.to_bits(), Some(doorway));
        physics
            .world
            .set_door_passable(e.to_bits(), !door.effectively_locked());
        if door.state() == DoorState::Closed {
            // Its open cycle ended.
            d.opener = None;
        }
        if door != before
            && let Some(mut c) = world.get_mut::<Door>(e)
        {
            *c = door;
        }
        for opening in swings {
            world.send_event(DoorSwing { door: e, opening });
        }
        sync_body(world, &mut physics.world, e, id, d, now, snap);
    }
}

/// Keeps a door's kinematic body: made once its collision is attached, remade when that
/// changes, placed at once on a snap, and otherwise moved to a transform code changed.
fn sync_body(
    world: &World,
    physics: &mut PhysicsWorld,
    e: Entity,
    id: u64,
    d: &mut DoorBody,
    now: Transform,
    snap: bool,
) {
    let collision = world.get::<BodyCollision>(e).map(|c| c.clone());
    let parts = collision.as_ref().map(|c| Arc::clone(&c.parts));
    let same = match (&parts, &d.parts) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (a, b) => a.is_none() && b.is_none(),
    };
    if same && d.written.scale == now.scale {
        if let Some(body) = d.body {
            if snap {
                physics.set_pose(body, pose_of(&now));
                physics.set_platform_target(body, pose_of(&now));
            } else if d.written != now {
                physics.set_platform_target(body, pose_of(&now));
            }
        }
    } else {
        if let Some(body) = d.body.take() {
            physics.remove_body(body);
        }
        d.parts = parts;
        if let Some(c) = collision {
            let desc = BodyDesc {
                kind: BodyKind::Kinematic,
                pose: pose_of(&now),
                parts: c.parts.to_vec(),
                scale: now.scale,
                layer: Layer::WORLD,
                owner: Owner::Entity(e.to_bits()),
                mass: DEFAULT_MASS,
            };
            d.body = match physics.add_body(desc) {
                Ok(body) => Some(body),
                Err(err) => {
                    log::warn!("the door {id:#x} has no collider: {err}");
                    None
                }
            };
        }
    }
    d.written = now;
}

#[cfg(test)]
mod tests;
