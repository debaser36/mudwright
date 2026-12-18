//! The route graph's cook (ENG-PHYS, Route graph): each region's static collision, water
//! bodies, doorways, and navigation links, gathered from every one of its place entries with
//! conditions ignored, go into a physics world as the world layer would spawn them, which then
//! cooks the region's route graph with the run-time generator. Routes and the area table take
//! it from there ([`crate::RouteGraphs`]).

use std::collections::BTreeMap;
use std::sync::Arc;

use mudwright_assets::AssetId;
use mudwright_content::{Checked, Value as Content, ValueKind};
use mudwright_core::serial::{Serial, Value};
use mudwright_ecs::Transform;
use mudwright_physics::{
    BodyDesc, BodyKind, COLLISION_SUB_ASSET, DEFAULT_MASS, Layer, Layers, NavAgent, Owner,
    PhysicsWorld, Pose, RouteTileCache, WaterDesc,
};

use crate::define::{CHARACTER_KIND, Definitions};
use crate::door::{DOOR_COMPONENT, Door, DoorClosedPose};
use crate::nav_link::{NAV_LINK_COMPONENT, NavLink};
use crate::place::{BoundsSource, PLACE_KIND};
use crate::sim::RouteGraphs;
use crate::stream::Placed;
use crate::water::{WATER_COMPONENT, Water};

/// The component that makes an entity a static body.
const STATIC_BODY: &str = "static_body";

/// The tick length of the cook's physics worlds, which never step.
const TICK: f32 = 1.0 / 60.0;

/// Cooks the route graph of every region that place entries fill, for `agent`, from what
/// they place: scenery and static entities by the collision asset of their files, as
/// `source` gives it, water bodies at the surface their entries give, doors' doorways, and
/// navigation links of every kind. Every area counts, conditional ones included, so walls of
/// all variants do; doors' state and locks don't. A region with nothing to walk on has no
/// graph. Also returns the cooker's warnings: regions whose graph can't be cooked, and
/// character entries whose capsule doesn't fit `agent` (ENG-PHYS-052).
pub fn cook_route_graphs<'a>(
    entries: impl IntoIterator<Item = &'a Checked>,
    definitions: &Definitions,
    source: &dyn BoundsSource,
    agent: NavAgent,
) -> (RouteGraphs, Vec<String>) {
    let mut cache = RouteTileCache::new();
    cook_route_graphs_cached(entries, definitions, source, agent, &mut cache)
}

/// As [`cook_route_graphs`], through the cook cache of route graph tiles: only tiles whose
/// inputs `cache` doesn't hold are built, so cooking content again with a mod rebuilds only the
/// tiles under the areas the mod adds or changes (ENG-PHYS-051). The routes and area tables
/// are then built again from the graphs. Afterwards the cache holds only the tiles of these
/// graphs.
pub fn cook_route_graphs_cached<'a>(
    entries: impl IntoIterator<Item = &'a Checked>,
    definitions: &Definitions,
    source: &dyn BoundsSource,
    agent: NavAgent,
    cache: &mut RouteTileCache,
) -> (RouteGraphs, Vec<String>) {
    let mut regions: BTreeMap<String, PhysicsWorld> = BTreeMap::new();
    let entries: Vec<&Checked> = entries.into_iter().collect();
    let mut warnings: Vec<String> = entries
        .iter()
        .filter(|c| c.entry.kind == CHARACTER_KIND)
        .filter_map(|c| crate::physics::fit_warning(&c.entry, &agent))
        .collect();
    for place in entries.into_iter().filter(|c| c.entry.kind == PLACE_KIND) {
        let region = place
            .entry
            .fields
            .get("region")
            .and_then(Content::as_str)
            .unwrap_or("");
        let world = regions
            .entry(region.to_owned())
            .or_insert_with(|| PhysicsWorld::new(Layers::new(), TICK));
        gather(world, place, definitions, source);
    }
    let mut graphs = BTreeMap::new();
    for (region, world) in regions {
        let Some((min, max)) = world.nav_extent() else {
            continue;
        };
        match world.cook_route_graph_cached(agent, min, max, cache) {
            Ok(graph) => {
                graphs.insert(region, Arc::new(graph));
            }
            Err(e) => warnings.push(format!(
                "the route graph of the region `{region}` can't be cooked, so its routes are straight lines: {e}"
            )),
        }
    }
    cache.prune();
    (RouteGraphs(graphs), warnings)
}

