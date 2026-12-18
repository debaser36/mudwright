use std::collections::BTreeMap;
use std::sync::Arc;

use mudwright_core::math::Vec3;
use mudwright_physics::{CollisionAsset, NavAgent, Pose, Shape};

use super::*;
use crate::bounds::Aabb;
use crate::ids::placed_id;
use crate::sim::Route;
use crate::stream::AreaStage;
use crate::testkit::Fixture;

const SOUTH: Vec3 = Vec3::new(5.0, 0.0, 5.0);
const NORTH: Vec3 = Vec3::new(45.0, 0.0, 50.0);
const LOOKOUT: Vec3 = Vec3::new(5.0, 3.0, 50.0);
/// Where the jump link down from the ledge starts and ends.
const JUMP: [Vec3; 2] = [Vec3::new(11.8, 3.0, 50.0), Vec3::new(13.5, 0.0, 50.0)];

/// The town's scenery: each block's area, asset name, and the box it fills.
const BLOCKS: [(&str, &str, [f32; 3], [f32; 3]); 6] = [
    (
        "lower",
        "ground_south",
        [-5.0, -1.0, -5.0],
        [56.2, 0.0, 26.0],
    ),
    ("lower", "house_west", [-5.0, 0.0, 12.0], [10.0, 3.0, 12.2]),
    ("lower", "house_east", [10.9, 0.0, 12.0], [56.2, 3.0, 12.2]),
    (
        "upper",
        "ground_north",
        [-5.0, -1.0, 32.0],
        [56.2, 0.0, 56.2],
    ),
    ("upper", "bridge", [40.0, -1.0, 25.0], [41.0, 0.0, 33.0]),
    ("upper", "ledge", [-5.0, 0.0, 44.0], [12.0, 3.0, 56.2]),
];

/// The barrier's collision: a 26.2 × 3 × 0.4 m wall standing on its position.
const BARRIER_HALF: Vec3 = Vec3::new(13.1, 1.5, 0.2);

fn center(min: [f32; 3], max: [f32; 3]) -> Vec3 {
    (Vec3::from_array(min) + Vec3::from_array(max)) * 0.5
}

/// The test town, in three areas of the vale. The player's `yard` lies 300 m west. In
/// `lower`, ground south of a river gap at z 26–32, a house wall along X at z 12–12.2 whose
/// only way through is a 0.9 m doorway at x 10–10.9 with a door, locked if `locked`, and the
/// marker `south`. In `upper`, ground north of the gap, a bridge 1.0 m wide over it at x
/// 40–41, a static entity's wall at z 40–40.4 from x 30 east, a ledge 3 m high over x below
/// 12 and z above 44, reached only by a jump link down from it, and the markers `north` and
/// `lookout`, on the ledge. A walker's routine goes from `south` to `north` to `lookout`.
fn town(locked: bool) -> String {
    let mut areas: BTreeMap<&str, (Vec<String>, Vec<String>)> = BTreeMap::new();
    for (area, name, min, max) in BLOCKS {
        let c = center(min, max);
        areas.entry(area).or_default().0.push(format!(
            "{{ position = [{}, {}, {}], asset = \"models/{name}\" }}",
            c.x, c.y, c.z
        ));
    }
    let lower = &mut areas.entry("lower").or_default().1;
    lower.push("{ id = \"south\", position = [5, 0, 5] }".to_owned());
    lower.push(format!(
        "{{ id = \"door\", position = [10.45, 0, 12.1], components = {{ door = {{ state = \"closed\", locked = {locked}, opening_center = [0, 1, 0], opening_size = [0.9, 2, 0.2] }} }} }}"
    ));
    lower.push("{ id = \"w\", position = [5, 0, 6], defines = \"walker\", roles = { home = \"south\", work = \"upper#north\", lookout = \"upper#lookout\" } }".to_owned());
    let upper = &mut areas.entry("upper").or_default().1;
    upper.push("{ id = \"north\", position = [45, 0, 50] }".to_owned());
    upper.push("{ id = \"lookout\", position = [5, 3, 50] }".to_owned());
    upper.push("{ id = \"barrier\", position = [43.1, 0, 40.2], defines = \"barrier\", components = { static_body = {} } }".to_owned());
    upper.push("{ id = \"drop\", position = [11.8, 3, 50], components = { nav_link = { end = [1.7, -3, 0], kind = \"jump\", bidirectional = true } } }".to_owned());
    let mut out = String::from(
        r#"[[activity]]
id = "stand"
loop = "idle"

[[item]]
id = "barrier"
name = "Barrier"
mesh = "models/barrier"

[[character]]
id = "walker"
name = "Walker"
body = "bodies/walker"

[[character.plans]]
id = "day"
periods = [
  { at = "06:00", role = "home", activity = "stand" },
  { at = "12:00", role = "work", activity = "stand" },
  { at = "18:00", role = "lookout", activity = "stand" },
]

[[place]]
id = "yard"
region = "vale"
load_distance = 30
scenery = [{ position = [-300, 0, 0], asset = "tex/shared" }]
entities = []

"#,
    );
    for (area, (scenery, entities)) in areas {
        out.push_str(&format!(
            "[[place]]\nid = \"{area}\"\nregion = \"vale\"\nload_distance = 30\nscenery = [{}]\nentities = [{}]\n\n",
            scenery.join(", "),
            entities.join(", ")
        ));
    }
    out
}

