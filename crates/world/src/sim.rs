//! Plausible simulation's cooked data and derivation (ENG-SIM, Unloaded NPCs; Routes): the
//! routine table, cooked routes, visitor lists, and the derived position of an NPC from its
//! routine, the clock, and world state. Derivation reads only what is in memory.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mudwright_content::{Checked, Compiled, Value as Content, ValueKind};
use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::Transform;
use mudwright_physics::RouteGraph;

use crate::area::AreaTable;
use crate::clock::{Clock, ClockSettings, MS_PER_MINUTE};
use crate::define::CHARACTER_KIND;
use crate::ids::placed_id;
use crate::place::PLACE_KIND;
use crate::routine::{Routine, marker};

/// How far apart a route is sampled against areas' load distances, in meters.
const SAMPLE: f32 = 5.0;

/// A cooked route between two markers: a polyline with the distance along it at each
/// point, so reading the point at a distance is a binary search.
#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    points: Vec<Vec3>,
    at: Vec<f32>,
}

impl Route {
    /// The route through these points.
    pub fn new(points: Vec<Vec3>) -> Self {
        let mut at = Vec::with_capacity(points.len());
        let mut total = 0.0;
        for (i, p) in points.iter().enumerate() {
            if i > 0 {
                total += p.distance(points[i - 1]);
            }
            at.push(total);
        }
        Self { points, at }
    }

    /// Its length, in meters.
    pub fn length(&self) -> f32 {
        self.at.last().copied().unwrap_or(0.0)
    }

    /// The point at a distance along it; past its end, its last point.
    pub fn point_at(&self, distance: f32) -> Vec3 {
        let Some(&last) = self.points.last() else {
            return Vec3::ZERO;
        };
        if distance <= 0.0 {
            return self.points[0];
        }
        if distance >= self.length() {
            return last;
        }
        let i = self.at.partition_point(|d| *d <= distance);
        let (a, b) = (self.points[i - 1], self.points[i]);
        let span = self.at[i] - self.at[i - 1];
        if span <= 0.0 {
            return b;
        }
        a + (b - a) * ((distance - self.at[i - 1]) / span)
    }

    /// The distance along the route of its point nearest to `p`.
    pub fn nearest(&self, p: Vec3) -> f32 {
        let mut best = (f32::INFINITY, 0.0);
        for i in 1..self.points.len() {
            let (a, b) = (self.points[i - 1], self.points[i]);
            let ab = b - a;
            let len2 = ab.length_squared();
            let t = if len2 > 0.0 {
                ((p - a).dot(ab) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let d = (a + ab * t).distance_squared(p);
            if d < best.0 {
                best = (d, self.at[i - 1] + (self.at[i] - self.at[i - 1]) * t);
            }
        }
        best.1
    }

    /// The direction of travel at a distance along it, flat on the ground; zero for a
    /// route of no length.
    pub fn heading_at(&self, distance: f32) -> Vec3 {
        if self.points.len() < 2 {
            return Vec3::ZERO;
        }
        let i = self
            .at
            .partition_point(|d| *d <= distance)
            .clamp(1, self.points.len() - 1);
        let d = self.points[i] - self.points[i - 1];
        Vec3::new(d.x, 0.0, d.z).normalize_or_zero()
    }
}

/// Where routes come from at cook time: the route graph of the physics and movement spec.
/// The same two points of a region always give the same route.
pub trait RouteSource {
    /// The route's points from one marker to another, both included; `None` if no route
    /// connects them.
    fn route(&self, region: &str, from: Vec3, to: Vec3) -> Option<Vec<Vec3>>;

    /// The region's route graph, which its area table keeps; `None` if routes don't come
    /// from one.
    fn graph(&self, _region: &str) -> Option<Arc<RouteGraph>> {
        None
    }
}

/// Routes as straight lines, for content cooked without route graphs.
#[derive(Debug, Clone, Copy, Default)]
pub struct StraightRoutes;

impl RouteSource for StraightRoutes {
    fn route(&self, _: &str, from: Vec3, to: Vec3) -> Option<Vec<Vec3>> {
        Some(vec![from, to])
    }
}

/// Routes from the regions' route graphs, by region entry ID (ENG-PHYS, Route graph). A
/// region with no graph has no routes.
#[derive(Debug, Clone, Default)]
pub struct RouteGraphs(pub BTreeMap<String, Arc<RouteGraph>>);

impl RouteSource for RouteGraphs {
    fn route(&self, region: &str, from: Vec3, to: Vec3) -> Option<Vec<Vec3>> {
        self.0.get(region)?.route(from, to)
    }

    fn graph(&self, region: &str) -> Option<Arc<RouteGraph>> {
        self.0.get(region).cloned()
    }
}

/// A marker a role is bound to, as the routine table holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct Marker {
    /// The marker entity's persistent ID.
    pub id: u64,
    /// Its position as content gives it.
    pub position: Vec3,
    /// Its rotation as content gives it, which an NPC doing an activity there faces.
    pub facing: Quat,
    /// Its area.
    pub area: String,
}

/// A placed NPC with a routine, as the routine table holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct RoutineEntry {
    /// The NPC's persistent ID.
    pub id: u64,
    /// Its `<place entry>#<name>`.
    pub name: String,
    /// Its area.
    pub area: String,
    /// Its character entry.
    pub character: String,
    /// Its region.
    pub region: String,
    /// Its role bindings.
    pub roles: BTreeMap<String, Marker>,
    /// The transform its place entry gives it.
    pub transform: mudwright_ecs::Transform,
    /// Its inline `components` table, as content wrote it.
    pub components: Option<Content>,
    /// Its own `items` rows.
    pub items: Vec<crate::items::Row>,
}