/// Adds a place entry's scenery colliders, static entities, water bodies, doorways, and
/// navigation links to its region's world.
fn gather(
    world: &mut PhysicsWorld,
    place: &Checked,
    defs: &Definitions,
    source: &dyn BoundsSource,
) {
    let area: Arc<str> = Arc::from(place.entry.id.as_str());
    if let Some(ValueKind::Array(items)) = place.entry.fields.get("scenery").map(|v| &v.kind) {
        for (i, item) in items.iter().enumerate() {
            let (Some(path), Ok(t)) = (
                item.get("asset").and_then(Content::as_str),
                crate::place::transform(item),
            ) else {
                continue;
            };
            let file = path.split_once('#').map_or(path, |(file, _)| file);
            let owner = Owner::Scenery {
                area: Arc::clone(&area),
                item: u32::try_from(i).unwrap_or(u32::MAX),
                asset: AssetId::of(&format!("{file}#{COLLISION_SUB_ASSET}")),
            };
            add_static(world, source, path, &t, owner);
        }
    }
    for p in crate::stream::placed_entities(place, defs) {
        let components = components_of(&p, defs);
        let component = |name: &str| components.iter().find(|(n, _)| n == name).map(|(_, v)| v);
        let t = p.transform;
        if component(STATIC_BODY).is_some()
            && let Some(mesh) = p
                .defines
                .as_deref()
                .and_then(|d| defs.named(d))
                .and_then(|d| defs.mesh_of(&d.entry))
        {
            add_static(world, source, mesh, &t, Owner::Entity(p.id));
        }
        if let Some(door) = component(DOOR_COMPONENT).and_then(Door::from_value) {
            // Where a door first appears is its closed pose.
            let closed = DoorClosedPose {
                position: t.translation,
                rotation: t.rotation,
            };
            world.set_nav_door(p.id, Some(closed.nav_doorway(&door, t.scale)));
        }
        if let Some(link) = component(NAV_LINK_COMPONENT).and_then(NavLink::from_value) {
            world.set_nav_link(p.id, Some(link.placed(&t)));
        }
        if let Some(water) = component(WATER_COMPONENT).and_then(Water::from_value) {
            add_water(world, source, &water, &t, p.id);
        }
    }
}

/// A water body at `t` with the surface its entry gives, which the navmesh leaves out where
/// it is deep (ENG-PHYS, Deep water). A shape that makes no body is left out, as at run time.
fn add_water(
    world: &mut PhysicsWorld,
    source: &dyn BoundsSource,
    water: &Water,
    t: &Transform,
    id: u64,
) {
    let collision = source.collision(&water.asset);
    let Some(parts) = water.parts(collision.as_deref()) else {
        return;
    };
    let desc = WaterDesc {
        pose: Pose {
            position: t.translation,
            rotation: t.rotation,
        },
        parts,
        scale: t.scale,
        surface: water.surface,
        owner: Owner::Entity(id),
    };
    let _ = world.add_water(desc);
}

/// A placed entity's components as content gives them: its definition's, with its inline
/// ones replacing those of the same name.
fn components_of(p: &Placed, defs: &Definitions) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = p
        .defines
        .as_deref()
        .and_then(|d| defs.named(d))
        .map(|d| d.components.clone())
        .unwrap_or_default();
    for (name, value) in &p.components {
        out.retain(|(n, _)| n != name);
        out.push((name.clone(), value.clone()));
    }
    out
}

/// A static collider from the collision asset of the file of the asset at `path`, if it has
/// one, placed at `t`. Shapes that make no body are left out, as at run time.
fn add_static(
    world: &mut PhysicsWorld,
    source: &dyn BoundsSource,
    path: &str,
    t: &Transform,
    owner: Owner,
) {
    let Some(collision) = source.collision(path) else {
        return;
    };
    let desc = BodyDesc {
        kind: BodyKind::Static,
        pose: Pose {
            position: t.translation,
            rotation: t.rotation,
        },
        parts: collision.parts_for(BodyKind::Static),
        scale: t.scale,
        layer: Layer::WORLD,
        owner,
        mass: DEFAULT_MASS,
    };
    // Run time warns about these as the area spawns; the graph just lacks them.
    let _ = world.add_body(desc);
}

#[cfg(test)]
mod tests;
