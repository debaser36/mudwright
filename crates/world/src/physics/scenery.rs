//! Scenery colliders (ENG-PHYS, Physics crate and the world layer): each area's scenery block
//! becomes one static collider per item whose file has collision. Step 2 inserts them in
//! time slices while the area spawns, and the area counts as loaded only once all of them
//! are in. Once the area has unloaded, they are removed in time slices too.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use mudwright_assets::{AssetRef, Assets};
use mudwright_physics::{
    BodyDesc, BodyId, BodyKind, COLLISION_SUB_ASSET, CollisionAsset, DEFAULT_MASS, Layer, Owner,
    PhysicsWorld, Pose,
};

use crate::stream::{SceneryItem, Slice};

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
    /// Colliders of areas that unloaded and of replaced scenery, removed oldest first.
    removing: VecDeque<BodyId>,
}

impl SceneryColliders {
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
        let Self { areas, removing } = self;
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
            if let Some(old) = a.next.take() {
                removing.extend(old.bodies);
            }
            a.next = Some(Version {
                items: Arc::clone(items),
                area: Arc::from(area),
                bodies: Vec::new(),
                next: 0,
            });
        }
        let Some(v) = a.next.as_mut() else {
            return true;
        };
        let (start, before) = (Instant::now(), slice.spent);
        while v.next < v.items.len() && slice.more() {
            let index = v.next;
            v.next += 1;
            if let Some(body) = collider(physics, assets, &v.area, index, &v.items[index]) {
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
/// is loaded. The group that loaded the area holds it.
fn collider(
    physics: &mut PhysicsWorld,
    assets: &Assets,
    area: &Arc<str>,
    index: usize,
    item: &SceneryItem,
) -> Option<BodyId> {
    let mesh = item.asset.as_ref()?;
    let collision = AssetRef::parse(&format!("{}#{COLLISION_SUB_ASSET}", mesh.path())).ok()?;
    let id = collision.id();
    let value = assets.value(id)?;
    let asset = value.downcast_ref::<CollisionAsset>()?;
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
