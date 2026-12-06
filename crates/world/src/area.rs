//! The area table and the relations of areas to the streaming focus (ENG-WORLD, Area model;
//! Surroundings the player needs), and the cooker's report on a region's areas.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use mudwright_content::{Checked, CompiledCondition, Value, ValueKind};
use mudwright_core::math::Vec3;

use crate::bounds::Aabb;
use crate::place::{BoundsSource, DEFAULT_LOAD_DISTANCE, PLACE_KIND, area_bounds};

/// The lead: 3 s at the streaming traversal speed of 12 m/s, in meters.
pub const LEAD: f32 = 36.0;
/// How far past its load distance the focus goes before an area leaves the load set.
pub const MARGIN: f32 = 20.0;
/// The spacing of the worst-case report's sample grid, in meters.
pub const REPORT_GRID: f32 = 10.0;

/// One area as the area table holds it.
#[derive(Debug, Clone)]
pub struct AreaInfo {
    /// The place entry's ID.
    pub id: String,
    /// Its bounds; `None` only for an empty always-loaded area.
    pub bounds: Option<Aabb>,
    /// Its load distance, or `None` if it is always loaded.
    pub load_distance: Option<f32>,
    /// Its condition, if it has one.
    pub condition: Option<CompiledCondition>,
    /// The assets its place entry names, and its visitors' assets, by logical path, sorted.
    pub assets: Vec<String>,
    /// Its visitor list: the routine NPCs that can stand in it, or whose routes pass within
    /// its load distance (ENG-SIM, Unloaded NPCs).
    pub visitors: Vec<u64>,
}

/// How an area relates to the focus (ENG-WORLD, Surroundings the player needs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Relation {
    /// Neither wanted nor required.
    Unwanted,
    /// Within its load distance: it enters the load set.
    Wanted,
    /// Within its load distance minus the lead: it must be loaded, or the player is held.
    Required,
}

impl AreaInfo {
    /// The distance from a point to the area's bounds.
    pub fn distance(&self, p: Vec3) -> f32 {
        self.bounds.map_or(f32::INFINITY, |b| b.distance_to(p))
    }

    /// The area's relation to the focus, if it is active. An always-loaded area is always
    /// required. One whose load distance is shorter than the lead is required once the focus
    /// touches its bounds.
    pub fn relation(&self, focus: Vec3, active: bool) -> Relation {
        if !active {
            return Relation::Unwanted;
        }
        let Some(load) = self.load_distance else {
            return Relation::Required;
        };
        let d = self.distance(focus);
        if d <= (load - LEAD).max(0.0) {
            Relation::Required
        } else if d <= load {
            Relation::Wanted
        } else {
            Relation::Unwanted
        }
    }

    /// Whether a loaded area leaves the load set at this focus, being active: once the focus
    /// is past its load distance by the margin.
    pub fn past_margin(&self, focus: Vec3) -> bool {
        self.load_distance
            .is_some_and(|load| self.distance(focus) > load + MARGIN)
    }
}

/// A transition point to another region, with its target position, which the cooker
/// records so the prefetch needs no entry of the other region (ENG-WORLD, Regions and region
/// travel).
#[derive(Debug, Clone, PartialEq)]
pub struct TransitionPoint {
    /// The placed entity, as `<place>#<name>`.
    pub entity: String,
    /// Where it stands.
    pub position: Vec3,
    /// The target region.
    pub region: String,
    /// The target placed entity there, as `<place>#<name>`.
    pub target: String,
    /// The target entity's position, where the player arrives.
    pub target_position: Vec3,
    /// How near the focus comes before the far side is prefetched.
    pub prefetch_distance: f32,
}

/// The default prefetch distance of a transition point, in meters.
pub const DEFAULT_PREFETCH_DISTANCE: f32 = 100.0;

