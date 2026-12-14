//! Scenery colliders (ENG-PHYS, Physics crate and the world layer): each area's scenery block
//! becomes one static collider per item whose file has collision. Step 2 inserts them in
//! time slices while the area spawns, and the area counts as loaded only once all of them
//! are in. Once the area has unloaded, they are removed in time slices too. Scenery that
//! replaces an area's scenery, as a hot-reloaded place entry's does, goes in once its
//! collision assets are loaded, and a hot-reloaded collision asset makes the colliders made
//! from it again (ENG-PHYS, Hot reload).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use mudwright_assets::{AssetId, AssetRef, AssetState, Assets, OwningHandle};
use mudwright_physics::{
    BodyDesc, BodyId, BodyKind, CollisionAsset, DEFAULT_MASS, Layer, Owner, PhysicsWorld, Pose,
};

use super::loose::collision_of;
use crate::models::MODEL_PRIORITY;
use crate::stream::{SceneryItem, Slice, Streaming};

/// The fewest scenery colliders one frame inserts or removes, whatever they cost, so an area
/// of 3,000 colliders is in within 60 frames.
pub const MIN_COLLIDERS_PER_FRAME: usize = 50;
/// How long one frame's step 2 goes on inserting or removing scenery colliders beyond the
/// minimum.
pub const COLLIDER_SLICE: Duration = Duration::from_micros(300);

/// One frame's scenery collider work, against its slice.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ColliderSlice {
    unlimited: bool,
    /// Colliders inserted or removed so far this frame.
    count: usize,
    /// The time they took.
    spent: Duration,
}

impl ColliderSlice {
    /// A frame's slice: unlimited where spawning is, as in Loading and Hold.
    pub(crate) fn new(slice: Slice) -> Self {
        Self {
            unlimited: matches!(slice, Slice::Unlimited),
            count: 0,
            spent: Duration::ZERO,
        }
    }

    fn more(&self) -> bool {
        self.unlimited || self.count < MIN_COLLIDERS_PER_FRAME || self.spent < COLLIDER_SLICE
    }
}

/// One version of an area's scenery and the colliders inserted for it so far.
struct Version {
    items: Arc<[SceneryItem]>,
    area: Arc<str>,
    bodies: Vec<BodyId>,
    /// The next item to insert.
    next: usize,
    /// The collision assets this version requested itself: `None` until it has, if it
    /// replaced scenery, as by a hot reload; the area's load group holds those of the first.
    held: Option<Vec<OwningHandle>>,
    /// Whether its colliders may go in: none of its collision assets is loading.
    ready: bool,
}

/// An area's scenery colliders: the version whose colliders are all in, and a newer one being
/// inserted, which takes its place once complete.
#[derive(Default)]
struct AreaColliders {
    shown: Option<Version>,
    next: Option<Version>,
}

/// The scenery colliders of every area whose scenery is present.
#[derive(Default)]
pub(crate) struct SceneryColliders {
    areas: BTreeMap<String, AreaColliders>,
    /// The surface tag of each tagged collision asset a collider was made from.
    surfaces: BTreeMap<AssetId, Arc<str>>,
    /// Colliders of areas that unloaded and of replaced scenery, removed oldest first.
    removing: VecDeque<BodyId>,
    /// The world's replacement count the areas' colliders were inserted under.
    replacements: u64,
}

impl SceneryColliders {
    /// Queues every area's colliders for removal once the world they were inserted into has
    /// been replaced, so an area loaded again inserts its scenery afresh.
    pub(crate) fn forget_replaced(&mut self, replacements: u64) {
        if self.replacements == replacements {
            return;
        }
        self.replacements = replacements;
        for a in std::mem::take(&mut self.areas).into_values() {
            for v in [a.shown, a.next].into_iter().flatten() {
                self.removing.extend(v.bodies);
            }
        }
    }

    /// Inserts colliders of the area's scenery `items` within the frame's slice, in item
    /// order; returns whether all of them are in. Scenery that replaced the area's earlier
    /// scenery, as by a hot reload, takes its place once all of it is in.
    pub(crate) fn insert(
        &mut self,
        physics: &mut PhysicsWorld,
        assets: &Assets,
        area: &str,
        items: &Arc<[SceneryItem]>,
        slice: &mut ColliderSlice,
    ) -> bool {
        let Self {
            areas,
            surfaces,
            removing,
            ..
        } = self;
        if areas.get(area).is_some_and(|a| {
            a.next.is_none()
                && a.shown
                    .as_ref()
                    .is_some_and(|v| Arc::ptr_eq(&v.items, items))
        }) {
            return true;
        }
        let a = areas.entry(area.to_owned()).or_default();
        let latest = a.next.as_ref().or(a.shown.as_ref());
        if !latest.is_some_and(|v| Arc::ptr_eq(&v.items, items)) {
            let first = latest.is_none();
            if let Some(old) = a.next.take() {
                removing.extend(old.bodies);
            }
            a.next = Some(Version {
                items: Arc::clone(items),
                area: Arc::from(area),
                bodies: Vec::new(),
                next: 0,
                held: first.then(Vec::new),
                ready: first,
            });
        }
        let Some(v) = a.next.as_mut() else {
            return true;
        };
        if !v.ready {
            return false;
        }
        let (start, before) = (Instant::now(), slice.spent);
        while v.next < v.items.len() && slice.more() {
            let index = v.next;
            v.next += 1;
            let item = &v.items[index];
            if let Some(body) = collider(physics, assets, surfaces, &v.area, index, item) {
                v.bodies.push(body);
                slice.count += 1;
                slice.spent = before + start.elapsed();
            }
        }
        if v.next < v.items.len() {
            return false;
        }
        let complete = a.next.take();
        if let Some(old) = std::mem::replace(&mut a.shown, complete) {
            removing.extend(old.bodies);
        }
        true
    }

