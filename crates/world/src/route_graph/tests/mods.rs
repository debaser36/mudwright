//! The mod cooker's rebuild of route graph tiles (ENG-PHYS-051): a mod's wall across a cooked
//! route, cooked through the cook cache of route graph tiles.

use std::collections::BTreeMap;
use std::sync::Arc;

use mudwright_content::{Checked, Layer, LogicRegistry, validate_mods_over};
use mudwright_core::math::Vec3;
use mudwright_physics::{CollisionAsset, NavAgent, Pose, RouteTileCache, Shape, TILE_BORDER};

use super::super::cook_route_graphs_cached;
use crate::BoundsSource;
use crate::NoBounds;
use crate::area::area_tables_sim;
use crate::bounds::Aabb;
use crate::define::EntityKinds;
use crate::ids::placed_id;
use crate::sim::{Route, SimCook};
use crate::testkit::{Fixture, content_kinds};

/// The plain's ground: x 0–204, z 0–51, its top at height 0, eight tiles by two.
const GROUND_HALF: Vec3 = Vec3::new(102.0, 0.5, 25.5);
/// The mod's wall: x 165–165.4, z 10–51, 3 m high, so the only way past it is south of it.
const WALL: ([f32; 2], [f32; 2]) = ([165.0, 10.0], [165.4, 51.0]);

/// A walker between the markers `a` and `b` of the plain, both standing at z 25.5.
fn walker(name: &str, a: &str, b: &str) -> String {
    format!(
        "{{ id = \"{name}\", position = [0, 0, 0], defines = \"walker\", roles = {{ a = \"{a}\", b = \"{b}\" }} }}"
    )
}

/// The game's content: the plain, with a western walker between x 10 and 40 and an eastern
/// one between x 140 and 190, whose straight way crosses x 165.
fn plain() -> String {
    let mut entities: Vec<String> = [("wa", 10), ("wb", 40), ("ea", 140), ("eb", 190)]
        .iter()
        .map(|(id, x)| format!("{{ id = \"{id}\", position = [{x}, 0, 25.5] }}"))
        .collect();
    entities.push(walker("west", "wa", "wb"));
    entities.push(walker("east", "ea", "eb"));
    format!(
        r#"[[activity]]
id = "stand"
loop = "idle"

[[character]]
id = "walker"
name = "Walker"
body = "bodies/walker"

[[character.plans]]
id = "day"
periods = [
  {{ at = "06:00", role = "a", activity = "stand" }},
  {{ at = "18:00", role = "b", activity = "stand" }},
]

[[place]]
id = "plain"
region = "vale"
load_distance = 30
scenery = [{{ position = [{}, {}, {}], asset = "models/ground" }}]
entities = [{}]
"#,
        GROUND_HALF.x,
        -GROUND_HALF.y,
        GROUND_HALF.z,
        entities.join(", ")
    )
}

/// The mod: an area of its own whose scenery is the wall.
fn walls_mod() -> Layer {
    let ([x0, z0], [x1, z1]) = WALL;
    let text = format!(
        "[[place]]\nid = \"barricade\"\nregion = \"vale\"\nload_distance = 30\n\
         scenery = [{{ position = [{}, 0, {}], asset = \"models/wall\" }}]\nentities = []\n",
        (x0 + x1) / 2.0,
        (z0 + z1) / 2.0
    );
    Layer {
        mod_id: Some("walls".to_owned()),
        files: vec![("walls/barricade.toml".to_owned(), text)],
    }
}

