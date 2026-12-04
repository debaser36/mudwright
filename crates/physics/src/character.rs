//! The character controller (ENG-PHYS, Character movement): a kinematic capsule that a
//! movement intent moves through the world by collide and slide, with steps, ground snapping,
//! gravity, jumps, crouching, wading and swimming, landing events, the push-out of overlaps,
//! pushing loose objects, and riding moving platforms.
//!
//! Rapier's controller does collide and slide and climbs steps. This module owns the rest:
//! what counts as ground, snapping down, gravity and jumps, push-out, and pushing (ENG-PHYS,
//! Physics library).

use mudwright_core::math::Vec3;
use parry3d::bounding_volume::BoundingVolume;
use parry3d::query::{
    ContactManifold, DefaultQueryDispatcher, PersistentQueryDispatcher, ShapeCastOptions,
};
use rapier3d::control::{
    CharacterAutostep, CharacterCollision, CharacterLength, KinematicCharacterController,
};
use rapier3d::prelude as rp;

use crate::layers::Layer;
use crate::platform::{BlockedMode, yaw};
use crate::shape::{Pose, to_pose, vec3, vector};
use crate::water::{FLOAT_HEIGHT, SWIM_DEPTH};
use crate::world::{BodyId, BodyKind, Owner, PhysicsWorld, body_id, rapier_handle};

/// The gap the controller keeps between a capsule and what it touches, in meters.
pub(crate) const SKIN: f32 = 0.01;

/// How far below a capsule something still counts as touching it, in meters: the skin, and
/// a little for rounding.
pub(crate) const PROBE: f32 = SKIN + 0.002;

/// Overlaps shallower than this are left to collide and slide, in meters.
const OVERLAP: f32 = 1.0e-3;

/// The fastest a push-out moves a capsule, in m/s (ENG-PHYS, Overlap and push-out).
pub const MAX_PUSH_OUT_SPEED: f32 = 2.0;

/// How long a capsule may stay in an overlap before it counts as stuck, in seconds
/// (ENG-PHYS, Overlap and push-out).
pub const STUCK_AFTER: f32 = 2.0;

/// How far from a stuck capsule the navmesh point it is moved to may lie, in meters.
pub const RESCUE_REACH: f32 = 10.0;

/// A character's capsule, speeds, and limits (ENG-PHYS, Character movement). `Default` is the
/// engine's defaults.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CharacterSettings {
    /// Capsule radius, in meters.
    pub radius: f32,
    /// Standing capsule height, in meters.
    pub height: f32,
    /// Crouched capsule height, in meters.
    pub crouched_height: f32,
    /// Walking speed, in m/s: what the player's and NPCs' intents ask for when walking.
    pub walking_speed: f32,
    /// Running speed, in m/s: the fastest a character moves on foot.
    pub running_speed: f32,
    /// The fastest a crouched character moves, in m/s.
    pub crouched_speed: f32,
    /// Swimming speed, horizontal and vertical, in m/s.
    pub swimming_speed: f32,
    /// How high a jump lifts the capsule, in meters.
    pub jump_height: f32,
    /// The highest step the character climbs, and the deepest drop it stays grounded across.
    pub step_height: f32,
    /// The steepest walkable slope, in radians.
    pub max_slope: f32,
}

impl Default for CharacterSettings {
    fn default() -> Self {
        CharacterSettings {
            radius: 0.3,
            height: 1.8,
            crouched_height: 1.2,
            walking_speed: 1.4,
            running_speed: 5.0,
            crouched_speed: 1.0,
            swimming_speed: 1.5,
            jump_height: 1.0,
            step_height: 0.35,
            max_slope: 45f32.to_radians(),
        }
    }
}

/// What a character wants to do this tick: the only input of the controller (ENG-PHYS-017).
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct MovementIntent {
    /// Desired horizontal velocity in m/s; Y is ignored. The controller limits its length to
    /// the running speed, to the crouched speed while crouched, or to the swimming speed while
    /// swimming. Wading slows it (ENG-PHYS-053).
    pub velocity: Vec3,
    /// Swimming up (1) or down (−1), at that share of the swimming speed.
    pub vertical: f32,
    /// Jump, if grounded. A request for one tick: [`PhysicsWorld::move_characters`] clears it.
    pub jump: bool,
    /// Crouch, or stay crouched. False stands up once there is room, and so does swimming.
    pub crouch: bool,
    /// Root motion: the horizontal movement of this tick in meters, which replaces the
    /// velocity's and isn't limited by the speeds or slowed by wading; Y is ignored. The
    /// controller still collides and slides it (ENG-ANIM, Root motion).
    pub displacement: Option<Vec3>,
    /// How far the character turns about the vertical axis this tick, in radians,
    /// counterclockwise seen from above.
    pub turn: f32,
    /// An external velocity in m/s, such as knockback's, added to the velocity or the
    /// displacement's; the speeds don't limit it and wading doesn't slow it. Y is ignored.
    pub external: Vec3,
}