/// The cooked tables of plausible simulation, shared by every region's area table.
#[derive(Debug, Clone, Default)]
pub struct SimTable {
    /// The routine table: each placed NPC with a routine.
    pub npcs: BTreeMap<u64, RoutineEntry>,
    /// The route for each pair of markers a routine walks, from the first to the second.
    pub routes: BTreeMap<(u64, u64), Arc<Route>>,
}

/// What the cooker needs for routines beyond the entries.
pub struct SimCook<'a> {
    /// The clock's settings, for the day length and for walk times.
    pub clock: ClockSettings,
    /// Where routes come from.
    pub routes: &'a dyn RouteSource,
}

fn list(v: Option<&Content>) -> &[Content] {
    match v.map(|v| &v.kind) {
        Some(ValueKind::Array(items)) => items,
        _ => &[],
    }
}

fn hhmm(minutes: u32) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// Builds the routine table, the routes, and each area's visitor list into the area
/// tables, and adds the visitors' assets to the areas' asset lists. Returns the cooker's
/// warnings: walks that don't fit their period, and route stretches beyond every area's
/// load distance.
pub fn add_routines(
    tables: &mut BTreeMap<String, AreaTable>,
    entries: &[&Checked],
    cook: &SimCook<'_>,
) -> Vec<String> {
    let mut warnings = Vec::new();
    let routines: BTreeMap<&str, Routine> = entries
        .iter()
        .filter(|c| c.entry.kind == CHARACTER_KIND)
        .filter_map(|c| Some((c.entry.id.as_str(), Routine::of(c, cook.clock.hours)?)))
        .collect();
    let characters: BTreeMap<&str, &Checked> = entries
        .iter()
        .filter(|c| c.entry.kind == CHARACTER_KIND)
        .map(|c| (c.entry.id.as_str(), *c))
        .collect();
    let items: BTreeMap<&str, &Checked> = entries
        .iter()
        .filter(|c| c.entry.kind == crate::define::ITEM_KIND)
        .map(|c| (c.entry.id.as_str(), *c))
        .collect();
    // Every placed entity's position and region, by `<place>#<name>`.
    let mut placed: BTreeMap<(String, String), (Transform, String)> = BTreeMap::new();
    for c in entries.iter().filter(|c| c.entry.kind == PLACE_KIND) {
        let region = c
            .entry
            .fields
            .get("region")
            .and_then(Content::as_str)
            .unwrap_or("");
        for item in list(c.entry.fields.get("entities")) {
            if let (Some(name), Ok(t)) = (
                item.get("id").and_then(Content::as_str),
                crate::place::transform(item),
            ) {
                placed.insert(
                    (c.entry.id.clone(), name.to_owned()),
                    (t, region.to_owned()),
                );
            }
        }
    }
    let mut sim = SimTable::default();
    // Each marker's `<place>#<name>`; the marker pairs, from and to, that no route connects;
    // and the routines warned about for a pair, either way.
    let mut marker_names: BTreeMap<u64, String> = BTreeMap::new();
    let mut unrouted: BTreeSet<(u64, u64)> = BTreeSet::new();
    let mut warned: BTreeSet<(String, (u64, u64))> = BTreeSet::new();
    let mut visitors: BTreeMap<String, BTreeSet<u64>> = BTreeMap::new();
    let mut assets: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for c in entries.iter().filter(|c| c.entry.kind == PLACE_KIND) {
        let place = &c.entry.id;
        for item in list(c.entry.fields.get("entities")) {
            let (Some(name), Some(character)) = (
                item.get("id").and_then(Content::as_str),
                item.get("defines").and_then(Content::as_str),
            ) else {
                continue;
            };
            let Some(routine) = routines.get(character) else {
                continue;
            };
            let Some((_, region)) = placed.get(&(place.clone(), name.to_owned())) else {
                continue;
            };
            let mut roles = BTreeMap::new();
            if let Some(ValueKind::Table(t)) = item.get("roles").map(|r| &r.kind) {
                for (role, _, v) in t {
                    let (mp, mn) = marker(place, v.as_str().unwrap_or(""));
                    if let Some((t, _)) = placed.get(&(mp.clone(), mn.clone())) {
                        marker_names.insert(placed_id(&mp, &mn), format!("{mp}#{mn}"));
                        roles.insert(
                            role.clone(),
                            Marker {
                                id: placed_id(&mp, &mn),
                                position: t.translation,
                                facing: t.rotation,
                                area: mp,
                            },
                        );
                    }
                }
            }
            let id = placed_id(place, name);
            let full_name = format!("{place}#{name}");
            // Its assets: its body, and the meshes of its starting items.
            let mut mine: BTreeSet<String> = BTreeSet::new();
            if let Some(ch) = characters.get(character) {
                if let Some(body) = ch.entry.fields.get("body").and_then(Content::as_str) {
                    mine.insert(body.to_owned());
                }
                for row in list(ch.entry.fields.get("items"))
                    .iter()
                    .chain(list(item.get("items")))
                {
                    if let Some(mesh) = row
                        .get("item")
                        .and_then(Content::as_str)
                        .and_then(|i| items.get(i))
                        .and_then(|i| i.entry.fields.get("mesh"))
                        .and_then(Content::as_str)
                    {
                        mine.insert(mesh.to_owned());
                    }
                }
            }
            let table = tables.get(region);
            let mut visit = |area: &str| {
                visitors.entry(area.to_owned()).or_default().insert(id);
                assets
                    .entry(area.to_owned())
                    .or_default()
                    .extend(mine.iter().cloned());
            };
            for m in roles.values() {
                visit(&m.area);
            }
            // The routes its plans walk: from each period's marker to the next one's.
            for plan in &routine.plans {
                let n = plan.periods.len();
                for (i, period) in plan.periods.iter().enumerate() {
                    if n < 2 {
                        break;
                    }
                    let prev = &plan.periods[(i + n - 1) % n];
                    let (Some(from), Some(to)) = (roles.get(&prev.role), roles.get(&period.role))
                    else {
                        continue;
                    };
                    if from.id == to.id {
                        continue;
                    }
                    let route = sim.routes.entry((from.id, to.id)).or_insert_with(|| {
                        let points = cook.routes.route(region, from.position, to.position);
                        Arc::new(Route::new(points.unwrap_or_else(|| {
                            unrouted.insert((from.id, to.id));
                            vec![from.position, to.position]
                        })))
                    });
                    // One warning for each routine and pair, whichever way it is walked.
                    let pair = (from.id.min(to.id), from.id.max(to.id));
                    if unrouted.contains(&(from.id, to.id))
                        && warned.insert((character.to_owned(), pair))
                    {
                        let name = |m: &Marker| marker_names.get(&m.id).cloned();
                        warnings.push(format!(
                            "the routine of `{character}` walks between the markers `{}` and `{}`, which no route connects; its NPCs walk a straight line between them",
                            name(from).unwrap_or_default(),
                            name(to).unwrap_or_default(),
                        ));
                    }
                    let route = route.clone();
                    // Whether the walk fits in the period (ENG-SIM-012).
                    let next = plan.periods[(i + 1) % n].at;
                    let day = cook.clock.hours * 60;
                    let minutes = (next + day - period.at) % day;
                    let minutes = if minutes == 0 { day } else { minutes };
                    let walk_minutes =
                        route.length() / routine.pace * cook.clock.rate as f32 / 60.0;
                    if walk_minutes > minutes as f32 {
                        warnings.push(format!(
                            "the walk of `{full_name}` in the period at {} of the plan `{}` takes about {} clock minutes, longer than the period's {minutes}",
                            hhmm(period.at),
                            plan.id,
                            walk_minutes.ceil()
                        ));
                    }
                    // The areas whose load distance the route passes within, and the
                    // stretches beyond every area's (ENG-SIM-044, ENG-SIM-046).
                    let Some(table) = table else { continue };
                    let steps = (route.length() / SAMPLE).ceil().max(1.0) as usize;
                    let mut stretch: Option<(f32, f32)> = None;
                    let mut stretches = Vec::new();
                    for s in 0..=steps {
                        let d = route.length() * s as f32 / steps as f32;
                        let p = route.point_at(d);
                        let mut covered = false;
                        for info in table.areas.values() {
                            let within = match info.load_distance {
                                Some(load) => info.distance(p) <= load,
                                // An always-loaded area holds no NPC on its way.
                                None => false,
                            };
                            if within {
                                covered = true;
                                visit(&info.id);
                            }
                        }
                        match (covered, &mut stretch) {
                            (false, None) => stretch = Some((d, d)),
                            (false, Some(st)) => st.1 = d,
                            (true, Some(st)) => {
                                stretches.push(*st);
                                stretch = None;
                            }
                            (true, None) => {}
                        }
                    }
                    stretches.extend(stretch);
                    for (a, b) in stretches {
                        warnings.push(format!(
                            "the route of `{full_name}` from `{}` to `{}` lies beyond every area's load distance from {a:.0} m to {b:.0} m along it; a player there doesn't meet the NPC",
                            prev.role, period.role
                        ));
                    }
                }
            }
            sim.npcs.insert(
                id,
                RoutineEntry {
                    id,
                    name: full_name,
                    area: place.clone(),
                    character: character.to_owned(),
                    region: region.clone(),
                    roles,
                    transform: crate::place::transform(item).unwrap_or_default(),
                    components: item.get("components").cloned(),
                    items: crate::items::rows(item.get("items")),
                },
            );
        }
    }
    let sim = Arc::new(sim);
    for table in tables.values_mut() {
        table.sim = sim.clone();
        for info in table.areas.values_mut() {
            info.visitors = visitors
                .get(&info.id)
                .map(|v| v.iter().copied().collect())
                .unwrap_or_default();
            if let Some(more) = assets.get(&info.id) {
                let mut all: BTreeSet<String> = info.assets.iter().cloned().collect();
                all.extend(more.iter().cloned());
                info.assets = all.into_iter().collect();
            }
        }
    }
    warnings.sort();
    warnings.dedup();
    warnings
}

