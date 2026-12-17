//! Loose objects in the world layer (ENG-PHYS, Loose objects): an item entity with world
//! presence, or an entity with a dynamic body component, gets a dynamic body once the
//! collision asset of its mesh's file is loaded. Step 2 requests that asset and attaches it,
//! as it does for doors (ENG-PHYS, Doors); Sync in creates and removes the bodies and holds
//! those in an area that isn't loaded, and Sync out writes where the solver moved them. A
//! carried item has no body; a dropped one gets it again.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mudwright_assets::{AssetId, AssetRef, AssetState, Assets, OwningHandle};
use mudwright_core::serial_struct;
use mudwright_ecs::{Entity, Transform, Without, World};
use mudwright_physics::{
    BodyDesc, BodyId, BodyKind, COLLISION_SUB_ASSET, CollisionAsset, DEFAULT_MASS, Layer, Owner,
    Pose, Shape,
};

use super::{MovingPlatform, Physics, Synced, Velocity, pose_of};
use crate::bounds::Aabb;
use crate::door::Door;
use crate::models::{MODEL_PRIORITY, ModelAsset};
use crate::stream::{Persistent, Streaming};
use crate::trigger::Trigger;
use crate::water::Water;

/// Marks an item entity, which is a loose object while it has world presence. Transient; the
/// world layer gives it when the entity spawns.
#[derive(Debug, Clone, Copy, Default)]
pub struct LooseObject;

serial_struct! {
    /// Makes an entity other than an item a loose object, such as a barrel or a chair.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub struct DynamicBody {}
}

serial_struct! {
    /// A loose object's mass, in kg; without it, [`DEFAULT_MASS`].
    #[derive(Debug, Clone, Copy, PartialEq, Default)]
    pub struct Mass {
        pub kg: f32,
    }
}

/// The shapes of a loose object's or a door's body, from the collision asset of its mesh's
/// file. Transient; step 2 attaches it once the asset is loaded.
#[derive(Debug, Clone, PartialEq)]
pub struct BodyCollision {
    /// The collision asset.
    pub asset: AssetId,
    /// Its parts for the body: dynamic for a loose object, kinematic for a door, static for a
    /// static entity.
    pub parts: Arc<[(Pose, Shape)]>,
    /// The collision asset's surface tag (ENG-AUD, Sounds from animation, surfaces, and
    /// effects).
    pub surface: Option<Arc<str>>,
}

/// A body's shapes, each placed in the body's space.
pub(crate) type Parts = Arc<[(Pose, Shape)]>;

/// The collision assets loose objects, doors, platforms, static entities, and volumes use,
/// the volume parts of those volumes use that are loaded, and the assets that failed.
#[derive(Default)]
pub(crate) struct CollisionLoads {
    handles: BTreeMap<AssetId, OwningHandle>,
    failed: BTreeSet<AssetId>,
    /// Each loaded collision asset of a trigger's or water body's `asset` shape, with its
    /// volume parts; `None` if it has no shape with an inside (ENG-PHYS-065).
    volumes: BTreeMap<AssetId, Option<Parts>>,
}

/// The shape of a trigger or water body whose shape is a model's collision.
pub(crate) enum VolumeShape {
    /// The collision asset is still loading.
    Loading,
    /// It has no valid shape: the asset failed, or has no shape with an inside.
    Invalid,
    /// Its parts.
    Parts(Vec<(Pose, Shape)>),
}

impl CollisionLoads {
    /// The shape the collision of `model`'s file gives a trigger or water body.
    pub(crate) fn volume(&self, model: &str) -> VolumeShape {
        let Some(r) = volume_ref(model) else {
            return VolumeShape::Invalid;
        };
        let id = r.id();
        match self.volumes.get(&id) {
            Some(Some(parts)) => VolumeShape::Parts(parts.to_vec()),
            Some(None) => VolumeShape::Invalid,
            None if self.failed.contains(&id) => VolumeShape::Invalid,
            None => VolumeShape::Loading,
        }
    }

