//! The physics world of the active region: bodies, the solver step, and queries (ENG-PHYS,
//! Rigid bodies; Collision layers and queries; Determinism and saves).

use std::collections::HashMap;
use std::sync::Arc;

use mudwright_assets::AssetId;
use mudwright_core::Handle;
use mudwright_core::math::Vec3;
use mudwright_terrain::LayerMap;
use rapier3d::prelude as rp;

use crate::character::{Character, Landing};
use crate::layers::{Layer, LayerMask, Layers};
use crate::loose::{Frozen, Touches};
use crate::nav::Navmesh;
use crate::platform::{Crushed, CrushedPairs, Platform};
use crate::shape::{Pose, QueryShape, Shape, ShapeError, from_pose, to_pose, vec3, vector};
use crate::terrain::TerrainField;
use crate::water::Loose;

/// The engine's default gravity, in m/s² (ENG-PHYS, Character movement).
pub const GRAVITY: f32 = 9.81;

/// A loose object's mass when nothing sets it, in kg.
pub const DEFAULT_MASS: f32 = 1.0;

/// The push limit when the game sets none, in kg (ENG-PHYS, Pushing loose objects).
pub const DEFAULT_PUSH_LIMIT: f32 = 80.0;

/// Kind marker of [`BodyId`].
pub enum BodyMarker {}
/// A body in the physics world.
pub type BodyId = Handle<BodyMarker>;

/// How a body moves (ENG-PHYS, Rigid bodies).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BodyKind {
    /// Never moves: scenery, terrain.
    Static,
    /// Moved by code: characters, doors, moving platforms.
    Kinematic,
    /// Moved by the solver, with continuous collision detection: loose objects.
    Dynamic,
}

/// What a collider belongs to, as a query hit names it.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Owner {
    /// An entity, by the bits of its handle (the world layer's entity ID).
    Entity(u64),
    /// A scenery item of an area.
    Scenery {
        /// The area's name.
        area: Arc<str>,
        /// The item's index in the area's scenery.
        item: u32,
        /// The item's collision asset.
        asset: AssetId,
    },
    /// The region's terrain.
    Terrain,
}

/// Everything a new body needs.
#[derive(Clone, PartialEq, Debug)]
pub struct BodyDesc {
    /// How it moves.
    pub kind: BodyKind,
    /// Where it starts.
    pub pose: Pose,
    /// Its shapes, each placed in the body's space; each becomes one collider.
    pub parts: Vec<(Pose, Shape)>,
    /// The uniform scale of its world transform when created (ENG-PHYS, Collision shapes).
    pub scale: f32,
    /// The collision layer of all its colliders.
    pub layer: Layer,
    /// What query hits on it name.
    pub owner: Owner,
    /// Mass in kg, for a dynamic body.
    pub mass: f32,
}

impl BodyDesc {
    /// A body of one shape, unscaled, with the default mass.
    pub fn new(kind: BodyKind, pose: Pose, shape: Shape, layer: Layer, owner: Owner) -> Self {
        BodyDesc {
            kind,
            pose,
            parts: vec![(Pose::IDENTITY, shape)],
            scale: 1.0,
            layer,
            owner,
            mass: DEFAULT_MASS,
        }
    }
}

/// Which colliders a query sees.
#[derive(Clone, Copy, Debug)]
pub struct QueryFilter<'a> {
    /// The layers it sees.
    pub layers: LayerMask,
    /// Entities it never sees, such as the asker, by the bits of their handles.
    pub exclude: &'a [u64],
}

impl QueryFilter<'_> {
    /// Sees `layers`, excluding no entity.
    pub fn layers(layers: LayerMask) -> QueryFilter<'static> {
        QueryFilter {
            layers,
            exclude: &[],
        }
    }
}