/// Where a routine places an NPC at a clock time.
#[derive(Debug, Clone, PartialEq)]
pub struct Derived {
    /// Its position.
    pub position: Vec3,
    /// The direction it walks in, or zero at rest.
    pub heading: Vec3,
    /// Its facing: along its heading on the way, and its marker's at rest.
    pub facing: Quat,
    /// Whether it is at its marker, doing its period's activity.
    pub at_rest: bool,
    /// The index of its current plan.
    pub plan: usize,
    /// The index of its current period in that plan.
    pub period: usize,
    /// The area of its current marker.
    pub marker_area: String,
}

/// The derived position of a routine NPC (ENG-SIM, Unloaded NPCs): the clock time since
/// its current period started, divided by the clock rate, is the real time it has walked;
/// times its pace, that is how far it is along the route from the previous period's marker
/// to the current one, and past the route's end it is at the marker. `holds` evaluates a
/// plan's condition. It reads no file, and `None` only for a role without a binding.
pub fn derive(
    entry: &RoutineEntry,
    routine: &Routine,
    sim: &SimTable,
    clock: &Clock,
    settings: &ClockSettings,
    holds: &dyn Fn(&Compiled) -> bool,
) -> Option<Derived> {
    let plan_index = routine.plan_now(holds);
    derive_on_plan(entry, routine, sim, clock, settings, plan_index)
}