    /// Keeps the volume parts of the hot-reloaded collision asset `id`, if volumes use it;
    /// returns whether they do.
    pub(crate) fn reload_volume(&mut self, id: AssetId, asset: &CollisionAsset) -> bool {
        let Some(parts) = self.volumes.get_mut(&id) else {
            return false;
        };
        *parts = asset.volume_parts().map(Arc::from);
        true
    }
}

/// The collision sub-asset of the file of `model`, as a trigger's or water body's `asset`
/// names it.
fn volume_ref(model: &str) -> Option<AssetRef> {
    collision_of(&AssetRef::parse(model).ok()?)
}

/// The collision asset whose volume parts give a trigger's or water body's shape when its
/// `asset` names `model`.
pub(crate) fn volume_asset(model: &str) -> Option<AssetId> {
    volume_ref(model).map(|r| r.id())
}

/// The models whose collision gives the shape of a trigger or water body.
fn volume_models(world: &World) -> BTreeSet<String> {
    let triggers = world
        .query::<(Entity, &Trigger)>()
        .filter(|(_, t)| t.shape == "asset")
        .map(|(_, t)| t.asset.clone());
    let waters = world
        .query::<(Entity, &Water)>()
        .filter(|(_, w)| w.shape == "asset")
        .map(|(_, w)| w.asset.clone());
    triggers.chain(waters).collect()
}

/// Registers the loose object components.
pub(crate) fn register_loose_components(world: &mut World) {
    world.register_transient::<LooseObject>("loose_object");
    world.register_transient::<BodyCollision>("loose_collision");
    world.register_serial::<DynamicBody>("dynamic_body");
    world.register_serial::<Mass>("mass");
}

/// Whether `e` is a loose object: an item, or an entity with a dynamic body component, that
/// no other body component makes a door, a moving platform, or a static body.
fn is_loose(world: &World, e: Entity) -> bool {
    body_kind(world, e) == Some(BodyKind::Dynamic)
}

/// The kind of body an entity's collision asset makes: a door's and a moving platform's is
/// kinematic, a static entity's static, and a loose object's dynamic; `None` for an entity
/// that has no body from its mesh's file.
pub(crate) fn body_kind(world: &World, e: Entity) -> Option<BodyKind> {
    if world.has::<Door>(e) || world.has::<MovingPlatform>(e) {
        Some(BodyKind::Kinematic)
    } else if world.has::<super::StaticBody>(e) {
        Some(BodyKind::Static)
    } else {
        (world.has::<LooseObject>(e) || world.has::<DynamicBody>(e)).then_some(BodyKind::Dynamic)
    }
}

/// The collision sub-asset of a mesh's file.
pub(crate) fn collision_of(mesh: &AssetRef) -> Option<AssetRef> {
    AssetRef::parse(&format!("{}#{COLLISION_SUB_ASSET}", mesh.path())).ok()
}