/// The areas of one region, as the cooker builds them.
#[derive(Debug, Clone, Default)]
pub struct AreaTable {
    /// The region entry's ID.
    pub region: String,
    /// Its areas, by place entry ID.
    pub areas: BTreeMap<String, AreaInfo>,
    /// Its transition points to other regions.
    pub transitions: Vec<TransitionPoint>,
    /// The placed-ID index: every placed entity's persistent ID with its area (ENG-SAVE,
    /// Area and destroyed records).
    pub placed: BTreeMap<u64, String>,
    /// The named-entity table of every region, shared by all tables (ENG-ENT, Entities
    /// that aren't loaded).
    pub named: std::sync::Arc<BTreeMap<u64, NamedEntity>>,
    /// The routine table and the cooked routes, shared by all tables (ENG-SIM, Unloaded
    /// NPCs).
    pub sim: std::sync::Arc<crate::sim::SimTable>,
    /// The region's view distance (ENG-WORLD, Beyond the loaded areas).
    pub view_distance: f32,
    /// The region's terrain asset, from its region entry, or `None` for a region without
    /// terrain (ENG-WORLD, Terrain).
    pub terrain: Option<String>,
    /// The region's default reverb preset, outside every interior volume (ENG-AUD, Reverb).
    pub reverb: mudwright_audio::ReverbPreset,
    /// The region's route graph, in memory with the table while the region is active
    /// (ENG-PHYS, Route graph); `None` for a table cooked with straight routes.
    pub route_graph: Option<std::sync::Arc<mudwright_physics::RouteGraph>>,
}

/// A placed entity that a condition or effect names, as the named-entity table holds it:
/// enough to read and change it while its place entry isn't in memory.
#[derive(Debug, Clone, PartialEq)]
pub struct NamedEntity {
    /// Its place entry, which is its area.
    pub place: String,
    /// Its name in the place entry.
    pub name: String,
    /// The transform content gives it.
    pub transform: mudwright_ecs::Transform,
    /// Its persistent parent, if content gives one.
    pub parent: Option<u64>,
    /// The defining entry its `defines` names.
    pub defines: Option<String>,
    /// Its inline `components` table, as content wrote it.
    pub components: Option<Value>,
    /// Its own `items` rows.
    pub items: Vec<crate::items::Row>,
}

/// The placed entities that content's conditions and effects name: by `<place>#<name>`,
/// or by a unique entry's ID, which names its one placement.
fn named_entities(all: &[&Checked]) -> BTreeSet<(String, String)> {
    use mudwright_content::{Compiled, CompiledEffect, EntityName};
    let mut named = BTreeSet::new();
    let mut unique = BTreeSet::new();
    let mut collect = |c: &Compiled, named: &mut BTreeSet<(String, String)>| {
        let mut stack = vec![c];
        while let Some(c) = stack.pop() {
            match c {
                Compiled::Entity(EntityName::Placed { place, name }) => {
                    named.insert((place.clone(), name.clone()));
                }
                Compiled::Entity(EntityName::Unique { id, .. }) => {
                    unique.insert(id.clone());
                }
                Compiled::ToFloat(a) | Compiled::Not(a) | Compiled::Neg(a) => stack.push(a),
                Compiled::And(a, b)
                | Compiled::Or(a, b)
                | Compiled::Add(a, b)
                | Compiled::Sub(a, b)
                | Compiled::Compare(_, a, b) => stack.extend([a.as_ref(), b.as_ref()]),
                Compiled::Call { args, .. } => stack.extend(args.iter()),
                Compiled::Quant {
                    collection, body, ..
                } => stack.extend([collection.as_ref(), body.as_ref()]),
                _ => {}
            }
        }
    };
    for c in all {
        for (_, cond) in &c.conditions {
            collect(&cond.tree, &mut named);
        }
        for (_, list) in &c.effects {
            for e in list {
                match e {
                    CompiledEffect::Call { args, .. } => {
                        args.iter().for_each(|a| collect(a, &mut named));
                    }
                    CompiledEffect::Assign { value, .. } => collect(value, &mut named),
                }
            }
        }
    }
    // A named unique entry's placement.
    for c in all.iter().filter(|c| c.entry.kind == PLACE_KIND) {
        for (name, item) in entity_items(c) {
            if item
                .get("defines")
                .and_then(Value::as_str)
                .is_some_and(|d| unique.contains(d))
            {
                named.insert((c.entry.id.clone(), name.to_owned()));
            }
        }
    }
    named
}