/// What the cooker knows of the town's files: each block's collision is its box, and the
/// barrier's its wall.
struct Town(BTreeMap<String, Arc<CollisionAsset>>);

impl Town {
    fn new() -> Self {
        let boxed = |pose: Pose, half: Vec3| {
            Arc::new(CollisionAsset {
                parts: vec![(pose, Shape::Box { half_extents: half })],
                hull: None,
                surface: None,
            })
        };
        let mut files: BTreeMap<String, Arc<CollisionAsset>> = BLOCKS
            .iter()
            .map(|(_, name, min, max)| {
                let half = (Vec3::from_array(*max) - Vec3::from_array(*min)) * 0.5;
                (format!("models/{name}"), boxed(Pose::IDENTITY, half))
            })
            .collect();
        files.insert(
            "models/barrier".to_owned(),
            boxed(Pose::at(Vec3::new(0.0, 1.5, 0.0)), BARRIER_HALF),
        );
        Town(files)
    }
}

impl BoundsSource for Town {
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

/// The town's fixture, with its area tables cooked with the route graph the cooker makes from
/// its place entries; fails on any warning.
fn cooked(locked: bool) -> Fixture {
    let mut f = Fixture::new(&town(locked));
    let (graphs, warnings) = cook_route_graphs(
        f.all.values(),
        f.streaming.definitions(),
        &Town::new(),
        NavAgent::default(),
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let warnings = f.recook(&graphs);
    assert!(warnings.is_empty(), "{warnings:?}");
    f
}

fn ids() -> (u64, u64, u64) {
    (
        placed_id("lower", "south"),
        placed_id("upper", "north"),
        placed_id("upper", "lookout"),
    )
}

/// Points along a route, 5 cm apart.
fn along(route: &Route) -> Vec<Vec3> {
    let n = (route.length() / 0.05).ceil() as usize;
    (0..=n)
        .map(|i| route.point_at(route.length() * i as f32 / n as f32))
        .collect()
}

fn over(p: Vec3, min: [f32; 2], max: [f32; 2]) -> bool {
    p.x > min[0] && p.x < max[0] && p.z > min[1] && p.z < max[1]
}

fn near(route: &Route, q: Vec3) -> bool {
    along(route)
        .iter()
        .any(|p| (*p - q).length() < 0.5 && (p.y - q.y).abs() < 0.5)
}

// req: ENG-PHYS-030
#[test]
fn with_only_the_players_area_loaded_routes_between_unloaded_markers_read_no_file() {
    let mut f = cooked(true);
    f.update(-300.0);
    f.settle();
    assert_eq!(f.stage("yard"), Some(AreaStage::Loaded));
    assert_eq!((f.stage("lower"), f.stage("upper")), (None, None));
    let read = f.bytes_read();
    let (south, north, lookout) = ids();
    let table = f.streaming.table();
    // The cooked route between the markers, and the graph it came from, are both there.
    let route = &table.sim.routes[&(south, north)];
    assert!(route.length() > 50.0, "{route:?}");
    let graph = table.route_graph.as_ref().expect("the vale's route graph");
    assert_eq!(**route, Route::new(graph.route(SOUTH, NORTH).unwrap()));
    assert!(graph.route(NORTH, LOOKOUT).is_some());
    assert!(table.sim.routes.contains_key(&(lookout, south)));
    assert_eq!(f.bytes_read(), read);
    assert_eq!(f.pool.pending(), 0);
}

// req: ENG-PHYS-048
#[test]
fn routes_cooked_from_place_entries_pass_the_doorway_and_bridge_go_around_the_wall_and_use_the_link()
 {
    let f = cooked(false);
    let (south, north, lookout) = ids();
    let routes = &f.tables["vale"].sim.routes;
    let there = &routes[&(south, north)];
    let points = along(there);
    assert!(
        points.iter().any(|&p| over(p, [10.0, 12.0], [10.9, 12.2])),
        "through the doorway: {there:?}"
    );
    for &p in &points {
        if p.z > 26.5 && p.z < 31.5 {
            assert!(
                p.x >= 40.0 && p.x <= 41.0,
                "off the bridge at {p}: {there:?}"
            );
        }
        assert!(
            !over(p, [30.0, 40.0], [56.2, 40.4]),
            "in the static entity's wall at {p}: {there:?}"
        );
    }
    // The lookout on the ledge is reached over the link and left over it, and the cooker
    // gave no warning for it.
    let up = &routes[&(north, lookout)];
    assert!(near(up, JUMP[0]) && near(up, JUMP[1]), "{up:?}");
    let down = &routes[&(lookout, south)];
    assert!(near(down, JUMP[0]) && near(down, JUMP[1]), "{down:?}");
}

// req: ENG-PHYS-031
#[test]
fn a_route_cooked_through_a_locked_door_is_the_route_through_it_unlocked() {
    let (south, north, _) = ids();
    let route = |locked| cooked(locked).tables["vale"].sim.routes[&(south, north)].clone();
    let locked = route(true);
    assert!(
        along(&locked)
            .iter()
            .any(|&p| over(p, [10.0, 12.0], [10.9, 12.2])),
        "{locked:?}"
    );
    assert_eq!(locked, route(false));
}

#[test]
fn a_region_with_nothing_to_walk_on_has_no_graph() {
    let f = Fixture::new(&town(false));
    // The yard's one scenery item has no collision.
    let yard = f.all.values().filter(|c| c.entry.id == "yard");
    let (graphs, warnings) = cook_route_graphs(
        yard,
        f.streaming.definitions(),
        &Town::new(),
        NavAgent::default(),
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(graphs.0.is_empty(), "{graphs:?}");
}

/// Where the lakeside's markers stand, on the two shores.
const WEST: Vec3 = Vec3::new(3.0, 0.0, 5.0);
const EAST: Vec3 = Vec3::new(23.0, 0.0, 5.0);

/// The bridge's ramps: each rises 1.6 m over 4 m.
fn ramp_turn() -> f32 {
    (1.6f32 / 4.0).atan()
}

/// The physics crate's test lake, as place entries: in `shore`, ground from -5 to 31 m on X
/// and Z with its top at 0, a lake across it at x 10–16, a bridge over the lake at z 18–20
/// whose deck lies 1.6 m up, with ramps down to both shores, and the markers `west` and
/// `east`, which a ferryman's routine walks between. `water` is the lake's water component;
/// without it, there is no lake.
fn lakeside(water: Option<&str>) -> String {
    let mut scenery = vec![
        "{ position = [13, -0.5, 13], asset = \"models/valley\" }".to_owned(),
        "{ position = [13, 1.5, 19], asset = \"models/deck\" }".to_owned(),
    ];
    for (x, turn) in [(6.0f32, ramp_turn()), (20.0, -ramp_turn())] {
        let up = Vec3::new(-turn.sin(), turn.cos(), 0.0);
        let c = Vec3::new(x, 0.8, 19.0) - up * 0.1;
        scenery.push(format!(
            "{{ position = [{}, {}, {}], rotation = [0, 0, {}], asset = \"models/ramp\" }}",
            c.x,
            c.y,
            c.z,
            turn.to_degrees()
        ));
    }
    let mut entities = vec![
        format!("{{ id = \"west\", position = [{}, 0, {}] }}", WEST.x, WEST.z),
        format!("{{ id = \"east\", position = [{}, 0, {}] }}", EAST.x, EAST.z),
        "{ id = \"f\", position = [3, 0, 6], defines = \"ferryman\", roles = { home = \"west\", work = \"east\" } }".to_owned(),
    ];
    if let Some(water) = water {
        entities.push(format!(
            "{{ id = \"lake\", position = [13, 0.525, 13], components = {{ water = {{ {water} }} }} }}"
        ));
    }
    format!(
        r#"[[activity]]
id = "stand"
loop = "idle"

[[character]]
id = "ferryman"
name = "Ferryman"
body = "bodies/ferryman"

[[character.plans]]
id = "day"
periods = [
  {{ at = "06:00", role = "home", activity = "stand" }},
  {{ at = "12:00", role = "work", activity = "stand" }},
]

[[place]]
id = "shore"
region = "vale"
load_distance = 30
scenery = [{}]
entities = [{}]
"#,
        scenery.join(", "),
        entities.join(", ")
    )
}

/// What the cooker knows of the lakeside's files: the ground, deck, and ramps are boxes, and
/// the basin, a lake's shape as a collision asset, is a box primitive of the lake's size.
struct Lakeside;

impl BoundsSource for Lakeside {
    fn asset(&self, _: &str) -> Option<Aabb> {
        None
    }
    fn entry(&self, _: &str) -> Option<Aabb> {
        None
    }
    fn collision(&self, path: &str) -> Option<Arc<CollisionAsset>> {
        let length = (4.0f32 * 4.0 + 1.6 * 1.6).sqrt();
        let half = match path {
            "models/valley" => Vec3::new(18.0, 0.5, 18.0),
            "models/deck" => Vec3::new(5.0, 0.1, 1.0),
            "models/ramp" => Vec3::new(length * 0.5, 0.1, 1.0),
            "models/basin" => Vec3::new(3.0, 1.025, 18.0),
            _ => return None,
        };
        Some(Arc::new(CollisionAsset {
            parts: vec![(Pose::IDENTITY, Shape::Box { half_extents: half })],
            hull: None,
            surface: None,
        }))
    }
}

/// The route the ferryman walks from `west` to `east`, cooked from the lakeside's place
/// entries with this lake.
fn ferry_route(water: Option<&str>) -> Arc<Route> {
    let mut f = Fixture::new(&lakeside(water));
    let (graphs, warnings) = cook_route_graphs(
        f.all.values(),
        f.streaming.definitions(),
        &Lakeside,
        NavAgent::default(),
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let warnings = f.recook(&graphs);
    assert!(warnings.is_empty(), "{warnings:?}");
    let ids = (placed_id("shore", "west"), placed_id("shore", "east"));
    f.tables["vale"].sim.routes[&ids].clone()
}

// req: ENG-PHYS-031
#[test]
fn a_route_cooked_between_the_shores_of_a_lake_in_a_place_entry_crosses_the_bridge() {
    // The lake 1.5 m deep, as a box and as a collision asset.
    for water in [
        "shape = \"box\", size = [6, 2.05, 36], surface = 1.5",
        "shape = \"asset\", asset = \"models/basin\", surface = 1.5",
    ] {
        let route = ferry_route(Some(water));
        let points = along(&route);
        assert!(
            points.iter().any(|&p| over(p, [10.0, 18.0], [16.0, 20.0])),
            "{water}: not over the bridge: {route:?}"
        );
        for p in points {
            if p.x > 10.0 && p.x < 16.0 {
                assert!(
                    p.z > 18.0 && p.z < 20.0,
                    "{water}: in the water at {p}: {route:?}"
                );
            }
        }
    }
    // Without the lake, the way is straight across.
    let straight = ferry_route(None);
    assert!(
        (straight.length() - WEST.distance(EAST)).abs() < 0.5,
        "{straight:?}"
    );
}

/// A character entry with the `movement` table `movement`, and no routine.
fn character(id: &str, movement: &str) -> String {
    format!(
        "[[character]]\nid = \"{id}\"\nname = \"{id}\"\nbody = \"bodies/{id}\"\nmovement = {{ {movement} }}\n\n"
    )
}

// req: ENG-PHYS-052
#[test]
fn the_cooker_warns_about_each_character_whose_capsule_doesnt_fit_the_agent() {
    let content = [
        character("ogre", "radius = 0.5"),
        character("giant", "height = 2.5"),
        character("waddler", "step_height = 0.2"),
        character("imp", "radius = 0.2"),
        // A faster or higher-jumping character fits wherever the agent does.
        character("hare", "running_speed = 9, jump_height = 2"),
    ]
    .concat();
    let f = Fixture::new(&content);
    let (_, warnings) = cook_route_graphs(
        f.all.values(),
        f.streaming.definitions(),
        &crate::place::NoBounds,
        NavAgent::default(),
    );
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    for (id, key) in [
        ("ogre", "radius"),
        ("giant", "height"),
        ("waddler", "step_height"),
    ] {
        assert!(
            warnings
                .iter()
                .any(|w| w.contains(&format!("`{id}`")) && w.contains(&format!("`{key}`"))),
            "{id}: {warnings:?}"
        );
    }
    // The agent of a game whose default capsule is wider takes the ogre.
    let wide = NavAgent {
        radius: 0.5,
        ..NavAgent::default()
    };
    let (_, warnings) = cook_route_graphs(
        f.all.values(),
        f.streaming.definitions(),
        &crate::place::NoBounds,
        wide,
    );
    assert!(
        warnings.iter().all(|w| !w.contains("`ogre`")),
        "{warnings:?}"
    );
}

#[test]
fn a_movement_table_holds_positive_settings_and_a_slope_below_90_degrees() {
    let world = {
        let mut w = mudwright_ecs::World::new();
        crate::stream::register_components(&mut w);
        w
    };
    let logic = mudwright_content::LogicRegistry::new();
    for (movement, bad) in [
        ("radius = 0", "radius"),
        ("walking_speed = -1.4", "walking_speed"),
        ("max_slope = 90", "max_slope"),
        ("radius = 0.3, wings = 2", "wings"),
    ] {
        let (v, _) = crate::testkit::validate_content(&world, &character("bat", movement), &logic);
        assert_eq!(v.errors.len(), 1, "{movement}: {:?}", v.errors);
        let message = &v.errors[0].message;
        assert!(message.contains(bad), "{movement}: {message}");
    }
    let (v, defs) = crate::testkit::validate_content(
        &world,
        &character("bat", "radius = 0.2, max_slope = 60"),
        &logic,
    );
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    let s = defs
        .movement("bat")
        .unwrap()
        .apply(mudwright_physics::CharacterSettings::default());
    assert_eq!(s.radius, 0.2);
    assert!((s.max_slope - 60f32.to_radians()).abs() < 1.0e-6);
    assert_eq!(s.height, 1.8);
}

mod mods;