/// How a character is moving.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MovementMode {
    /// On walkable ground.
    Grounded,
    /// In the air or sliding down a slope too steep to walk.
    Falling,
    /// In water deeper than the swim depth (ENG-PHYS-012).
    Swimming,
}

/// The ground a character stands on.
#[derive(Clone, PartialEq, Debug)]
pub struct Ground {
    /// The body.
    pub body: BodyId,
    /// What it belongs to.
    pub owner: Owner,
    /// The surface normal below the capsule's axis.
    pub normal: Vec3,
}

/// A character's state after the last move. Its facing is the rotation of its pose, which a
/// platform it stands on turns with it (ENG-PHYS-015).
#[derive(Clone, PartialEq, Debug)]
pub struct CharacterState {
    /// How it moves.
    pub mode: MovementMode,
    /// Whether its capsule has the crouched height.
    pub crouched: bool,
    /// Vertical speed in m/s, positive up; zero while grounded or swimming.
    pub vertical_speed: f32,
    /// What it stands on, while grounded.
    pub ground: Option<Ground>,
}

/// Everything a new character needs.
#[derive(Clone, PartialEq, Debug)]
pub struct CharacterDesc {
    /// The lowest point of its capsule, in region space.
    pub position: Vec3,
    /// Capsule, speeds, and limits.
    pub settings: CharacterSettings,
    /// What query hits on it name.
    pub owner: Owner,
    /// Its persistent ID: characters move in this order, and it breaks the tie of two capsules
    /// on one axis (ENG-PHYS, Overlap and push-out).
    pub persistent_id: u64,
}

/// A character touched ground after falling.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Landing {
    /// The character.
    pub body: BodyId,
    /// Its downward speed at the start of the tick in which it touched ground, in m/s.
    pub impact_speed: f32,
}

pub(crate) struct Character {
    settings: CharacterSettings,
    persistent_id: u64,
    collider: rp::ColliderHandle,
    standing: rp::SharedShape,
    crouching: rp::SharedShape,
    intent: MovementIntent,
    state: CharacterState,
    /// Held: it takes no gravity and no intent, and stays where it is (ENG-PHYS-095).
    held: bool,
    /// The moves in a row that started in an overlap; a teleport starts the count over.
    overlapped: u32,
    /// The height its feet rise to, out of ground that rose around it (see `lift`).
    lift: Option<f32>,
}

impl Character {
    fn height(&self) -> f32 {
        if self.state.crouched {
            self.settings.crouched_height
        } else {
            self.settings.height
        }
    }

    fn shape(&self) -> &dyn rp::Shape {
        if self.state.crouched {
            &*self.crouching.0
        } else {
            &*self.standing.0
        }
    }

    pub(crate) fn order(&self, handle: rp::RigidBodyHandle) -> (u64, (u32, u32)) {
        (self.persistent_id, handle.into_raw_parts())
    }

    pub(crate) fn settings(&self) -> &CharacterSettings {
        &self.settings
    }

    pub(crate) fn is_held(&self) -> bool {
        self.held
    }

    pub(crate) fn is_swimming(&self) -> bool {
        self.state.mode == MovementMode::Swimming
    }

    /// The body it stands on, while grounded.
    pub(crate) fn stands_on(&self) -> Option<rp::RigidBodyHandle> {
        let ground = self.state.ground.as_ref()?;
        (self.state.mode == MovementMode::Grounded).then(|| rapier_handle(ground.body))
    }
}

/// A capsule of `radius` and total `height` around its center.
fn capsule(radius: f32, height: f32) -> rp::SharedShape {
    rp::SharedShape::capsule_y((height * 0.5 - radius).max(0.0), radius)
}

/// Whether a move that `reached` falls short of the `wanted` one.
fn short(reached: Vec3, wanted: Vec3) -> bool {
    reached.length() < wanted.length() - 1.0e-3
}

/// The pose of a capsule's center whose lowest point is at `feet`.
fn center(feet: Vec3, height: f32) -> rp::Pose {
    rp::Pose::from_translation(vector(feet + Vec3::Y * (height * 0.5)))
}