fn collect_assets(v: &Value, out: &mut BTreeSet<String>) {
    match &v.kind {
        ValueKind::Table(fields) => {
            for (key, _, value) in fields {
                match (key.as_str(), &value.kind) {
                    ("asset", ValueKind::String(path)) => {
                        out.insert(path.clone());
                    }
                    _ => collect_assets(value, out),
                }
            }
        }
        ValueKind::Array(items) => items.iter().for_each(|i| collect_assets(i, out)),
        _ => {}
    }
}

/// The collision sub-assets of a place entry's scenery items whose files have one, so the
/// area's load group loads them with its meshes (ENG-PHYS, Physics crate and the world layer).
fn scenery_collision(fields: &Value, source: &dyn BoundsSource) -> Vec<String> {
    let Some(ValueKind::Array(items)) = fields.get("scenery").map(|v| &v.kind) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| item.get("asset").and_then(Value::as_str))
        .filter(|path| source.has_collision(path))
        .map(|path| {
            let file = path.split_once('#').map_or(path, |(file, _)| file);
            format!("{file}#{}", mudwright_physics::COLLISION_SUB_ASSET)
        })
        .collect()
}

/// The collision sub-assets that give the shapes of a place entry's triggers and water
/// bodies of shape `asset`, so the area's load group loads them too and they have their
/// bodies once the area spawns.
fn volume_collision(fields: &Value, source: &dyn BoundsSource) -> Vec<String> {
    let Some(ValueKind::Array(items)) = fields.get("entities").map(|v| &v.kind) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for components in items.iter().filter_map(|item| item.get("components")) {
        for component in [
            crate::trigger::TRIGGER_COMPONENT,
            crate::water::WATER_COMPONENT,
        ] {
            let Some(table) = components.get(component) else {
                continue;
            };
            if table.get("shape").and_then(Value::as_str) != Some("asset") {
                continue;
            }
            let Some(path) = table.get("asset").and_then(Value::as_str) else {
                continue;
            };
            if source.has_collision(path) {
                let file = path.split_once('#').map_or(path, |(file, _)| file);
                out.push(format!("{file}#{}", mudwright_physics::COLLISION_SUB_ASSET));
            }
        }
    }
    out
}

/// The region entry `region` among validated entries.
fn region_entry<'a>(all: &[&'a Checked], region: &str) -> Option<&'a mudwright_content::Entry> {
    all.iter()
        .find(|c| c.entry.kind == crate::place::REGION_KIND && c.entry.id == region)
        .map(|c| &c.entry)
}

/// The area tables of every region, from validated place entries, with the default clock
/// and straight routes for the routines.
pub fn area_tables<'a>(
    entries: impl IntoIterator<Item = &'a Checked>,
    source: &dyn BoundsSource,
) -> BTreeMap<String, AreaTable> {
    let cook = crate::sim::SimCook {
        clock: crate::clock::ClockSettings::default(),
        routes: &crate::sim::StraightRoutes,
    };
    area_tables_sim(entries, source, &cook).0
}

/// The area tables of every region, with the routine table, routes, and visitor lists
/// built for the game's clock and route graph; and the cooker's warnings about routines.
pub fn area_tables_sim<'a>(
    entries: impl IntoIterator<Item = &'a Checked>,
    source: &dyn BoundsSource,
    cook: &crate::sim::SimCook<'_>,
) -> (BTreeMap<String, AreaTable>, Vec<String>) {
    let all: Vec<&Checked> = entries.into_iter().collect();
    let mut tables = area_tables_plain(all.iter().copied(), source);
    let warnings = crate::sim::add_routines(&mut tables, &all, cook);
    for table in tables.values_mut() {
        table.route_graph = cook.routes.graph(&table.region);
    }
    (tables, warnings)
}