    /// Step 2's part of scenery that replaced an area's earlier scenery, as by a hot reload of
    /// its place entry (ENG-WORLD, Hot reload): requests the collision assets of its items
    /// that the area's table lists, which the area's load group may not hold, and lets its
    /// colliders go in once none of them is loading. The version holds them while it lasts.
    pub(crate) fn request(&mut self, assets: &mut Assets, streaming: &Streaming) {
        for (area, a) in &mut self.areas {
            let Some(v) = a.next.as_mut().filter(|v| !v.ready) else {
                continue;
            };
            let held = v.held.get_or_insert_with(|| {
                let listed: BTreeSet<AssetId> = streaming
                    .table()
                    .areas
                    .get(area)
                    .into_iter()
                    .flat_map(|info| &info.assets)
                    .filter_map(|name| AssetRef::parse(name).ok())
                    .map(|r| r.id())
                    .collect();
                let wanted: BTreeMap<AssetId, AssetRef> = v
                    .items
                    .iter()
                    .filter_map(|item| collision_of(item.asset.as_ref()?))
                    .filter(|r| listed.contains(&r.id()))
                    .map(|r| (r.id(), r))
                    .collect();
                wanted
                    .values()
                    .map(|r| assets.request(r, MODEL_PRIORITY))
                    .collect()
            });
            v.ready = held
                .iter()
                .all(|h| assets.state(h.id()) != AssetState::Loading);
        }
    }

    /// Makes every scenery collider made from the collision asset `asset` again, from its
    /// reloaded version (ENG-PHYS, Hot reload).
    pub(crate) fn swap(&mut self, physics: &mut PhysicsWorld, assets: &Assets, asset: AssetId) {
        let surfaces = &mut self.surfaces;
        for a in self.areas.values_mut() {
            for v in [&mut a.shown, &mut a.next].into_iter().flatten() {
                let mut bodies = Vec::with_capacity(v.bodies.len());
                for &body in &v.bodies {
                    let item = match physics.owner(body) {
                        Some(Owner::Scenery {
                            item, asset: used, ..
                        }) if *used == asset => *item as usize,
                        _ => {
                            bodies.push(body);
                            continue;
                        }
                    };
                    physics.remove_body(body);
                    if let Some(i) = v.items.get(item) {
                        bodies.extend(collider(physics, assets, surfaces, &v.area, item, i));
                    }
                }
                v.bodies = bodies;
            }
        }
    }

    /// The surface tag of a collision asset that scenery colliders were made from.
    pub(crate) fn surface(&self, asset: AssetId) -> Option<&Arc<str>> {
        self.surfaces.get(&asset)
    }

    /// The areas whose scenery colliders are going in: spawning ones, and loaded ones whose
    /// replaced scenery hasn't taken the old one's place yet.
    pub(crate) fn inserting(&self) -> impl Iterator<Item = &str> {
        self.areas
            .iter()
            .filter(|(_, a)| a.next.is_some())
            .map(|(id, _)| id.as_str())
    }

    /// Queues the colliders of every area not in `present` for removal, then removes queued
    /// colliders within what is left of the frame's slice.
    pub(crate) fn sweep(
        &mut self,
        physics: &mut PhysicsWorld,
        present: &BTreeSet<&str>,
        mut slice: ColliderSlice,
    ) {
        let gone: Vec<String> = self
            .areas
            .keys()
            .filter(|a| !present.contains(a.as_str()))
            .cloned()
            .collect();
        for area in gone {
            if let Some(a) = self.areas.remove(&area) {
                for v in [a.shown, a.next].into_iter().flatten() {
                    self.removing.extend(v.bodies);
                }
            }
        }
        let (start, before) = (Instant::now(), slice.spent);
        while slice.more()
            && let Some(body) = self.removing.pop_front()
        {
            physics.remove_body(body);
            slice.count += 1;
            slice.spent = before + start.elapsed();
        }
    }
}

/// The static collider of the scenery item `index` of `area`, if its file's collision asset
/// is loaded, with the asset's surface tag noted in `surfaces`. The group that loaded the area
/// holds it.
fn collider(
    physics: &mut PhysicsWorld,
    assets: &Assets,
    surfaces: &mut BTreeMap<AssetId, Arc<str>>,
    area: &Arc<str>,
    index: usize,
    item: &SceneryItem,
) -> Option<BodyId> {
    let mesh = item.asset.as_ref()?;
    let collision = collision_of(mesh)?;
    let id = collision.id();
    let value = assets.value(id)?;
    let asset = value.downcast_ref::<CollisionAsset>()?;
    match &asset.surface {
        Some(tag) => surfaces.insert(id, Arc::clone(tag)),
        None => surfaces.remove(&id),
    };
    let t = &item.transform;
    let desc = BodyDesc {
        kind: BodyKind::Static,
        pose: Pose {
            position: t.translation,
            rotation: t.rotation,
        },
        parts: asset.parts_for(BodyKind::Static),
        scale: t.scale,
        layer: Layer::WORLD,
        owner: Owner::Scenery {
            area: Arc::clone(area),
            item: u32::try_from(index).unwrap_or(u32::MAX),
            asset: id,
        },
        mass: DEFAULT_MASS,
    };
    match physics.add_body(desc) {
        Ok(body) => Some(body),
        Err(e) => {
            log::warn!("the scenery item {index} of `{area}` has no collider: {e}");
            None
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