/// The launch speed whose jump, integrated tick by tick with semi-implicit Euler, peaks
/// exactly `height` above the start (ENG-PHYS-067).
fn launch_speed(height: f32, gravity: f32, dt: f32) -> f32 {
    let (h, g, dt) = (f64::from(height), f64::from(gravity), f64::from(dt));
    // After n ticks the capsule has risen n·v·dt − g·dt²·n(n+1)/2, highest at n = ⌊v / g·dt⌋.
    let apex = |v: f64| {
        let n = (v / (g * dt)).floor();
        n * v * dt - g * dt * dt * n * (n + 1.0) * 0.5
    };
    let (mut lo, mut hi) = (0.0, (2.0 * g * h).sqrt() + 2.0 * g * dt);
    for _ in 0..64 {
        let mid = 0.5 * (lo + hi);
        if apex(mid) < h {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    hi as f32
}

impl PhysicsWorld {
    /// Adds a character: a kinematic capsule on the character layer, grounded if it starts on
    /// walkable ground.
    pub fn add_character(&mut self, desc: CharacterDesc) -> BodyId {
        let s = desc.settings;
        let standing = capsule(s.radius, s.height);
        let body =
            rp::RigidBodyBuilder::kinematic_position_based().pose(to_pose(Pose::at(desc.position)));
        let handle = self.rapier.insert_body(body);
        let local = Pose::at(Vec3::Y * (s.height * 0.5));
        let collider = self.collider(
            standing.clone(),
            local,
            Layer::CHARACTER,
            false,
            BodyKind::Kinematic,
        );
        let collider = self.rapier.insert_collider(collider, Some(handle));
        self.owners.insert(handle, desc.owner);
        self.sync_colliders(handle);
        self.characters.insert(
            handle,
            Character {
                settings: s,
                persistent_id: desc.persistent_id,
                collider,
                standing,
                crouching: capsule(s.radius, s.crouched_height),
                intent: MovementIntent::default(),
                state: CharacterState {
                    mode: MovementMode::Falling,
                    crouched: false,
                    vertical_speed: 0.0,
                    ground: None,
                },
                held: false,
                overlapped: 0,
                lift: None,
            },
        );
        let ground = self.ground(handle, desc.position);
        let swims = self.depth(desc.position) > SWIM_DEPTH * s.height;
        if let Some(c) = self.characters.get_mut(&handle) {
            if swims {
                c.state.mode = MovementMode::Swimming;
            } else if ground.is_some() {
                c.state.mode = MovementMode::Grounded;
                c.state.ground = ground;
            }
        }
        body_id(handle)
    }

    /// Sets the intent the character moves by from the next [`Self::move_characters`] on.
    pub fn set_intent(&mut self, id: BodyId, intent: MovementIntent) {
        if let Some(c) = self.characters.get_mut(&rapier_handle(id)) {
            c.intent = intent;
        }
    }

    /// Holds or releases a character or loose object (ENG-PHYS, Loose objects): a held
    /// character takes no gravity and no intent and stays where it is, as an obstacle.
    /// Released, a falling one stands on the ground under its feet, if there is any. A held
    /// loose object is frozen in place and acts as a static body; released, it wakes and goes
    /// on with the velocity it had.
    pub fn set_held(&mut self, id: BodyId, held: bool) {
        let h = rapier_handle(id);
        if self.hold_loose(h, held) {
            return;
        }
        let Some(c) = self.characters.get_mut(&h) else {
            return;
        };
        if c.held == held {
            return;
        }
        c.held = held;
        if held || c.state.mode != MovementMode::Falling {
            return;
        }
        let Some(feet) = self.rapier.bodies.get(h).map(|b| vec3(b.translation())) else {
            return;
        };
        let ground = self.ground(h, feet);
        if let Some(c) = self.characters.get_mut(&h)
            && ground.is_some()
        {
            c.state.mode = MovementMode::Grounded;
            c.state.vertical_speed = 0.0;
            c.state.ground = ground;
        }
    }

    /// Restores a character's movement mode and vertical speed, as a save holds them
    /// (ENG-PHYS, Determinism and saves), so a loaded jump goes on. Grounded takes the ground
    /// under its feet, and falls without any; only falling keeps a vertical speed.
    pub fn restore_motion(&mut self, id: BodyId, mode: MovementMode, vertical_speed: f32) {
        let h = rapier_handle(id);
        let Some(feet) = self.rapier.bodies.get(h).map(|b| vec3(b.translation())) else {
            return;
        };
        let ground = match mode {
            MovementMode::Grounded => self.ground(h, feet),
            MovementMode::Falling | MovementMode::Swimming => None,
        };
        let Some(c) = self.characters.get_mut(&h) else {
            return;
        };
        c.state.ground = None;
        c.state.vertical_speed = 0.0;
        match (mode, ground) {
            (MovementMode::Grounded, Some(ground)) => {
                c.state.mode = MovementMode::Grounded;
                c.state.ground = Some(ground);
            }
            (MovementMode::Grounded, None) => c.state.mode = MovementMode::Falling,
            (MovementMode::Falling, _) => {
                c.state.mode = MovementMode::Falling;
                c.state.vertical_speed = vertical_speed;
            }
            (MovementMode::Swimming, _) => c.state.mode = MovementMode::Swimming,
        }
    }

    /// Whether the character or loose object is held; `None` if `id` is neither.
    pub fn is_held(&self, id: BodyId) -> Option<bool> {
        let h = rapier_handle(id);
        self.characters
            .get(&h)
            .map(|c| c.held)
            .or_else(|| self.loose_held(h))
    }

    /// The character's state after the last move; `None` if `id` is no character.
    pub fn character(&self, id: BodyId) -> Option<&CharacterState> {
        self.characters.get(&rapier_handle(id)).map(|c| &c.state)
    }

    /// The character's capsule radius and its current height, crouched or standing; `None` if
    /// `id` is no character. Its lowest point is the body's position.
    pub fn capsule_size(&self, id: BodyId) -> Option<(f32, f32)> {
        let c = self.characters.get(&rapier_handle(id))?;
        Some((c.settings.radius, c.height()))
    }

    /// The landings since the last call, in the order they happened.
    pub fn take_landings(&mut self) -> Vec<Landing> {
        std::mem::take(&mut self.landings)
    }

    /// The characters that became stuck since the last call, in order of persistent ID: their
    /// capsules started every move of the last [`STUCK_AFTER`] seconds in an overlap. Each is
    /// reported once, until it gets free or is teleported (ENG-PHYS, Overlap and push-out).
    pub fn take_stuck(&mut self) -> Vec<BodyId> {
        std::mem::take(&mut self.stuck)
    }

    /// Moves every character by its intent, in order of persistent ID: physics step P3. Each
    /// first moves with the platforms that moved in P1: the one it stands on carries it, and
    /// one in crush mode that it touches pushes it. Then each leaves any overlap it is in,
    /// measured before any character moves by its intent, and one that has been in an
    /// overlap for [`STUCK_AFTER`] is reported as stuck. Held characters don't move.
    pub fn move_characters(&mut self) {
        let mut order: Vec<_> = self
            .characters
            .iter()
            .filter(|(_, c)| !c.held)
            .map(|(&h, c)| (c.order(h), h))
            .collect();
        order.sort_unstable_by_key(|(key, _)| *key);
        if self.platforms.values().any(|p| p.moved.is_some()) {
            for &(_, h) in &order {
                self.ride(h);
            }
        }
        let pushes: Vec<Option<Vec3>> = order.iter().map(|&(_, h)| self.push_out(h)).collect();
        let stuck_after = (STUCK_AFTER / self.rapier.integration_parameters.dt).round() as u32;
        for (&(_, h), push) in order.iter().zip(pushes) {
            if let Some(c) = self.characters.get_mut(&h) {
                c.overlapped = if push.is_some() { c.overlapped + 1 } else { 0 };
                if c.overlapped == stuck_after {
                    self.stuck.push(body_id(h));
                }
            }
            let push = push.unwrap_or(Vec3::ZERO);
            if self.lifting(h) {
                self.rise(h, push);
            } else {
                self.move_character(h, push);
            }
        }
    }

    /// Starts the overlap count of a teleported character over.
    pub(crate) fn teleported(&mut self, h: rp::RigidBodyHandle) {
        if let Some(c) = self.characters.get_mut(&h) {
            c.overlapped = 0;
            c.lift = None;
        }
    }

    /// A filter for what a character collides with: solid colliders of the layers its layer
    /// collides with, except its own.
    fn solid(&self, h: rp::RigidBodyHandle) -> rp::QueryFilter<'static> {
        let groups = rp::InteractionGroups::new(
            rp::Group::from_bits_retain(Layer::CHARACTER.mask().0),
            rp::Group::from_bits_retain(self.layers.collision_mask(Layer::CHARACTER).0),
            rp::InteractionTestMode::And,
        );
        rp::QueryFilter::new()
            .exclude_sensors()
            .exclude_rigid_body(h)
            .groups(groups)
    }

    /// Whether the character `h` collides with the collider `co`: not with a platform that
    /// pinned it, until they separate (ENG-PHYS-079).
    fn touches(&self, h: rp::RigidBodyHandle, co: &rp::Collider) -> bool {
        self.crushed.is_empty() || co.parent().is_none_or(|p| !self.crushed.contains(h, p))
    }

    /// Moves the character with the platforms that moved in P1 (ENG-PHYS, Moving platforms):
    /// the one it stands on carries it and turns its facing, and each crushing one it touches
    /// pushes it by the platform's displacement. One that can't follow a crushing platform,
    /// because something solid is in the way, is crushed.
    fn ride(&mut self, h: rp::RigidBodyHandle) {
        let (Some(c), Some(body)) = (self.characters.get(&h), self.rapier.bodies.get(h)) else {
            return;
        };
        let height = c.height();
        let standing_on = c.stands_on();
        let (mut feet, mut facing) = (vec3(body.translation()), *body.rotation());
        if let Some(p) = standing_on
            && let Some((from, to, mode)) = self.platform_move(p)
        {
            let delta = to * from.inverse();
            let wanted = vec3(delta.transform_point(vector(feet))) - feet;
            let reached = self.follow(h, feet, wanted, p);
            feet += reached;
            facing = yaw(delta.rotation) * facing;
            self.set_feet(h, feet, facing);
            if mode == BlockedMode::Crush && short(reached, wanted) {
                self.crush(p, h);
            }
        }
        for p in self.crushing() {
            if Some(p) == standing_on || self.crushed.contains(p, h) || !self.overlapping(p, h) {
                continue;
            }
            let Some((from, to, _)) = self.platform_move(p) else {
                continue;
            };
            let middle = feet + Vec3::Y * (height * 0.5);
            let wanted = vec3((to * from.inverse()).transform_point(vector(middle))) - middle;
            let reached = self.follow(h, feet, wanted, p);
            feet += reached;
            self.set_feet(h, feet, facing);
            if short(reached, wanted) {
                self.crush(p, h);
            }
        }
    }

    /// How far the character gets moving by `wanted` with the platform `p`, which it ignores:
    /// it stops [`SKIN`] short of what is solid in front of it.
    fn follow(
        &self,
        h: rp::RigidBodyHandle,
        feet: Vec3,
        wanted: Vec3,
        p: rp::RigidBodyHandle,
    ) -> Vec3 {
        let Some(c) = self.characters.get(&h) else {
            return Vec3::ZERO;
        };
        let length = wanted.length();
        if length < 1.0e-6 {
            return Vec3::ZERO;
        }
        let free = |_: rp::ColliderHandle, co: &rp::Collider| {
            co.parent() != Some(p) && self.touches(h, co)
        };
        let queries = self
            .rapier
            .query_pipeline_with_filter(self.solid(h).predicate(&free));
        let pose = center(feet, c.height());
        wanted * (self.free_move(&queries, c.shape(), &pose, wanted, SKIN) / length)
    }

    /// Puts the character's capsule at `feet`, facing `facing`, and the query structure with it.
    fn set_feet(&mut self, h: rp::RigidBodyHandle, feet: Vec3, facing: rp::Rotation) {
        if let Some(b) = self.rapier.bodies.get_mut(h) {
            b.set_position(rp::Pose::from_parts(vector(feet), facing), true);
        }
        self.sync_colliders(h);
    }

    /// How far the character leaves its overlaps this tick: the shortest way out of solid
    /// geometry, half of it out of another character, at most [`MAX_PUSH_OUT_SPEED`]; `None`
    /// if it overlaps nothing.
    fn push_out(&self, h: rp::RigidBodyHandle) -> Option<Vec3> {
        if self.lifting(h) {
            return self.lift_push(h);
        }
        let (Some(c), Some(body)) = (self.characters.get(&h), self.rapier.bodies.get(h)) else {
            return None;
        };
        let feet = vec3(body.translation());
        let pose = center(feet, c.height());
        let touches = |_: rp::ColliderHandle, co: &rp::Collider| self.touches(h, co);
        let queries = self
            .rapier
            .query_pipeline_with_filter(self.solid(h).predicate(&touches));
        let aabb = c.shape().compute_aabb(&pose);
        let mut push = Vec3::ZERO;
        let mut overlaps = false;
        for (_, other) in queries.intersect_aabb_conservative(aabb) {
            let character = other
                .parent()
                .and_then(|p| Some((p, self.characters.get(&p)?, self.rapier.bodies.get(p)?)));
            if let Some((p, o, other_body)) = character {
                // Upright capsules: the shortest way apart is horizontal, between the axes. Side
                // by side, the axes give the depth too, since parry's contact misses the overlap
                // of two capsules at exactly the same height.
                let other_feet = vec3(other_body.translation());
                let apart = feet - other_feet;
                let apart = Vec3::new(apart.x, 0.0, apart.z);
                let depth = c.settings.radius + o.settings.radius - apart.length();
                let lowest = (feet.y + c.settings.radius).max(other_feet.y + o.settings.radius);
                let highest = (feet.y + c.height() - c.settings.radius)
                    .min(other_feet.y + o.height() - o.settings.radius);
                let overlapping = if lowest < highest {
                    depth > OVERLAP
                } else {
                    let pos12 = pose.inv_mul(other.position());
                    let contact = queries
                        .dispatcher
                        .contact(&pos12, c.shape(), other.shape(), 0.0);
                    matches!(contact, Ok(Some(contact)) if contact.dist <= -OVERLAP)
                };
                if !overlapping {
                    continue;
                }
                overlaps = true;
                let way = if apart.length() < OVERLAP {
                    // One axis: no shortest way, so along x, the higher ID toward +x.
                    if c.order(h) > o.order(p) {
                        Vec3::X
                    } else {
                        -Vec3::X
                    }
                } else {
                    apart / apart.length()
                };
                push += way * (0.5 * depth.max(0.0));
                continue;
            }
            let pos12 = pose.inv_mul(other.position());
            let Ok(Some(contact)) =
                queries
                    .dispatcher
                    .contact(&pos12, c.shape(), other.shape(), 0.0)
            else {
                continue;
            };
            if contact.dist > -OVERLAP {
                continue;
            }
            overlaps = true;
            push += -vec3(pose.rotation * contact.normal1) * -contact.dist;
        }
        let limit = MAX_PUSH_OUT_SPEED * self.rapier.integration_parameters.dt;
        let push = if push.length() > limit {
            push * (limit / push.length())
        } else {
            push
        };
        overlaps.then_some(push)
    }

    fn move_character(&mut self, h: rp::RigidBodyHandle, push: Vec3) {
        let dt = self.rapier.integration_parameters.dt;
        let gravity = -self.rapier.gravity.y;
        let (Some(c), Some(body)) = (self.characters.get(&h), self.rapier.bodies.get(h)) else {
            return;
        };
        let (s, intent, mut state) = (c.settings, c.intent, c.state.clone());
        let mut feet = vec3(body.translation()) + push;
        let swim_depth = SWIM_DEPTH * s.height;

        let swimming = state.mode == MovementMode::Swimming;
        let crouched =
            (intent.crouch && !swimming) || (state.crouched && !self.room_to_stand(h, feet));
        if crouched != state.crouched {
            self.set_crouched(h, crouched);
        }
        state.crouched = crouched;

        if swimming {
            feet = self.swim(h, feet, &intent, &s);
            // It stops swimming only on walkable ground shallower than the swim depth, or
            // once it is out of the water, as when the water drains away beneath it.
            let depth = self.depth(feet);
            let ground = self.ground(h, feet);
            state.mode = if depth > swim_depth {
                MovementMode::Swimming
            } else if ground.is_some() {
                MovementMode::Grounded
            } else if depth > 0.0 {
                MovementMode::Swimming
            } else {
                MovementMode::Falling
            };
            state.ground = ground.filter(|_| state.mode == MovementMode::Grounded);
            state.vertical_speed = 0.0;
            self.place(h, feet, state);
            return;
        }

        let top = if crouched {
            s.crouched_speed
        } else {
            s.running_speed
        };
        let mut velocity = Vec3::new(intent.velocity.x, 0.0, intent.velocity.z);
        if velocity.length() > top {
            velocity *= top / velocity.length();
        }
        // Wading: the speed falls linearly with depth, to half at the swim depth.
        velocity *= 1.0 - 0.5 * (self.depth(feet) / swim_depth).clamp(0.0, 1.0);
        if let Some(d) = intent.displacement {
            velocity = Vec3::new(d.x, 0.0, d.z) / dt;
        }
        velocity += Vec3::new(intent.external.x, 0.0, intent.external.z);

        let grounded = state.mode == MovementMode::Grounded;
        let jumped = grounded && intent.jump;
        let start_speed = state.vertical_speed;
        let mut vertical = if jumped {
            launch_speed(s.jump_height, gravity, dt)
        } else if grounded {
            0.0
        } else {
            state.vertical_speed
        };
        if jumped || !grounded {
            // Semi-implicit Euler: the speed first, then the position by the new speed.
            vertical -= gravity * dt;
        }
        let on_ground = grounded && !jumped;

        // The intent and gravity move the capsule in two passes, so walking against a steep
        // slope doesn't hold the character up on it.
        let mut hits = Vec::new();
        let walked = self.slide(h, feet, velocity * dt, &s, on_ground, Some(&mut hits));
        self.push(velocity, &hits);
        feet += walked;
        // A step or an upward slope raised the capsule: it stays on the ground it climbed.
        let climbed = on_ground && walked.y > 1.0e-4;
        if on_ground
            && !climbed
            && let Some(drop) = self.cast_down(h, feet, s.step_height)
        {
            feet -= Vec3::Y * drop;
        }
        if !on_ground {
            let fell = self.slide(h, feet, Vec3::Y * (vertical * dt), &s, false, None);
            feet += fell;
            if vertical > 0.0 {
                // A ceiling stops the rise.
                vertical = vertical.min(fell.y / dt);
            } else if fell.y > -1.0e-5 {
                // Resting where nothing slides it down: no speed builds up.
                vertical = 0.0;
            }
        }

        let ground = if vertical > 0.0 {
            None
        } else if climbed {
            self.ground(h, feet).or(state.ground.clone())
        } else {
            self.ground(h, feet)
        };
        if self.depth(feet) > swim_depth {
            state.mode = MovementMode::Swimming;
            state.vertical_speed = 0.0;
            state.ground = None;
            self.place(h, feet, state);
            return;
        }
        if ground.is_some() {
            if !grounded {
                self.landings.push(Landing {
                    body: body_id(h),
                    impact_speed: (-start_speed).max(0.0),
                });
            }
            state.mode = MovementMode::Grounded;
            vertical = 0.0;
        } else {
            state.mode = MovementMode::Falling;
        }
        state.vertical_speed = vertical;
        state.ground = ground;
        self.place(h, feet, state);
    }

    /// Raises the velocity along the contact normal of each loose object below the push limit
    /// that the character walking at `velocity` ran into, to the character's speed along it,
    /// never beyond (ENG-PHYS, Pushing loose objects). Heavier ones block it like a wall, and
    /// so do held ones; one the cap put to sleep wakes.
    fn push(&mut self, velocity: Vec3, hits: &[CharacterCollision]) {
        for hit in hits {
            let Some(o) = self
                .rapier
                .colliders
                .get(hit.handle)
                .and_then(|c| c.parent())
            else {
                continue;
            };
            if self.loose.get(&o).is_none_or(|l| l.mass >= self.push_limit) {
                continue;
            }
            self.wake_capped(o);
            if self.loose_held(o) == Some(true) {
                continue;
            }
            // The hit's normal points out of the object, toward the character.
            let normal = -vec3(hit.hit.normal1);
            let wanted = velocity.dot(normal);
            let Some(b) = self.rapier.bodies.get_mut(o) else {
                continue;
            };
            let v = vec3(b.linvel());
            let along = v.dot(normal);
            if wanted > 0.0 && along < wanted {
                b.set_linvel(vector(v + normal * (wanted - along)), true);
            }
        }
    }

    /// Puts the character's capsule at `feet` with its new state, turned by its intent's
    /// turn, and clears its jump.
    fn place(&mut self, h: rp::RigidBodyHandle, feet: Vec3, state: CharacterState) {
        let turn = self.characters.get(&h).map_or(0.0, |c| c.intent.turn);
        let facing = self
            .rapier
            .bodies
            .get(h)
            .map_or(rp::Rotation::IDENTITY, |b| *b.rotation());
        let facing = if turn == 0.0 {
            facing
        } else {
            (rp::Rotation::from_rotation_y(turn) * facing).normalize()
        };
        self.set_feet(h, feet, facing);
        if let Some(c) = self.characters.get_mut(&h) {
            c.state = state;
            c.intent.jump = false;
        }
    }

    /// Moves a swimmer by its intent's horizontal velocity and vertical axis, at most at the
    /// swimming speed, and never above the float height: one floating higher, because it just
    /// entered the water or the surface fell, sinks at the swimming speed. Steps climb as on
    /// foot, so a swimmer gets out wherever steps or a slope reach within step height of the
    /// shore. Returns where its feet end.
    fn swim(
        &self,
        h: rp::RigidBodyHandle,
        feet: Vec3,
        intent: &MovementIntent,
        s: &CharacterSettings,
    ) -> Vec3 {
        let dt = self.rapier.integration_parameters.dt;
        let mut velocity = Vec3::new(intent.velocity.x, 0.0, intent.velocity.z);
        if velocity.length() > s.swimming_speed {
            velocity *= s.swimming_speed / velocity.length();
        }
        if let Some(d) = intent.displacement {
            velocity = Vec3::new(d.x, 0.0, d.z) / dt;
        }
        velocity += Vec3::new(intent.external.x, 0.0, intent.external.z);
        let walked = self.slide(h, feet, velocity * dt, s, true, None);
        let feet = feet + walked;
        let sink = -s.swimming_speed * dt;
        let rise = intent.vertical.clamp(-1.0, 1.0) * s.swimming_speed * dt;
        let rise = match self.surface_over(feet) {
            // The float height counts from the standing capsule's top, crouched or not.
            Some(surface) => rise.min((surface + FLOAT_HEIGHT - (feet.y + s.height)).max(sink)),
            None => sink,
        };
        if rise >= 0.0 {
            feet + self.slide(h, feet, Vec3::Y * rise, s, false, None)
        } else if walked.y > 1.0e-4 {
            // It stays on the step or slope it just climbed, as a walker does.
            feet
        } else {
            // Straight down until it touches something, so it doesn't slide off a step's edge.
            feet - Vec3::Y * self.cast_down(h, feet, -rise).unwrap_or(-rise)
        }
    }

    /// Collide and slide by `desired`, climbing steps when `on_ground`: the translation
    /// reached. What it runs into goes to `hits`.
    fn slide(
        &self,
        h: rp::RigidBodyHandle,
        feet: Vec3,
        desired: Vec3,
        s: &CharacterSettings,
        on_ground: bool,
        mut hits: Option<&mut Vec<CharacterCollision>>,
    ) -> Vec3 {
        let Some(c) = self.characters.get(&h) else {
            return Vec3::ZERO;
        };
        if desired.length() < 1.0e-6 {
            // Rapier pushes out of overlaps when asked to stay put; push-out is ours.
            return Vec3::ZERO;
        }
        let controller = KinematicCharacterController {
            up: rp::Vector::Y,
            offset: CharacterLength::Absolute(SKIN),
            slide: true,
            autostep: on_ground.then_some(CharacterAutostep {
                max_height: CharacterLength::Absolute(s.step_height),
                // The axis must reach the step, as it must stand over ground (see `ground`).
                min_width: CharacterLength::Absolute(s.radius),
                include_dynamic_bodies: false,
            }),
            max_slope_climb_angle: s.max_slope,
            min_slope_slide_angle: s.max_slope,
            snap_to_ground: None,
            normal_nudge_factor: 1.0e-4,
        };
        let touches = |_: rp::ColliderHandle, co: &rp::Collider| self.touches(h, co);
        let queries = self
            .rapier
            .query_pipeline_with_filter(self.solid(h).predicate(&touches));
        let movement = controller.move_shape(
            self.rapier.integration_parameters.dt,
            &queries,
            c.shape(),
            &center(feet, c.height()),
            vector(desired),
            |hit| {
                if let Some(hits) = hits.as_deref_mut() {
                    hits.push(hit);
                }
            },
        );
        vec3(movement.translation)
    }

    /// How far the capsule can move down, up to `distance`, before it touches something solid;
    /// `None` if nothing is that close.
    fn cast_down(&self, h: rp::RigidBodyHandle, feet: Vec3, distance: f32) -> Option<f32> {
        let c = self.characters.get(&h)?;
        let touches = |_: rp::ColliderHandle, co: &rp::Collider| self.touches(h, co);
        let queries = self
            .rapier
            .query_pipeline_with_filter(self.solid(h).predicate(&touches));
        // The cast starts clear of the ground's skin: from within it, parry's cast can miss
        // the ground under it and find it far lower, as 0.125 m under a capsule touching a
        // 40 m slab, which sank the capsule into it.
        let lift = 2.0 * SKIN;
        let options = ShapeCastOptions {
            max_time_of_impact: distance + lift,
            target_distance: SKIN,
            stop_at_penetration: false,
            compute_impact_geometry_on_penetration: true,
        };
        let pose = center(feet + Vec3::Y * lift, c.height());
        let (_, hit) = queries.cast_shape(&pose, -rp::Vector::Y, c.shape(), options)?;
        Some((hit.time_of_impact - lift).max(0.0))
    }

    /// The walkable ground the character stands on with its lowest point at `feet`. The
    /// capsule must touch something from above, and the ground below its axis must be
    /// walkable and at most the step height below the highest point it touches. So a
    /// character on a stair edge stands, one past the edge of a deeper drop falls, and one on
    /// a slope steeper than the limit slides.
    fn ground(&self, h: rp::RigidBodyHandle, feet: Vec3) -> Option<Ground> {
        let c = self.characters.get(&h)?;
        let not_character = |_: rp::ColliderHandle, co: &rp::Collider| -> bool {
            co.parent()
                .is_none_or(|p| !self.characters.contains_key(&p))
                && self.touches(h, co)
        };
        let filter = self.solid(h).predicate(&not_character);
        let queries = self.rapier.query_pipeline_with_filter(filter);
        let height = c.height();
        let pose = center(feet, height);
        let aabb = c.shape().compute_aabb(&pose).loosened(PROBE);
        let mut support: Option<f32> = None;
        let mut manifolds: Vec<ContactManifold<(), ()>> = Vec::new();
        for (_, other) in queries.intersect_aabb_conservative(aabb) {
            manifolds.clear();
            let pos12 = pose.inv_mul(other.position());
            let found = DefaultQueryDispatcher.contact_manifolds(
                &pos12,
                c.shape(),
                other.shape(),
                PROBE,
                &mut manifolds,
                &mut None,
            );
            if found.is_err() {
                continue;
            }
            for m in &manifolds {
                if -(pose.rotation * m.local_n1).y <= 1.0e-3 {
                    continue;
                }
                for point in m.points.iter().filter(|p| p.dist <= PROBE) {
                    let y = pose.transform_point(point.local_p1).y;
                    support = Some(support.map_or(y, |s| s.max(y)));
                }
            }
        }
        let support = support?;
        let origin = feet + Vec3::Y * (height * 0.5);
        let reach = origin.y - (support - c.settings.step_height);
        let ray = rp::Ray::new(vector(origin), -rp::Vector::Y);
        let (collider, hit) = queries.cast_ray_and_get_normal(&ray, reach, true)?;
        if hit.normal.y < c.settings.max_slope.cos() {
            return None;
        }
        let parent = self.rapier.colliders.get(collider)?.parent()?;
        Some(Ground {
            body: body_id(parent),
            owner: self.owners.get(&parent)?.clone(),
            normal: vec3(hit.normal),
        })
    }

    /// Whether the standing capsule fits with its lowest point at `feet`.
    fn room_to_stand(&self, h: rp::RigidBodyHandle, feet: Vec3) -> bool {
        let Some(c) = self.characters.get(&h) else {
            return false;
        };
        let touches = |_: rp::ColliderHandle, co: &rp::Collider| self.touches(h, co);
        let queries = self
            .rapier
            .query_pipeline_with_filter(self.solid(h).predicate(&touches));
        let pose = center(feet, c.settings.height);
        queries
            .intersect_shape(pose, &*c.standing.0)
            .next()
            .is_none()
    }

    fn set_crouched(&mut self, h: rp::RigidBodyHandle, crouched: bool) {
        let Some(c) = self.characters.get_mut(&h) else {
            return;
        };
        c.state.crouched = crouched;
        let (shape, height) = if crouched {
            (c.crouching.clone(), c.settings.crouched_height)
        } else {
            (c.standing.clone(), c.settings.height)
        };
        if let Some(co) = self.rapier.colliders.get_mut(c.collider) {
            co.set_shape(shape);
            co.set_position_wrt_parent(to_pose(Pose::at(Vec3::Y * (height * 0.5))));
        }
        self.sync_colliders(h);
    }
}

mod lift;
mod rescue;

#[cfg(test)]
mod push_tests;
#[cfg(test)]
mod tests;