/// What a ray or shape cast hit.
#[derive(Clone, PartialEq, Debug)]
pub struct Hit {
    /// The body hit.
    pub body: BodyId,
    /// What it belongs to.
    pub owner: Owner,
    /// The hit point, in region space.
    pub point: Vec3,
    /// The surface normal at the hit point, pointing out of the hit body.
    pub normal: Vec3,
    /// How far the ray or shape travelled to the hit, in meters.
    pub distance: f32,
    /// For a hit on the terrain: the strongest terrain layer at the weight point nearest the
    /// hit (ENG-TER-017); `None` for anything else, and beyond the terrain's grid.
    pub terrain_layer: Option<u8>,
}

/// What a sweep along a path of poses hit ([`PhysicsWorld::sweep_shape`]).
#[derive(Clone, PartialEq, Debug)]
pub struct SweepHit {
    /// The hit; its `distance` is how far the shape's center travelled along the path.
    pub hit: Hit,
    /// Where along the path: the index of the pose its leg starts from, plus the fraction of
    /// that leg.
    pub at: f32,
    /// The contact point in the shape's own space.
    pub local: Vec3,
}

/// The physics world of the active region.
pub struct PhysicsWorld {
    pub(crate) rapier: rp::PhysicsWorld,
    pub(crate) layers: Layers,
    pub(crate) owners: HashMap<rp::RigidBodyHandle, Owner>,
    pub(crate) characters: HashMap<rp::RigidBodyHandle, Character>,
    pub(crate) landings: Vec<Landing>,
    /// Characters reported stuck and not yet taken.
    pub(crate) stuck: Vec<BodyId>,
    /// Water bodies and the heights of their surfaces.
    pub(crate) waters: HashMap<rp::RigidBodyHandle, f32>,
    /// Terrain bodies and their maps of the strongest layer at each weight point.
    pub(crate) terrain_layers: HashMap<rp::RigidBodyHandle, Arc<LayerMap>>,
    /// Dynamic bodies: loose objects.
    pub(crate) loose: HashMap<rp::RigidBodyHandle, Loose>,
    /// Kinematic bodies other than characters: moving platforms and doors.
    pub(crate) platforms: HashMap<rp::RigidBodyHandle, Platform>,
    /// Platforms and what they pinned, which don't collide until they separate.
    pub(crate) crushed: CrushedPairs,
    /// Crushed events not yet taken.
    pub(crate) crushes: Vec<Crushed>,
    /// Loose objects of this mass or more block characters instead of being pushed, in kg.
    pub(crate) push_limit: f32,
    /// Where the player is, for the cap on awake loose objects.
    pub(crate) focus: Vec3,
    /// The contacts that started in the last step.
    pub(crate) touches: Touches,
    /// The navmesh of built tiles.
    pub(crate) navmesh: Navmesh,
}

impl PhysicsWorld {
    /// An empty world with the layer table `layers`, stepping by `tick` seconds.
    pub fn new(layers: Layers, tick: f32) -> Self {
        let mut rapier = rp::PhysicsWorld::new();
        rapier.gravity = rp::Vector::new(0.0, -GRAVITY, 0.0);
        rapier.integration_parameters.dt = tick;
        PhysicsWorld {
            rapier,
            layers,
            owners: HashMap::new(),
            characters: HashMap::new(),
            landings: Vec::new(),
            stuck: Vec::new(),
            waters: HashMap::new(),
            terrain_layers: HashMap::new(),
            loose: HashMap::new(),
            platforms: HashMap::new(),
            crushed: CrushedPairs::default(),
            crushes: Vec::new(),
            push_limit: DEFAULT_PUSH_LIMIT,
            focus: Vec3::ZERO,
            touches: Touches::default(),
            navmesh: Navmesh::default(),
        }
    }

    /// Sets the push limit: a character pushes loose objects lighter than `kg` and is blocked
    /// by heavier ones (ENG-PHYS-014, ENG-PHYS-069).
    pub fn set_push_limit(&mut self, kg: f32) {
        self.push_limit = kg;
    }

    /// The push limit, in kg.
    pub fn push_limit(&self) -> f32 {
        self.push_limit
    }

    /// The length of one step, in seconds.
    pub fn tick_length(&self) -> f32 {
        self.rapier.integration_parameters.dt
    }