/// Step 2's collision work after spawning. First, hot-reloaded collision assets replace the
/// colliders of every scenery item and entity that uses them (ENG-PHYS, Hot reload), and
/// scenery that replaced an area's scenery gets its collision assets requested. Then, for
/// loose objects, doors, moving platforms, static entities, and volumes: requests the
/// collision asset of each loose object with world presence, and each of the others, that has
/// none yet, attaches it once loaded, keeps the volume parts of the collision that gives a
/// trigger's or water body's `asset` shape, and releases the assets that none of them uses
/// any more. A collision asset that fails leaves its users without a body, with one warning.
pub fn load_body_collision(world: &mut World, streaming: &Streaming, assets: &mut Assets) {
    let Some(mut loads) = world.try_resource_mut::<Physics>().map(|mut p| {
        p.scenery.request(assets, streaming);
        std::mem::take(&mut p.loads)
    }) else {
        return;
    };
    super::reload::swap_collision(world, assets, &mut loads);
    let waiting: Vec<(Entity, BodyKind, AssetRef)> = world
        .query::<(Entity, &Persistent, &ModelAsset, Without<BodyCollision>)>()
        .filter(|(_, p, ..)| streaming.carrier_of(p.0).is_none())
        .filter_map(|(e, _, m, _)| Some((e, body_kind(world, e)?, collision_of(&m.0)?)))
        .collect();
    let mut used: BTreeSet<AssetId> = world
        .query::<(Entity, &BodyCollision)>()
        .map(|(_, c)| c.asset)
        .collect();
    for (e, kind, r) in waiting {
        let id = r.id();
        if loads.failed.contains(&id) {
            continue;
        }
        used.insert(id);
        loads
            .handles
            .entry(id)
            .or_insert_with(|| assets.request_optional(&r, MODEL_PRIORITY));
        match assets.state(id) {
            AssetState::Loading => {}
            AssetState::Ready => {
                let value = assets.value(id);
                match value
                    .as_ref()
                    .and_then(|v| v.downcast_ref::<CollisionAsset>())
                {
                    Some(asset) => {
                        let parts = asset.parts_for(kind).into();
                        let surface = asset.surface.clone();
                        world.insert(
                            e,
                            BodyCollision {
                                asset: id,
                                parts,
                                surface,
                            },
                        );
                    }
                    None => {
                        log::warn!("`{r}` isn't a collision asset; its loose objects have no body");
                        loads.failed.insert(id);
                    }
                }
            }
            AssetState::Failed(err) => {
                log::warn!("`{r}` failed, so its loose objects have no body: {err}");
                loads.failed.insert(id);
            }
        }
    }
    for model in volume_models(world) {
        let Some(r) = volume_ref(&model) else {
            continue;
        };
        let id = r.id();
        used.insert(id);
        if loads.volumes.contains_key(&id) || loads.failed.contains(&id) {
            continue;
        }
        loads
            .handles
            .entry(id)
            .or_insert_with(|| assets.request_optional(&r, MODEL_PRIORITY));
        match assets.state(id) {
            AssetState::Loading => {}
            AssetState::Ready => {
                let value = assets.value(id);
                match value
                    .as_ref()
                    .and_then(|v| v.downcast_ref::<CollisionAsset>())
                {
                    Some(asset) => {
                        let parts = asset.volume_parts().map(Arc::from);
                        loads.volumes.insert(id, parts);
                    }
                    None => {
                        log::warn!("`{r}` isn't a collision asset; its volumes have no shape");
                        loads.failed.insert(id);
                    }
                }
            }
            AssetState::Failed(err) => {
                log::warn!("`{r}` failed, so its triggers and water bodies have no shape: {err}");
                loads.failed.insert(id);
            }
        }
    }
    loads.handles.retain(|id, _| used.contains(id));
    loads.volumes.retain(|id, _| used.contains(id));
    if let Some(mut p) = world.try_resource_mut::<Physics>() {
        p.loads = loads;
    }
}

/// Whether `e` is a loose object with world presence that has no body yet, because its
/// collision is still loading.
pub(crate) fn waits_for_body(world: &World, e: Entity) -> bool {
    if !is_loose(world, e)
        || world
            .try_resource::<Physics>()
            .is_none_or(|p| p.loose.contains_key(&e))
    {
        return false;
    }
    let carried = world.get::<Persistent>(e).is_some_and(|p| {
        world
            .try_resource::<Streaming>()
            .is_some_and(|s| s.carrier_of(p.0).is_some())
    });
    !carried
}

