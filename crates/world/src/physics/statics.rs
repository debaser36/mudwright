//! Static entities (ENG-PHYS, Rigid bodies): an entity with the component `static_body`, such
//! as a barricade, gets a static body from the collision asset of its mesh's file, attached
//! in step 2 as a door's is. Navmesh tiles see it as they see scenery, so one that spawns,
//! despawns, or moves rebuilds the tiles under it (ENG-PHYS, Tile inputs and staleness).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mudwright_core::serial_struct;
use mudwright_ecs::{Entity, Transform, World};
use mudwright_physics::{BodyDesc, BodyKind, DEFAULT_MASS, Layer, Owner, PhysicsWorld};

use super::loose::Parts;
use super::{BodyCollision, Physics, Synced, pose_of};
use crate::stream::Persistent;

serial_struct! {
    /// Makes an entity a static body, such as a barricade or a wall that an effect removes.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub struct StaticBody {}
}

/// A static entity's body: the collision parts it was made from, which a hot reload
/// replaces, and the body with the transform last synced; no body if its shapes can't make one.
pub(crate) struct StaticEntity {
    parts: Parts,
    synced: Option<Synced>,
}

/// Part of P1: creates the bodies of static entities that gained collision, in persistent ID
/// order, and removes those of static entities that despawned. One whose transform code
/// changed is placed there; one whose scale changed is made again.
pub(crate) fn sync_statics(world: &World, physics: &mut Physics) {
    let mut wanted: Vec<(u64, Entity, Transform, BodyCollision)> = world
        .query::<(Entity, &Persistent, &Transform, &StaticBody, &BodyCollision)>()
        .map(|(e, p, t, _, c)| (p.0, e, *t, c.clone()))
        .collect();
    wanted.sort_unstable_by_key(|(id, ..)| *id);
    let keep: BTreeSet<Entity> = wanted.iter().map(|(_, e, ..)| *e).collect();
    let statics: &mut BTreeMap<Entity, StaticEntity> = &mut physics.statics;
    statics.retain(|e, s| {
        let kept = keep.contains(e);
        if !kept && let Some(synced) = s.synced {
            physics.world.remove_body(synced.body);
        }
        kept
    });
    for (id, e, t, collision) in wanted {
        match statics.get_mut(&e) {
            Some(StaticEntity {
                parts,
                synced: Some(s),
            }) if Arc::ptr_eq(parts, &collision.parts) && s.written.scale == t.scale => {
                if s.written != t {
                    physics.world.set_pose(s.body, pose_of(&t));
                    s.written = t;
                }
            }
            Some(StaticEntity {
                parts,
                synced: None,
            }) if Arc::ptr_eq(parts, &collision.parts) => {}
            _ => {
                if let Some(s) = statics.remove(&e).and_then(|s| s.synced) {
                    physics.world.remove_body(s.body);
                }
                let synced = add_static(&mut physics.world, id, e, &t, &collision);
                statics.insert(
                    e,
                    StaticEntity {
                        parts: Arc::clone(&collision.parts),
                        synced,
                    },
                );
            }
        }
    }
}

/// The static body of an entity; `None`, with a warning, if its shapes can't be one.
fn add_static(
    physics: &mut PhysicsWorld,
    id: u64,
    e: Entity,
    t: &Transform,
    collision: &BodyCollision,
) -> Option<Synced> {
    let desc = BodyDesc {
        kind: BodyKind::Static,
        pose: pose_of(t),
        parts: collision.parts.to_vec(),
        scale: t.scale,
        layer: Layer::WORLD,
        owner: Owner::Entity(e.to_bits()),
        mass: DEFAULT_MASS,
    };
    match physics.add_body(desc) {
        Ok(body) => Some(Synced { body, written: *t }),
        Err(err) => {
            log::warn!("the static entity {id:#x} has no body: {err}");
            None
        }
    }
}
