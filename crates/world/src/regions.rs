//! Regions and region travel (ENG-WORLD, Regions and region travel): one active region,
//! prefetching the far side of the nearest transition point, and crossings.

use std::collections::{BTreeMap, BTreeSet};

use mudwright_assets::{AssetRef, Assets, LoadGroup, Priority};
use mudwright_core::math::Vec3;
use mudwright_ecs::{Transform, World};

use crate::area::{AreaTable, MARGIN, Relation, TransitionPoint};
use mudwright_core::WorkerPool;

use crate::stream::{Places, Slice, Streaming};

struct Prefetch {
    point: TransitionPoint,
    group: LoadGroup,
}

/// The world's regions, one of them active.
pub struct Regions {
    tables: BTreeMap<String, AreaTable>,
    region: String,
    streaming: Streaming,
    prefetch: Option<Prefetch>,
}

/// The far side of a transition point: the region's terrain and the assets of the areas
/// required at a position of it, ignoring conditions.
fn far_side(table: &AreaTable, at: Vec3) -> Vec<AssetRef> {
    let mut paths: BTreeSet<String> = table.terrain.iter().cloned().collect();
    for a in table.areas.values() {
        if a.relation(at, true) == Relation::Required {
            paths.extend(a.assets.iter().cloned());
        }
    }
    paths
        .iter()
        .filter_map(|p| AssetRef::parse(p).ok())
        .collect()
}

impl Regions {
    /// The world's regions with `region` active and every area of it active; a world load
    /// then checks the conditions.
    pub fn new(tables: BTreeMap<String, AreaTable>, region: &str) -> Self {
        let table = tables.get(region).cloned().unwrap_or_else(|| AreaTable {
            region: region.to_owned(),
            ..AreaTable::default()
        });
        let active = table.areas.keys().cloned().collect();
        Self {
            tables,
            region: region.to_owned(),
            streaming: Streaming::new(table, active),
            prefetch: None,
        }
    }

    /// The active region.
    pub fn region(&self) -> &str {
        &self.region
    }

    /// The active region's streaming.
    pub fn streaming(&self) -> &Streaming {
        &self.streaming
    }

    /// The active region's streaming, mutably.
    pub fn streaming_mut(&mut self) -> &mut Streaming {
        &mut self.streaming
    }

    /// Applies every region's rebuilt area table, as hot reload delivers them: later region
    /// entries use them, and the active region's applies now, as [`Streaming::reload_table`]
    /// says, with `active` naming its areas whose conditions hold. Returns the warnings.
    pub fn reload_tables(
        &mut self,
        world: &mut World,
        tables: BTreeMap<String, AreaTable>,
        active: &BTreeSet<String>,
    ) -> Vec<String> {
        self.tables = tables;
        let table = self
            .tables
            .get(&self.region)
            .cloned()
            .unwrap_or_else(|| AreaTable {
                region: self.region.clone(),
                ..AreaTable::default()
            });
        let warnings = self.streaming.reload_table(world, &table, active);
        let placed = self.tables.values().flat_map(|t| t.placed.keys().copied());
        self.streaming.refresh_placed_index(placed);
        warnings
    }

    /// The transition point whose far side is being prefetched.
    pub fn prefetching(&self) -> Option<&TransitionPoint> {
        self.prefetch.as_ref().map(|p| &p.point)
    }

    /// The load-set update, with the prefetch: one at a time, for the nearest transition
    /// point whose prefetch distance holds the focus, released once the focus is past that
    /// distance plus the margin.
    pub fn update(
        &mut self,
        focus: Vec3,
        assets: &mut Assets,
        pool: &mut WorkerPool<Assets>,
        places: &Places,
    ) {
        self.streaming.update(focus, assets, pool, places);
        let nearest = self
            .streaming
            .table()
            .transitions
            .iter()
            .filter(|t| t.position.distance(focus) <= t.prefetch_distance)
            .min_by(|a, b| {
                a.position
                    .distance(focus)
                    .total_cmp(&b.position.distance(focus))
                    .then(a.entity.cmp(&b.entity))
            })
            .cloned();
        match (&self.prefetch, nearest) {
            (Some(p), Some(n)) if p.point.entity == n.entity => {}
            (_, Some(n)) => {
                let list = self
                    .tables
                    .get(&n.region)
                    .map(|t| far_side(t, n.target_position))
                    .unwrap_or_default();
                // The new group is requested before the old one drops.
                let group = LoadGroup::request(assets, &list, Priority::Background);
                self.prefetch = Some(Prefetch { point: n, group });
            }
            (Some(p), None) => {
                if p.point.position.distance(focus) > p.point.prefetch_distance + MARGIN {
                    self.prefetch = None;
                }
            }
            (None, None) => {}
        }
    }

    /// Crosses a transition point: the old region's areas unload, the target region becomes
    /// active with its conditions checked by `active`, and the player, if spawned, moves to the
    /// target.
    /// Returns the arrival position; the caller enters Hold until the surroundings load.
    pub fn cross(
        &mut self,
        point: &TransitionPoint,
        world: &mut World,
        assets: &mut Assets,
        pool: &mut WorkerPool<Assets>,
        places: &Places,
        active: &dyn Fn(&AreaTable) -> BTreeSet<String>,
    ) -> Vec3 {
        // The prefetch is raised to urgent on crossing, and kept until the target's areas
        // have requested their groups.
        if let Some(p) = &self.prefetch {
            p.group.raise(assets, Priority::Urgent);
        }
        let kept = self.prefetch.take();
        self.streaming.unload_region(world, assets, pool, places);
        let table = self
            .tables
            .get(&point.region)
            .cloned()
            .unwrap_or_else(|| AreaTable {
                region: point.region.clone(),
                ..AreaTable::default()
            });
        let active = active(&table);
        self.streaming.switch_region(table, active);
        self.region = point.region.clone();
        let arrival = point.target_position;
        // The player arrives at the target.
        if let Some(e) = self.streaming.player_entity() {
            world.teleport(e, Transform::from_translation(arrival));
        }
        self.streaming.update(arrival, assets, pool, places);
        self.streaming.raise_required(assets);
        drop(kept);
        // Spawning in Hold runs in one pass.
        self.streaming.step(world, assets, Slice::Unlimited);
        arrival
    }
}