fn area_tables_plain<'a>(
    entries: impl IntoIterator<Item = &'a Checked>,
    source: &dyn BoundsSource,
) -> BTreeMap<String, AreaTable> {
    let mut tables: BTreeMap<String, AreaTable> = BTreeMap::new();
    let all: Vec<&Checked> = entries.into_iter().collect();
    let places: Vec<&Checked> = all
        .iter()
        .copied()
        .filter(|c| c.entry.kind == PLACE_KIND)
        .collect();
    let wanted = named_entities(&all);
    let items = crate::items::ItemIndex::of(all.iter().copied());
    let mut named: BTreeMap<u64, NamedEntity> = BTreeMap::new();
    for &c in &places {
        for (name, item) in entity_items(c) {
            if !wanted.contains(&(c.entry.id.clone(), name.to_owned())) {
                continue;
            }
            named.insert(
                crate::ids::placed_id(&c.entry.id, name),
                NamedEntity {
                    place: c.entry.id.clone(),
                    name: name.to_owned(),
                    transform: crate::place::transform(item).unwrap_or_default(),
                    parent: item
                        .get("parent")
                        .and_then(Value::as_str)
                        .map(|p| crate::ids::placed_id(&c.entry.id, p)),
                    defines: item
                        .get("defines")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    components: item.get("components").cloned(),
                    items: crate::items::rows(item.get("items")),
                },
            );
        }
    }
    let named = std::sync::Arc::new(named);
    for &c in &places {
        let e = &c.entry;
        let Some(region) = e.fields.get("region").and_then(Value::as_str) else {
            continue;
        };
        let always = e.fields.get("always_loaded").and_then(Value::as_bool) == Some(true);
        let load = e
            .fields
            .get("load_distance")
            .map_or(Some(DEFAULT_LOAD_DISTANCE), |v| match v.kind {
                ValueKind::Float(f) => Some(f as f32),
                ValueKind::Int(i) => Some(i as f32),
                _ => Some(DEFAULT_LOAD_DISTANCE),
            });
        let mut assets = BTreeSet::new();
        collect_assets(&e.fields, &mut assets);
        assets.extend(scenery_collision(&e.fields, source));
        assets.extend(volume_collision(&e.fields, source));

        let condition = c
            .conditions
            .iter()
            .find(|(path, _)| path == "when")
            .map(|(_, cond)| cond.clone());
        let table = tables
            .entry(region.to_owned())
            .or_insert_with(|| AreaTable {
                region: region.to_owned(),
                areas: BTreeMap::new(),
                transitions: Vec::new(),
                placed: BTreeMap::new(),
                named: named.clone(),
                sim: std::sync::Arc::default(),
                route_graph: None,
                view_distance: region_entry(&all, region).map_or(
                    crate::place::DEFAULT_VIEW_DISTANCE,
                    crate::place::view_distance,
                ),
                terrain: region_entry(&all, region)
                    .and_then(|e| e.fields.get("terrain"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                reverb: region_entry(&all, region)
                    .and_then(|e| e.fields.get("reverb"))
                    .and_then(Value::as_str)
                    .and_then(mudwright_audio::ReverbPreset::from_name)
                    .unwrap_or_default(),
            });
        for (name, item) in entity_items(c) {
            let carrier = crate::ids::placed_id(&e.id, name);
            table.placed.insert(carrier, e.id.clone());
            // Its starting items' IDs too, which the cooker enumerates (ENG-ENT, Starting
            // items).
            let mut rows: Vec<crate::items::Row> = item
                .get("defines")
                .and_then(Value::as_str)
                .map(|d| items.rows_of(d).to_vec())
                .unwrap_or_default();
            rows.extend(crate::items::rows(item.get("items")));
            let mut flat = Vec::new();
            for st in items.stacks(&format!("{}#{name}", e.id), &rows) {
                st.flatten(carrier, &mut flat);
            }
            for (_, st) in flat {
                table.placed.insert(st.id, e.id.clone());
            }
        }
        table.areas.insert(
            e.id.clone(),
            AreaInfo {
                id: e.id.clone(),
                bounds: area_bounds(e, source),
                load_distance: if always { None } else { load },
                condition,
                assets: assets.into_iter().collect(),
                visitors: Vec::new(),
            },
        );
    }
    // Transition points, with their targets' positions from the other regions' places.
    let positions: BTreeMap<String, Vec3> = places
        .iter()
        .flat_map(|c| {
            entity_items(c).map(move |(name, item)| (format!("{}#{name}", c.entry.id), item))
        })
        .filter_map(|(key, item)| {
            crate::place::transform(item)
                .ok()
                .map(|t| (key, t.translation))
        })
        .collect();
    for c in &places {
        let Some(region) = c.entry.fields.get("region").and_then(Value::as_str) else {
            continue;
        };
        for (name, item) in entity_items(c) {
            let Some(t) = item.get("transition") else {
                continue;
            };
            let target = t
                .get("target")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let point = TransitionPoint {
                entity: format!("{}#{name}", c.entry.id),
                position: crate::place::transform(item).map_or(Vec3::ZERO, |t| t.translation),
                region: t
                    .get("region")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                target_position: positions.get(&target).copied().unwrap_or(Vec3::ZERO),
                target,
                prefetch_distance: t.get("prefetch_distance").map_or(
                    DEFAULT_PREFETCH_DISTANCE,
                    |v| match v.kind {
                        ValueKind::Float(f) => f as f32,
                        ValueKind::Int(i) => i as f32,
                        _ => DEFAULT_PREFETCH_DISTANCE,
                    },
                ),
            };
            if let Some(table) = tables.get_mut(region) {
                table.transitions.push(point);
            }
        }
    }
    tables
}

/// A place's named entities with their tables.
fn entity_items(c: &Checked) -> impl Iterator<Item = (&str, &Value)> {
    let items: &[Value] = match c.entry.fields.get("entities").map(|v| &v.kind) {
        Some(ValueKind::Array(items)) => items,
        _ => &[],
    };
    items
        .iter()
        .filter_map(|i| i.get("id").and_then(Value::as_str).map(|n| (n, i)))
}

/// The cooker's report on one region: each area's size, the worst-case set of areas loaded
/// at any sampled position, and warnings (ENG-WORLD-012, ENG-WORLD-017).
#[derive(Debug, Clone, Default)]
pub struct RegionReport {
    /// The region.
    pub region: String,
    /// Each area with the total size of its assets, in bytes.
    pub sizes: Vec<(String, u64)>,
    /// The position with the largest loaded set.
    pub worst_position: Vec3,
    /// The areas loaded there.
    pub worst_set: Vec<String>,
    /// Their assets' total size, each shared asset counted once.
    pub worst_total: u64,
    /// Warnings: short load distances, and a worst case over the budget.
    pub warnings: Vec<String>,
}

impl fmt::Display for RegionReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "region `{}`:", self.region)?;
        for (id, size) in &self.sizes {
            writeln!(f, "  area `{id}`: {size} bytes")?;
        }
        let p = self.worst_position;
        writeln!(
            f,
            "  worst case at ({:.0}, {:.0}, {:.0}): {} bytes in {}",
            p.x,
            p.y,
            p.z,
            self.worst_total,
            self.worst_set.join(", ")
        )?;
        for w in &self.warnings {
            writeln!(f, "  warning: {w}")?;
        }
        Ok(())
    }
}