    /// The layer table.
    pub fn layers(&self) -> &Layers {
        &self.layers
    }

    /// Adds a body. A triangle mesh or height field can't be dynamic or a sensor.
    pub fn add_body(&mut self, desc: BodyDesc) -> Result<BodyId, ShapeError> {
        let sensor = self.layers.is_sensor(desc.layer);
        let needs_inside = sensor || desc.kind == BodyKind::Dynamic;
        if desc.parts.is_empty() {
            return Err(ShapeError::Empty);
        }
        let mut colliders = Vec::with_capacity(desc.parts.len());
        for (part, shape) in &desc.parts {
            if needs_inside && !shape.has_inside() {
                return Err(ShapeError::NoInside);
            }
            let (shared, offset) = shape.to_rapier(desc.scale)?;
            let local = Pose {
                position: part.position * desc.scale + part.rotation * offset,
                rotation: part.rotation,
            };
            colliders.push(self.collider(shared, local, desc.layer, sensor, desc.kind));
        }
        let body = match desc.kind {
            BodyKind::Static => rp::RigidBodyBuilder::fixed(),
            BodyKind::Kinematic => rp::RigidBodyBuilder::kinematic_position_based(),
            BodyKind::Dynamic => rp::RigidBodyBuilder::dynamic()
                .ccd_enabled(true)
                .additional_mass(desc.mass),
        }
        .pose(to_pose(desc.pose));
        let handle = self.rapier.insert_body(body);
        let colliders: Vec<_> = colliders
            .into_iter()
            .map(|c| self.rapier.insert_collider(c, Some(handle)))
            .collect();
        match desc.kind {
            BodyKind::Dynamic => {
                let loose = Loose::new(&self.rapier, desc.mass, &colliders);
                self.loose.insert(handle, loose);
            }
            BodyKind::Kinematic => {
                self.platforms.insert(handle, Platform::default());
            }
            BodyKind::Static => {}
        }
        self.owners.insert(handle, desc.owner);
        self.sync_colliders(handle);
        self.note_nav_change(handle);
        Ok(body_id(handle))
    }

    /// Adds the region's terrain: one static height field on `layer`, whose hits name the
    /// terrain and the strongest layer from `layers` (ENG-TER, Collision). The field moves in;
    /// nothing is copied.
    pub fn add_terrain(
        &mut self,
        field: TerrainField,
        layers: Arc<LayerMap>,
        layer: Layer,
    ) -> Result<BodyId, ShapeError> {
        let origin = field.origin();
        let id = self.add_body(BodyDesc::new(
            BodyKind::Static,
            Pose::at(Vec3::new(origin[0], 0.0, origin[1])),
            Shape::Terrain(field),
            layer,
            Owner::Terrain,
        ))?;
        self.terrain_layers.insert(rapier_handle(id), layers);
        Ok(id)
    }

    /// Gives the terrain body `id` the field `field` in place of its own, as a terrain
    /// stroke's preview does (ENG-EDIT, Terrain sculpt and paint); the navmesh tiles under
    /// `changed`, the rectangle seen from above whose heights changed (min X, min Z, max X,
    /// max Z), are rebuilt. False if `id` is no terrain body.
    #[cfg(feature = "editor")]
    pub fn set_terrain_field(
        &mut self,
        id: BodyId,
        field: TerrainField,
        changed: [f32; 4],
    ) -> bool {
        let handle = rapier_handle(id);
        if !self.terrain_layers.contains_key(&handle) {
            return false;
        }
        let Some(&c) = self
            .rapier
            .bodies
            .get(handle)
            .and_then(|b| b.colliders().first())
        else {
            return false;
        };
        let prediction = self.rapier.integration_parameters.prediction_distance();
        let Some(collider) = self.rapier.colliders.get_mut(c) else {
            return false;
        };
        collider.set_shape(field.to_rapier().0);
        let aabb = collider.compute_collision_aabb(prediction);
        self.rapier
            .broad_phase
            .set_aabb(&self.rapier.integration_parameters, c, aabb);
        if self.is_nav_input(handle) {
            self.note_nav_rect(changed);
        }
        true
    }