/// What the cooker knows of the files: the ground's box and the wall's.
struct Files(BTreeMap<&'static str, Arc<CollisionAsset>>);

impl Files {
    fn new() -> Self {
        let boxed = |pose: Pose, half: Vec3| {
            Arc::new(CollisionAsset {
                parts: vec![(pose, Shape::Box { half_extents: half })],
                hull: None,
                surface: None,
            })
        };
        let ([x0, z0], [x1, z1]) = WALL;
        let wall = Vec3::new((x1 - x0) / 2.0, 1.5, (z1 - z0) / 2.0);
        Files(BTreeMap::from([
            ("models/ground", boxed(Pose::IDENTITY, GROUND_HALF)),
            (
                "models/wall",
                boxed(Pose::at(Vec3::new(0.0, 1.5, 0.0)), wall),
            ),
        ]))
    }
}

impl BoundsSource for Files {
    fn asset(&self, _: &str) -> Option<Aabb> {
        None
    }
    fn entry(&self, _: &str) -> Option<Aabb> {
        None
    }
    fn has_collision(&self, path: &str) -> bool {
        self.0.contains_key(path)
    }
    fn collision(&self, path: &str) -> Option<Arc<CollisionAsset>> {
        self.0.get(path).cloned()
    }
}

/// The cooked routes of `entries` by marker pair, each as its exact text, with the route
/// graphs cooked through `cache`.
fn cook(
    entries: &[Checked],
    kinds: &EntityKinds,
    cache: &mut RouteTileCache,
) -> BTreeMap<(u64, u64), Arc<Route>> {
    let definitions = kinds.definitions(entries);
    let (graphs, warnings) = cook_route_graphs_cached(
        entries,
        &definitions,
        &Files::new(),
        NavAgent::default(),
        cache,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let cook = SimCook {
        clock: crate::clock::ClockSettings::default(),
        routes: &graphs,
    };
    let (tables, warnings) = area_tables_sim(entries, &NoBounds, &cook);
    assert!(warnings.is_empty(), "{warnings:?}");
    tables["vale"].sim.routes.clone()
}

fn pair(a: &str, b: &str) -> (u64, u64) {
    (placed_id("plain", a), placed_id("plain", b))
}

/// The tiles under `WALL`, by what a tile build sees: the tile and its border. The plain's
/// tiles are x 0–7 and z 0–1.
fn tiles_under_wall() -> usize {
    let ([x0, z0], [x1, z1]) = WALL;
    let side = mudwright_physics::TILE_SIZE;
    let span = |lo: f32, hi: f32, last: i32| {
        (0..=last)
            .filter(|&i| {
                let (t0, t1) = (i as f32 * side, (i + 1) as f32 * side);
                lo - TILE_BORDER < t1 && hi + TILE_BORDER > t0
            })
            .count()
    };
    span(x0, x1, 7) * span(z0, z1, 1)
}

// req: ENG-PHYS-051
#[test]
fn a_mods_wall_across_a_cooked_route_is_routed_around_and_only_its_tiles_rebuild() {
    let f = Fixture::new(&plain());
    let (kinds, entity_kinds) = content_kinds(&f.world, Arc::new(NoBounds));
    let shipped: Vec<Checked> = f.all.values().cloned().collect();
    let report = validate_mods_over(&shipped, &[walls_mod()], &kinds, &LogicRegistry::new());
    assert!(
        report.content.errors.is_empty(),
        "{:?}",
        report.content.errors
    );
    assert!(report.mods.iter().all(|m| m.active), "{:?}", report.mods);
    let modded: Vec<Checked> = report.content.entries.into_values().collect();
    assert!(modded.iter().any(|c| c.entry.id == "barricade"));

    let mut cache = RouteTileCache::new();
    let before = cook(&shipped, &entity_kinds, &mut cache);
    assert_eq!(cache.builds(), 16, "every tile of the plain is built once");
    let after = cook(&modded, &entity_kinds, &mut cache);
    assert_eq!(tiles_under_wall(), 2);
    assert_eq!(
        cache.builds() - 16,
        tiles_under_wall(),
        "the mod's cook builds only the tiles under its area"
    );

    // Before the mod, the eastern walk goes straight through where the wall will stand; after
    // it, around the wall's southern end.
    let ([x0, z0], [x1, z1]) = WALL;
    let inside = |p: Vec3| p.x > x0 - 0.05 && p.x < x1 + 0.05 && p.z > z0 && p.z < z1;
    let east = pair("ea", "eb");
    let points = |r: &Route| super::along(r);
    assert!(points(&before[&east]).iter().any(|&p| inside(p)));
    for key in [east, pair("eb", "ea")] {
        let route = &after[&key];
        let walked = points(route);
        assert!(!walked.iter().any(|&p| inside(p)), "{route:?}");
        assert!(
            walked.iter().any(|&p| p.z < z0 && (p.x - x0).abs() < 2.0),
            "around the wall's end: {route:?}"
        );
        // The straight walk is 50 m; the way around the wall's end, about 58 m.
        assert!(route.length() > 55.0, "{route:?}");
    }

    // The routes elsewhere in the region are byte-identical.
    for key in [pair("wa", "wb"), pair("wb", "wa")] {
        assert_eq!(format!("{:?}", before[&key]), format!("{:?}", after[&key]));
    }

    // A cook through the cache gives what a cook without it gives, and the same content cooks
    // no tile again.
    let builds = cache.builds();
    let fresh = cook(&modded, &entity_kinds, &mut RouteTileCache::new());
    assert_eq!(format!("{fresh:?}"), format!("{after:?}"));
    assert_eq!(cook(&modded, &entity_kinds, &mut cache).len(), after.len());
    assert_eq!(cache.builds(), builds);

    // Turning the mod off again rebuilds the tiles it covered, and the routes are the game's.
    let without = cook(&shipped, &entity_kinds, &mut cache);
    assert_eq!(cache.builds() - builds, tiles_under_wall());
    assert_eq!(format!("{without:?}"), format!("{before:?}"));
}