/// As [`derive`], on a plan already chosen, as a live NPC keeps one between rechecks.
pub fn derive_on_plan(
    entry: &RoutineEntry,
    routine: &Routine,
    sim: &SimTable,
    clock: &Clock,
    settings: &ClockSettings,
    plan_index: usize,
) -> Option<Derived> {
    let plan = routine.plans.get(plan_index)?;
    let minutes = u32::try_from(clock.minutes_of_day()).unwrap_or(0);
    let period_index = plan.period_at(minutes);
    let period = plan.periods.get(period_index)?;
    let to = entry.roles.get(&period.role)?;
    let rest = |position: Vec3| Derived {
        position,
        heading: Vec3::ZERO,
        facing: to.facing,
        at_rest: true,
        plan: plan_index,
        period: period_index,
        marker_area: to.area.clone(),
    };
    let n = plan.periods.len();
    if n < 2 {
        return Some(rest(to.position));
    }
    let prev = &plan.periods[(period_index + n - 1) % n];
    let from = entry.roles.get(&prev.role)?;
    let Some(route) = sim.routes.get(&(from.id, to.id)) else {
        return Some(rest(to.position));
    };
    let start = u64::from(period.at) * MS_PER_MINUTE;
    let elapsed = (clock.ms + settings.day_ms() - start) % settings.day_ms();
    let walked = elapsed as f64 / 1000.0 / f64::from(settings.rate) * f64::from(routine.pace);
    let walked = walked as f32;
    if walked >= route.length() {
        return Some(rest(to.position));
    }
    let heading = route.heading_at(walked);
    Some(Derived {
        position: route.point_at(walked),
        heading,
        facing: crate::npc::facing(heading).unwrap_or(Quat::IDENTITY),
        at_rest: false,
        plan: plan_index,
        period: period_index,
        marker_area: to.area.clone(),
    })
}

#[cfg(test)]
pub(crate) mod tests;