    pub(crate) fn collider(
        &self,
        shape: rp::SharedShape,
        local: Pose,
        layer: Layer,
        sensor: bool,
        kind: BodyKind,
    ) -> rp::ColliderBuilder {
        let groups = rp::InteractionGroups::new(
            rp::Group::from_bits_retain(layer.mask().0),
            rp::Group::from_bits_retain(self.layers.interacts(layer)),
            rp::InteractionTestMode::And,
        );
        let mut c = rp::ColliderBuilder::new(shape)
            .position(to_pose(local))
            .collision_groups(groups)
            .user_data(u128::from(layer.index()));
        if kind == BodyKind::Dynamic {
            // The body's mass is set on the body; colliders give only its shape (ENG-PHYS,
            // Loose objects). The solver asks before it lets one touch a crushing platform,
            // and reports the contacts it starts, which wake a capped one.
            c = c
                .density(0.0)
                .active_hooks(rp::ActiveHooks::FILTER_CONTACT_PAIRS)
                .active_events(rp::ActiveEvents::COLLISION_EVENTS);
        }
        if sensor {
            // Sensors sit on static bodies and detect kinematic characters as well as
            // dynamic loose objects.
            c = c.sensor(true).active_collision_types(
                rp::ActiveCollisionTypes::default()
                    | rp::ActiveCollisionTypes::KINEMATIC_FIXED
                    | rp::ActiveCollisionTypes::KINEMATIC_KINEMATIC,
            );
        }
        c
    }

    /// Removes a body and its colliders, or a character; false if it doesn't exist.
    pub fn remove_body(&mut self, id: BodyId) -> bool {
        let handle = rapier_handle(id);
        self.note_nav_change(handle);
        self.owners.remove(&handle);
        self.characters.remove(&handle);
        self.waters.remove(&handle);
        self.terrain_layers.remove(&handle);
        self.loose.remove(&handle);
        self.platforms.remove(&handle);
        self.crushed.forget(handle);
        self.rapier.remove_body(handle).is_some()
    }

    /// The number of bodies.
    pub fn body_count(&self) -> usize {
        self.rapier.bodies.len()
    }

    /// What `id` belongs to.
    pub fn owner(&self, id: BodyId) -> Option<&Owner> {
        self.owners.get(&rapier_handle(id))
    }

    /// The body's pose after the last step.
    pub fn pose(&self, id: BodyId) -> Option<Pose> {
        self.body(id).map(|b| from_pose(b.position()))
    }

    /// The body's linear velocity, in m/s; a platform's or a door's is that of its move in
    /// the last step.
    pub fn linear_velocity(&self, id: BodyId) -> Option<Vec3> {
        match self.platforms.get(&rapier_handle(id)) {
            Some(p) => Some(p.velocity.0),
            None => self.body(id).map(|b| vec3(b.linvel())),
        }
    }

    /// The body's angular velocity, in rad/s about each axis; a platform's or a door's is that
    /// of its move in the last step.
    pub fn angular_velocity(&self, id: BodyId) -> Option<Vec3> {
        match self.platforms.get(&rapier_handle(id)) {
            Some(p) => Some(p.velocity.1),
            None => self.body(id).map(|b| vec3(b.angvel())),
        }
    }

    /// Sets a dynamic body's linear and angular velocity, waking it. A held loose object goes
    /// on with it once released.
    pub fn set_velocity(&mut self, id: BodyId, linear: Vec3, angular: Vec3) {
        if self.set_held_velocity(id, linear, angular) {
            return;
        }
        self.wake_capped(rapier_handle(id));
        if let Some(b) = self.rapier.bodies.get_mut(rapier_handle(id)) {
            b.set_linvel(vector(linear), true);
            b.set_angvel(vector(angular), true);
        }
    }