/// The positions the worst case is sampled at: a grid at the bottom of the region's
/// content, over the area bounds grown by their load distances, plus the center of every
/// area's bounds. A region's terrain, once it has one, puts the grid at terrain height.
fn sample_positions(table: &AreaTable) -> Vec<Vec3> {
    // Every area's center and corners, so floors above and below the grid are sampled.
    let mut out: Vec<Vec3> = Vec::new();
    for b in table.areas.values().filter_map(|a| a.bounds) {
        out.push(b.center());
        for i in 0..8 {
            out.push(Vec3::new(
                if i & 1 == 0 { b.min.x } else { b.max.x },
                if i & 2 == 0 { b.min.y } else { b.max.y },
                if i & 4 == 0 { b.min.z } else { b.max.z },
            ));
        }
    }
    let mut reach: Option<Aabb> = None;
    for a in table.areas.values() {
        if let (Some(b), Some(load)) = (a.bounds, a.load_distance) {
            let grown = Aabb::new(b.min - Vec3::splat(load), b.max + Vec3::splat(load));
            reach = Some(reach.map_or(grown, |r| r.union(grown)));
        }
    }
    let bottom = table
        .areas
        .values()
        .filter_map(|a| a.bounds.map(|b| b.min.y))
        .fold(f32::INFINITY, f32::min);
    if let Some(r) = reach
        && bottom.is_finite()
    {
        let steps = |min: f32, max: f32| ((max - min) / REPORT_GRID).ceil() as i64;
        for i in 0..=steps(r.min.x, r.max.x) {
            for k in 0..=steps(r.min.z, r.max.z) {
                out.push(Vec3::new(
                    r.min.x + i as f32 * REPORT_GRID,
                    bottom,
                    r.min.z + k as f32 * REPORT_GRID,
                ));
            }
        }
    }
    out
}

