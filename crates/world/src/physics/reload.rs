//! Hot reload of collision assets (ENG-PHYS, Hot reload): in development builds, step 2 swaps
//! a reloaded collision asset into every scenery item and entity that uses it. Scenery
//! colliders are made again at once. An entity's attached collision is replaced, so the next
//! P1 makes its body again from the new shapes, and triggers and water bodies whose shape it
//! gives get new bodies. Removing and adding the static colliders rebuilds the navmesh tiles
//! under them (ENG-PHYS, Tile inputs and staleness), and a character inside a new collider is
//! pushed out (ENG-PHYS, Overlap and push-out).

use std::sync::Arc;

use mudwright_assets::{Assets, KindId};
use mudwright_ecs::{Entity, World};
use mudwright_physics::{COLLISION_KIND, CollisionAsset};

use super::Physics;
use super::loose::{BodyCollision, CollisionLoads, body_kind};

/// Swaps each collision asset that a hot reload replaced since the last call into its users,
/// with `loads` taken out of the physics resource.
pub(crate) fn swap_collision(world: &mut World, assets: &mut Assets, loads: &mut CollisionLoads) {
    for id in assets.take_reloaded(&[KindId::of(COLLISION_KIND)]) {
        let Some(value) = assets.value(id) else {
            continue;
        };
        let Some(asset) = value.downcast_ref::<CollisionAsset>() else {
            continue;
        };
        let users: Vec<Entity> = world
            .query::<(Entity, &BodyCollision)>()
            .filter(|(_, c)| c.asset == id)
            .map(|(e, _)| e)
            .collect();
        for e in users {
            if let Some(kind) = body_kind(world, e) {
                let parts = Arc::from(asset.parts_for(kind));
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
        }
        let volume = loads.reload_volume(id, asset);
        let Some(mut guard) = world.try_resource_mut::<Physics>() else {
            return;
        };
        let p = &mut *guard;
        p.scenery.swap(&mut p.world, assets, id);
        if volume {
            crate::trigger::reshape_triggers(world, &mut p.world, &mut p.triggers, loads, id);
            crate::water::reshape_waters(&mut p.world, &mut p.waters, id);
        }
    }
}

#[cfg(test)]
mod tests;