    /// Moves a kinematic body to `pose` over the next step, pushing loose objects in its way,
    /// without a platform's sweep and riders ([`Self::set_platform_target`]).
    pub fn move_kinematic(&mut self, id: BodyId, pose: Pose) {
        if let Some(b) = self.rapier.bodies.get_mut(rapier_handle(id)) {
            b.set_next_kinematic_position(to_pose(pose));
        }
    }

    /// Places a body at `pose` at once, without sweeping: a teleport. Queries see it there
    /// at once.
    pub fn set_pose(&mut self, id: BodyId, pose: Pose) {
        let handle = rapier_handle(id);
        self.note_nav_change(handle);
        if let Some(b) = self.rapier.bodies.get_mut(handle) {
            b.set_position(to_pose(pose), true);
            self.sync_colliders(handle);
            self.note_nav_change(handle);
        }
        self.teleported(handle);
    }

    /// Moves the body's colliders to its current pose in the query structure, so queries
    /// before the next step see them where the body is.
    pub(crate) fn sync_colliders(&mut self, handle: rp::RigidBodyHandle) {
        if let Some(body) = self.rapier.bodies.get(handle) {
            let pose = *body.position();
            self.place_colliders(handle, pose);
        }
    }

    /// Moves the body's colliders to `pose` in the query structure, leaving the body where
    /// it is: a platform's colliders between its P1 move and the solver step.
    pub(crate) fn place_colliders(&mut self, handle: rp::RigidBodyHandle, pose: rp::Pose) {
        let Some(body) = self.rapier.bodies.get(handle) else {
            return;
        };
        let prediction = self.rapier.integration_parameters.prediction_distance();
        for &c in body.colliders() {
            let Some(collider) = self.rapier.colliders.get_mut(c) else {
                continue;
            };
            if let Some(local) = collider.position_wrt_parent() {
                let world = pose * *local;
                collider.set_position(world);
            }
            let aabb = collider.compute_collision_aabb(prediction);
            self.rapier
                .broad_phase
                .set_aabb(&self.rapier.integration_parameters, c, aabb);
        }
    }

    /// Whether a dynamic body is asleep: a loose object put to sleep by the cap on awake loose
    /// objects is; a held one isn't.
    pub fn is_sleeping(&self, id: BodyId) -> Option<bool> {
        match self.loose.get(&rapier_handle(id)).and_then(|l| l.frozen) {
            Some(Frozen::Capped) => Some(true),
            Some(Frozen::Held { .. }) => Some(false),
            None => self.body(id).map(|b| b.is_sleeping()),
        }
    }

    /// Advances the world by one tick, on the calling thread: physics step P4. Loose objects
    /// in water float first. Platforms moved in P1 go from their old pose to their new one,
    /// so the solver carries and pushes loose objects at their speed. At most
    /// [`crate::MAX_AWAKE`] loose objects are awake before and after it; one that the cap put
    /// to sleep wakes when something moving starts touching it.
    pub fn step(&mut self) {
        self.cap_awake();
        self.float_loose_objects();
        let dt = self.tick_length();
        let mut moved: Vec<_> = self
            .platforms
            .iter_mut()
            .filter_map(|(&h, p)| {
                let m = p.moved.take();
                p.velocity = m.map_or((Vec3::ZERO, Vec3::ZERO), |(from, to)| {
                    crate::platform::velocity(&from, &to, dt)
                });
                m.map(|_| h)
            })
            .collect();
        moved.sort_unstable_by_key(|h| h.into_raw_parts());
        for h in moved {
            self.sync_colliders(h);
        }
        self.rapier.step_with_events(&self.crushed, &self.touches);
        self.wake_touched();
        self.cap_awake();
    }

    /// The first hit of a ray from `origin` along the unit vector `direction`, within
    /// `max_distance`. A ray that starts inside a solid collider hits it at distance 0.
    pub fn cast_ray(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        filter: QueryFilter<'_>,
    ) -> Option<Hit> {
        let predicate = |_: rp::ColliderHandle, c: &rp::Collider| self.sees(c, filter);
        let query = self.query(&predicate);
        let ray = rp::Ray::new(vector(origin), vector(direction));
        let (collider, hit) = query.cast_ray_and_get_normal(&ray, max_distance, true)?;
        self.hit(
            collider,
            origin + direction * hit.time_of_impact,
            vec3(hit.normal),
            hit.time_of_impact,
        )
    }