/// Builds a region's report: `tables` holds the other regions, whose prefetched assets count
/// where a prefetch runs; `size` gives an asset's size in bytes, and `budget` is the memory
/// the loaded set may use. Conditions are ignored, so variants count together and
/// the report errs high.
pub fn region_report(
    table: &AreaTable,
    tables: &BTreeMap<String, AreaTable>,
    size: &dyn Fn(&str) -> u64,
    budget: u64,
) -> RegionReport {
    let mut report = RegionReport {
        region: table.region.clone(),
        ..RegionReport::default()
    };
    for a in table.areas.values() {
        report
            .sizes
            .push((a.id.clone(), a.assets.iter().map(|p| size(p)).sum()));
        if let Some(load) = a.load_distance
            && load < LEAD
        {
            report.warnings.push(format!(
                "the place `{}` has a load distance of {load} m, shorter than the {LEAD} m lead, so it has no time to load; it is required once the player touches its bounds",
                a.id
            ));
        }
    }
    for p in sample_positions(table) {
        let set: Vec<&AreaInfo> = table
            .areas
            .values()
            .filter(|a| a.relation(p, true) != Relation::Unwanted)
            .collect();
        let mut assets: BTreeSet<&str> = set
            .iter()
            .flat_map(|a| a.assets.iter().map(String::as_str))
            .collect();
        // A prefetch running here shares memory with the region's own areas.
        if let Some(t) = table
            .transitions
            .iter()
            .filter(|t| t.position.distance(p) <= t.prefetch_distance)
            .min_by(|a, b| a.position.distance(p).total_cmp(&b.position.distance(p)))
            && let Some(target) = tables.get(&t.region)
        {
            for a in target.areas.values() {
                if a.relation(t.target_position, true) == Relation::Required {
                    assets.extend(a.assets.iter().map(String::as_str));
                }
            }
        }
        let total: u64 = assets.iter().map(|path| size(path)).sum();
        if total > report.worst_total || report.worst_set.is_empty() {
            report.worst_total = total;
            report.worst_position = p;
            report.worst_set = set.iter().map(|a| a.id.clone()).collect();
        }
    }
    if report.worst_total > budget {
        let p = report.worst_position;
        report.warnings.push(format!(
            "at ({:.0}, {:.0}, {:.0}) the loaded areas need {} bytes, over the budget of {budget}",
            p.x, p.y, p.z, report.worst_total
        ));
    }
    report
}

/// The worst-case set at one position, as the report computes it.
pub fn loaded_set_at(table: &AreaTable, p: Vec3) -> Vec<String> {
    table
        .areas
        .values()
        .filter(|a| a.relation(p, true) != Relation::Unwanted)
        .map(|a| a.id.clone())
        .collect()
}

#[cfg(test)]
mod tests;