/// Part of P1: creates the bodies of loose objects that gained world presence and collision,
/// in persistent ID order, with the velocity they have, as from a save; removes those of
/// loose objects that despawned or were picked up, and returns them; copies transforms that
/// code changed; and holds each one whose position lies in `unloaded`.
pub(crate) fn sync_loose(world: &World, physics: &mut Physics, unloaded: &[Aabb]) -> Vec<Entity> {
    let streaming = world.try_resource::<Streaming>();
    let carried = |id: u64| {
        streaming
            .as_ref()
            .is_some_and(|s| s.carrier_of(id).is_some())
    };
    let mut wanted: Vec<(u64, Entity, Transform, BodyCollision)> = world
        .query::<(Entity, &Persistent, &Transform, &BodyCollision)>()
        .filter(|(e, p, ..)| is_loose(world, *e) && !carried(p.0))
        .map(|(e, p, t, c)| (p.0, e, *t, c.clone()))
        .collect();
    drop(streaming);
    wanted.sort_unstable_by_key(|(id, ..)| *id);
    let keep: BTreeSet<Entity> = wanted.iter().map(|(_, e, ..)| *e).collect();
    let mut removed = Vec::new();
    physics.loose.retain(|e, body| {
        let kept = keep.contains(e);
        if !kept {
            removed.push(*e);
            if let Some(id) = body.body() {
                physics.world.remove_body(id);
            }
        }
        kept
    });
    for (id, e, t, collision) in wanted {
        let held = unloaded.iter().any(|b| b.distance_to(t.translation) <= 0.0);
        let body = match physics.loose.get_mut(&e) {
            // A body made from this collision, at this scale.
            Some(LooseBody {
                parts,
                synced: Some(s),
            }) if Arc::ptr_eq(parts, &collision.parts) && s.written.scale == t.scale => {
                if s.written != t {
                    physics.world.set_pose(s.body, pose_of(&t));
                    s.written = t;
                }
                Some(s.body)
            }
            Some(LooseBody {
                parts,
                synced: None,
            }) if Arc::ptr_eq(parts, &collision.parts) => None,
            // A new one, or one whose collision or scale changed.
            _ => {
                if let Some(old) = physics.loose.remove(&e).and_then(|b| b.body()) {
                    physics.world.remove_body(old);
                }
                let mass = world.get::<Mass>(e).map_or(DEFAULT_MASS, |m| m.kg);
                let body = add_body(physics, id, e, &t, &collision, mass);
                if let (Some(body), Some(v)) = (body, world.get::<Velocity>(e)) {
                    physics.world.set_velocity(body, v.linear, v.angular);
                }
                physics.loose.insert(
                    e,
                    LooseBody {
                        parts: Arc::clone(&collision.parts),
                        synced: body.map(|body| Synced { body, written: t }),
                    },
                );
                body
            }
        };
        if let Some(body) = body {
            physics.world.set_held(body, held);
        }
    }
    removed
}

/// The dynamic body of a loose object; `None`, with a warning, if its shapes can't be one.
fn add_body(
    physics: &mut Physics,
    id: u64,
    e: Entity,
    t: &Transform,
    collision: &BodyCollision,
    mass: f32,
) -> Option<BodyId> {
    let desc = BodyDesc {
        kind: BodyKind::Dynamic,
        pose: pose_of(t),
        parts: collision.parts.to_vec(),
        scale: t.scale,
        layer: Layer::LOOSE_OBJECT,
        owner: Owner::Entity(e.to_bits()),
        mass,
    };
    match physics.world.add_body(desc) {
        Ok(body) => Some(body),
        Err(err) => {
            log::warn!("the loose object {id:#x} has no body: {err}");
            None
        }
    }
}

/// A loose object's body: the collision parts it was made from, which a hot reload replaces,
/// and the body with the transform last synced; no body if its shapes can't make one.
pub(crate) struct LooseBody {
    parts: Parts,
    synced: Option<Synced>,
}

impl LooseBody {
    pub(crate) fn synced(&mut self) -> Option<&mut Synced> {
        self.synced.as_mut()
    }

    pub(crate) fn body(&self) -> Option<BodyId> {
        self.synced.map(|s| s.body)
    }
}

#[cfg(test)]
mod tests;