    /// The first hit of `shape`, placed at `pose`, swept along the unit vector `direction`
    /// for at most `max_distance`. A shape that starts overlapping a collider hits it at
    /// distance 0.
    pub fn cast_shape(
        &self,
        shape: QueryShape,
        pose: Pose,
        direction: Vec3,
        max_distance: f32,
        filter: QueryFilter<'_>,
    ) -> Option<Hit> {
        let predicate = |_: rp::ColliderHandle, c: &rp::Collider| self.sees(c, filter);
        let query = self.query(&predicate);
        let options = parry3d::query::ShapeCastOptions {
            max_time_of_impact: max_distance,
            stop_at_penetration: true,
            ..Default::default()
        };
        let shape = shape.to_rapier();
        let (collider, hit) =
            query.cast_shape(&to_pose(pose), vector(direction), &*shape.0, options)?;
        self.hit(
            collider,
            vec3(hit.witness1),
            vec3(hit.normal1),
            hit.time_of_impact,
        )
    }

    /// The first hit of `shape` moved along `path`, a list of at least two poses: each leg is
    /// cast from one pose toward the next one's position, turned as the pose it starts from.
    /// A path of many short legs follows a turning shape, such as a swung blade. Bodies in
    /// `ignore` are never hit; a leg that starts overlapping another body hits it there.
    pub fn sweep_shape(
        &self,
        shape: QueryShape,
        path: &[Pose],
        filter: QueryFilter<'_>,
        ignore: &[BodyId],
    ) -> Option<SweepHit> {
        let predicate = |_: rp::ColliderHandle, c: &rp::Collider| {
            self.sees(c, filter) && c.parent().is_none_or(|p| !ignore.contains(&body_id(p)))
        };
        let query = self.query(&predicate);
        let cast = shape.to_rapier();
        let mut travelled = 0.0;
        for (i, leg) in path.windows(2).enumerate() {
            let d = leg[1].position - leg[0].position;
            let length = d.length();
            let direction = if length > f32::EPSILON {
                d / length
            } else {
                Vec3::Y
            };
            let options = parry3d::query::ShapeCastOptions {
                max_time_of_impact: length,
                stop_at_penetration: true,
                ..Default::default()
            };
            if let Some((collider, hit)) =
                query.cast_shape(&to_pose(leg[0]), vector(direction), &*cast.0, options)
            {
                let toi = hit.time_of_impact.clamp(0.0, length);
                return Some(SweepHit {
                    hit: self.hit(
                        collider,
                        vec3(hit.witness1),
                        vec3(hit.normal1),
                        travelled + toi,
                    )?,
                    at: i as f32
                        + if length > f32::EPSILON {
                            toi / length
                        } else {
                            0.0
                        },
                    local: vec3(hit.witness2),
                });
            }
            travelled += length;
        }
        None
    }

    /// Every body whose colliders overlap `shape` placed at `pose`, in body order.
    pub fn overlap(
        &self,
        shape: QueryShape,
        pose: Pose,
        filter: QueryFilter<'_>,
    ) -> Vec<(BodyId, Owner)> {
        let predicate = |_: rp::ColliderHandle, c: &rp::Collider| self.sees(c, filter);
        let query = self.query(&predicate);
        let shape = shape.to_rapier();
        let at = to_pose(pose);
        let mut parents: Vec<rp::RigidBodyHandle> = query
            .intersect_shape(at, &*shape.0)
            .filter_map(|(_, c)| c.parent())
            .collect();
        // Parry's intersection test takes no height field but against a ball, so the terrain
        // is tested by its contact.
        let fields = query
            .intersect_aabb_conservative(shape.0.compute_aabb(&at))
            .filter(|(_, c)| c.shape().as_heightfield().is_some())
            .filter(|(_, c)| {
                parry3d::query::contact(&at, &*shape.0, c.position(), c.shape(), 0.0)
                    .is_ok_and(|hit| hit.is_some_and(|h| h.dist <= 0.0))
            })
            .filter_map(|(_, c)| c.parent());
        parents.extend(fields);
        self.owned(parents.into_iter())
    }

    /// The point of the colliders of body `id` nearest `point`: `point` itself if it lies
    /// inside one; `None` if there is no such body.
    pub fn nearest_point(&self, id: BodyId, point: Vec3) -> Option<Vec3> {
        let body = self.body(id)?;
        body.colliders()
            .iter()
            .filter_map(|&c| self.rapier.colliders.get(c))
            .map(|c| {
                let p = c.shape().project_point(c.position(), vector(point), true);
                vec3(p.point)
            })
            .min_by(|a, b| a.distance(point).total_cmp(&b.distance(point)))
    }

    /// Every body that the sensor body `sensor` detects after the last step, in body order:
    /// the characters and loose objects inside a trigger or water body.
    pub fn detected(&self, sensor: BodyId) -> Vec<(BodyId, Owner)> {
        let Some(body) = self.body(sensor) else {
            return Vec::new();
        };
        let narrow = &self.rapier.narrow_phase;
        let parents = body.colliders().iter().flat_map(|&c| {
            narrow
                .intersection_pairs_with(c)
                .filter(|(_, _, touching)| *touching)
                .map(move |(a, b, _)| if a == c { b } else { a })
                .filter_map(|other| self.rapier.colliders.get(other)?.parent())
        });
        self.owned(parents)
    }

    fn owned(&self, bodies: impl Iterator<Item = rp::RigidBodyHandle>) -> Vec<(BodyId, Owner)> {
        let mut out: Vec<(BodyId, Owner)> = bodies
            .filter_map(|h| Some((body_id(h), self.owners.get(&h)?.clone())))
            .collect();
        out.sort_by_key(|(id, _)| (id.index(), id.generation()));
        out.dedup_by_key(|(id, _)| *id);
        out
    }

    fn query<'a>(
        &'a self,
        predicate: &'a impl Fn(rp::ColliderHandle, &rp::Collider) -> bool,
    ) -> rp::QueryPipeline<'a> {
        self.rapier
            .query_pipeline_with_filter(rp::QueryFilter::new().predicate(predicate))
    }

    fn sees(&self, collider: &rp::Collider, filter: QueryFilter<'_>) -> bool {
        let layer = collider.user_data as u32;
        if layer >= 32 || filter.layers.0 & (1 << layer) == 0 {
            return false;
        }
        match collider.parent().and_then(|p| self.owners.get(&p)) {
            Some(Owner::Entity(e)) => !filter.exclude.contains(e),
            Some(_) => true,
            None => false,
        }
    }

    fn hit(&self, collider: rp::ColliderHandle, point: Vec3, normal: Vec3, d: f32) -> Option<Hit> {
        let parent = self.rapier.colliders.get(collider)?.parent()?;
        Some(Hit {
            body: body_id(parent),
            owner: self.owners.get(&parent)?.clone(),
            point,
            normal,
            distance: d,
            terrain_layer: self
                .terrain_layers
                .get(&parent)
                .and_then(|map| map.layer_at(point.x, point.z)),
        })
    }

    pub(crate) fn body(&self, id: BodyId) -> Option<&rp::RigidBody> {
        self.rapier.bodies.get(rapier_handle(id))
    }
}

pub(crate) fn body_id(h: rp::RigidBodyHandle) -> BodyId {
    let (index, generation) = h.into_raw_parts();
    BodyId::new(index, generation)
}

pub(crate) fn rapier_handle(id: BodyId) -> rp::RigidBodyHandle {
    rp::RigidBodyHandle::from_raw_parts(id.index(), id.generation())
}

#[cfg(test)]
mod tests;
