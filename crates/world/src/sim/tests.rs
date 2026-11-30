use mudwright_content::{Layer, LogicRegistry, validate_stack};
use mudwright_core::math::Vec3;

use super::*;
use crate::area::{area_tables, region_report};
use crate::place::NoBounds;
use crate::testkit::*;

pub(crate) const GUARD: &str = r#"[[activity]]
id = "stand"
loop = "idle"

[[activity]]
id = "sleep"
loop = "sleep"

[[character]]
id = "guard"
name = "Guard"
body = "bodies/guard"

[[character.plans]]
id = "normal"
periods = [
  { at = "06:00", role = "post", activity = "stand" },
  { at = "22:00", role = "bed", activity = "sleep" },
]

"#;

/// A home at x = 0, a workplace at x = 400, a hamlet between them, and a farm off the way.
pub(crate) fn region(guard: &str, roles: &str, more: &str) -> String {
    format!(
        "{guard}{}{}{}{}{more}",
        place(
            "home",
            0.0,
            "load_distance = 50\n",
            &format!(
                "{{ id = \"bed\", position = [0, 0, 0] }}, {{ id = \"g\", position = [0, 0, 1], defines = \"guard\", roles = {roles} }}"
            ),
            "tex/other",
        ),
        place(
            "work",
            400.0,
            "load_distance = 50\n",
            "{ id = \"post\", position = [400, 0, 0] }, { id = \"desk\", position = [400, 0, 5] }",
            "tex/other"
        ),
        place(
            "mid",
            200.0,
            "load_distance = 30\n",
            "{ id = \"well\", position = [200, 0, 0] }",
            "tex/other"
        ),
        place(
            "farm",
            3000.0,
            "load_distance = 50\n",
            "{ id = \"barn\", position = [3000, 0, 0] }",
            "tex/other"
        ),
    )
}

pub(crate) const ROLES: &str = "{ post = \"work#post\", bed = \"bed\" }";

fn clock_at(hours: u64, minutes: u64, seconds: u64) -> Clock {
    Clock {
        day: 1,
        ms: (hours * 3600 + minutes * 60 + seconds) * 1000,
        carry: 0,
    }
}

// req: ENG-SIM-044
#[test]
fn a_visitor_list_holds_who_can_stand_in_the_area_or_passes_within_its_load_distance() {
    let f = Fixture::new(&region(GUARD, ROLES, ""));
    let g = placed_id("home", "g");
    let lists = |f: &Fixture| -> Vec<String> {
        f.tables["vale"]
            .areas
            .values()
            .filter(|a| a.visitors.contains(&g))
            .map(|a| a.id.clone())
            .collect()
    };
    assert_eq!(lists(&f), ["home", "mid", "work"]);
    let entry = &f.tables["vale"].sim.npcs[&g];
    assert_eq!(entry.character, "guard");
    assert_eq!(entry.roles["post"].position, Vec3::new(400.0, 0.0, 0.0));
    // A mod that rebinds a role changes the lists the mod cooker rebuilds.
    let mut kinds = mudwright_content::KindRegistry::with_engine_kinds();
    crate::place::register_world_kinds(&mut kinds, std::sync::Arc::new(NoBounds));
    crate::define::EntityKinds::new(crate::define::ComponentTypes::of(&f.world))
        .register(&mut kinds);
    let layers = [
        Layer {
            mod_id: None,
            files: vec![
                ("r.toml".to_owned(), "[[region]]\nid = \"vale\"\n".to_owned()),
                ("g.toml".to_owned(), region(GUARD, ROLES, "")),
            ],
        },
        Layer {
            mod_id: Some("m".to_owned()),
            files: vec![(
                "m.toml".to_owned(),
                "[[place]]\nid = \"home\"\npatch = true\nentities = [{ id = \"g\", roles = { post = \"farm#barn\" } }]\n".to_owned(),
            )],
        },
    ];
    let report = validate_stack(&layers, &kinds, &LogicRegistry::new());
    assert!(
        report.content.errors.is_empty(),
        "{:?}",
        report.content.errors
    );
    assert!(report.mods[0].active, "{:?}", report.mods);
    let tables = area_tables(report.content.entries.values(), &NoBounds);
    let on: Vec<&str> = tables["vale"]
        .areas
        .values()
        .filter(|a| a.visitors.contains(&g))
        .map(|a| a.id.as_str())
        .collect();
    // The straight route to the farm still passes the hamlet and the workplace.
    assert_eq!(on, ["farm", "home", "mid", "work"]);
}

// req: ENG-SIM-046, ENG-SIM-012
#[test]
fn the_cooker_warns_about_uncovered_stretches_and_walks_that_dont_fit() {
    let cook = SimCook {
        clock: ClockSettings::default(),
        routes: &StraightRoutes,
    };
    let warnings = |text: &str| {
        let f = Fixture::new(text);
        crate::area::area_tables_sim(f.all.values(), &NoBounds, &cook).1
    };
    let open = warnings(&region(GUARD, ROLES, ""));
    let stretches: Vec<&String> = open
        .iter()
        .filter(|w| w.contains("beyond every area"))
        .collect();
    assert!(
        stretches
            .iter()
            .any(|w| w.contains("`home#g`") && w.contains(" m to ")),
        "{open:?}"
    );
    // Place entries along the way remove the warning.
    let covered = region(
        GUARD,
        ROLES,
        &[
            place(
                "sign_a",
                110.0,
                "load_distance = 70\n",
                "{ id = \"a\", position = [110, 0, 0] }",
                "tex/other",
            ),
            place(
                "sign_b",
                290.0,
                "load_distance = 70\n",
                "{ id = \"b\", position = [290, 0, 0] }",
                "tex/other",
            ),
        ]
        .concat(),
    );
    assert!(
        !warnings(&covered)
            .iter()
            .any(|w| w.contains("beyond every area")),
        "{:?}",
        warnings(&covered)
    );
    // A 10-clock-minute period whose walk takes longer.
    let short = GUARD.replace("22:00", "06:10");
    let w = warnings(&region(&short, ROLES, ""));
    assert!(
        w.iter().any(|w| w.contains("`home#g`")
            && w.contains("06:00")
            && w.contains("longer than the period's 10")),
        "{w:?}"
    );
    assert!(!open.iter().any(|w| w.contains("longer than")));
}

// req: ENG-SIM-035
#[test]
fn a_route_is_deterministic_and_a_point_along_it_is_cheap_to_read() {
    let tables = || {
        Fixture::new(&region(GUARD, ROLES, "")).tables["vale"]
            .sim
            .clone()
    };
    let (a, b) = (tables(), tables());
    assert_eq!(a.routes, b.routes);
    let key = (placed_id("home", "bed"), placed_id("work", "post"));
    let (ra, rb) = (&a.routes[&key], &b.routes[&key]);
    for d in [0.0, 1.0, 84.0, 399.9, 400.0, 1000.0] {
        assert_eq!(ra.point_at(d), rb.point_at(d));
    }
    assert_eq!(ra.point_at(84.0), Vec3::new(84.0, 0.0, 0.0));
    // A long route of many points: 10,000 reads.
    let long = Route::new(
        (0..2000)
            .map(|i| Vec3::new(i as f32, 0.0, (i % 7) as f32))
            .collect(),
    );
    let start = std::time::Instant::now();
    let mut sum = Vec3::ZERO;
    for i in 0..10_000 {
        sum += long.point_at(i as f32 * 0.2);
    }
    let each = start.elapsed() / 10_000;
    eprintln!("a route point read takes {each:?}");
    assert!(sum.x > 0.0);
    crate::testkit::within_budget("a point read", each, std::time::Duration::from_micros(5));
}

// req: ENG-SIM-038
#[test]
fn derivation_reads_no_file_and_gives_the_position_the_pace_gives() {
    let f = Fixture::new(&region(GUARD, ROLES, ""));
    let read = f.bytes_read();
    let table = &f.tables["vale"];
    let entry = &table.sim.npcs[&placed_id("home", "g")];
    let routine = f.streaming.definitions().routine("guard").unwrap().clone();
    let settings = ClockSettings::default();
    let at =
        |clock: Clock| derive(entry, &routine, &table.sim, &clock, &settings, &|_| true).unwrap();
    // No place entry is loaded: the markers' positions come from the routine table.
    assert_eq!(f.stage("work"), None);
    let rest = at(clock_at(5, 0, 0));
    assert!(rest.at_rest);
    assert_eq!(rest.position, Vec3::new(0.0, 0.0, 0.0), "in bed");
    assert_eq!(rest.marker_area, "home");
    // 60 s of real time into the walk, at 30 clock seconds per second: 84 m along.
    let walking = at(clock_at(6, 30, 0));
    assert!(!walking.at_rest);
    assert!(
        (walking.position - Vec3::new(84.0, 0.0, 0.0)).length() < 0.01,
        "{walking:?}"
    );
    assert_eq!(walking.heading, Vec3::new(1.0, 0.0, 0.0));
    let arrived = at(clock_at(12, 0, 0));
    assert!(arrived.at_rest);
    assert_eq!(arrived.position, Vec3::new(400.0, 0.0, 0.0));
    assert_eq!(arrived.marker_area, "work");
    assert_eq!(f.bytes_read(), read);
    assert_eq!(f.pool.pending(), 0);
    // One derivation is cheap.
    let start = std::time::Instant::now();
    for s in 0..10_000u64 {
        std::hint::black_box(at(clock_at(6, 0, s % 3600)));
    }
    let each = start.elapsed() / 10_000;
    eprintln!("a derivation takes {each:?}");
    crate::testkit::within_budget("a derivation", each, std::time::Duration::from_micros(20));
}

// req: ENG-SIM-045
#[test]
fn an_areas_assets_include_its_visitors_and_the_report_counts_them() {
    let size = |path: &str| if path == "bodies/guard" { 1000 } else { 10 };
    let report = |text: &str| {
        let f = Fixture::new(text);
        let table = f.tables["vale"].clone();
        let r = region_report(&table, &f.tables, &size, u64::MAX);
        (table, r)
    };
    let (table, with) = report(&region(GUARD, ROLES, ""));
    for area in ["home", "mid", "work"] {
        assert!(
            table.areas[area]
                .assets
                .contains(&"bodies/guard".to_owned()),
            "{area}"
        );
    }
    assert!(
        !table.areas["farm"]
            .assets
            .contains(&"bodies/guard".to_owned())
    );
    // Without the visitor, the work area's reported size is smaller by that body.
    let alone = region(GUARD, ROLES, "").replace(
        "{ id = \"g\", position = [0, 0, 1], defines = \"guard\", roles = { post = \"work#post\", bed = \"bed\" } }",
        "{ id = \"g\", position = [0, 0, 1] }",
    );
    let (_, without) = report(&alone);
    let of = |r: &crate::area::RegionReport, area: &str| {
        r.sizes
            .iter()
            .find(|(a, _)| a == area)
            .map(|(_, s)| *s)
            .unwrap()
    };
    assert_eq!(of(&with, "work") - of(&without, "work"), 1000);
}

/// The route graph of the vale: an island of ground under `home#bed` at x = 0 and one under
/// `work#post` at x = 400, joined, if `joined`, by a causeway 2 m wide that runs north to
/// z = 30, east, and back south.
fn islands(joined: bool) -> RouteGraphs {
    use mudwright_physics::{
        BodyDesc, BodyKind, Layer, Layers, NavAgent, Owner, PhysicsWorld, Pose, Shape,
    };
    let mut w = PhysicsWorld::new(Layers::new(), 1.0 / 60.0);
    let mut ground = |min: Vec3, max: Vec3| {
        w.add_body(BodyDesc::new(
            BodyKind::Static,
            Pose::at((min + max) * 0.5),
            Shape::Box {
                half_extents: (max - min) * 0.5,
            },
            Layer::WORLD,
            Owner::Entity(1),
        ))
        .unwrap();
    };
    ground(Vec3::new(-10.0, -1.0, -10.0), Vec3::new(10.0, 0.0, 10.0));
    ground(Vec3::new(390.0, -1.0, -10.0), Vec3::new(410.0, 0.0, 10.0));
    if joined {
        ground(Vec3::new(-1.0, -1.0, 9.0), Vec3::new(1.0, 0.0, 31.0));
        ground(Vec3::new(-1.0, -1.0, 29.0), Vec3::new(401.0, 0.0, 31.0));
        ground(Vec3::new(399.0, -1.0, 9.0), Vec3::new(401.0, 0.0, 31.0));
    }
    let graph = w
        .cook_route_graph(
            NavAgent::default(),
            Vec3::new(-10.0, 0.0, -10.0),
            Vec3::new(410.0, 0.0, 31.0),
        )
        .unwrap();
    RouteGraphs(BTreeMap::from([("vale".to_owned(), Arc::new(graph))]))
}

// req: ENG-PHYS-049
#[test]
fn the_cooker_warns_once_about_a_routine_s_markers_on_islands_no_route_connects() {
    let f = Fixture::new(&region(GUARD, ROLES, ""));
    let cooked = |routes: &RouteGraphs| {
        let cook = SimCook {
            clock: ClockSettings::default(),
            routes,
        };
        crate::area::area_tables_sim(f.all.values(), &NoBounds, &cook)
    };
    let key = (placed_id("home", "bed"), placed_id("work", "post"));
    let (tables, warnings) = cooked(&islands(false));
    let unrouted: Vec<&String> = warnings.iter().filter(|w| w.contains("no route")).collect();
    assert_eq!(unrouted.len(), 1, "{warnings:?}");
    assert!(
        ["`guard`", "`home#bed`", "`work#post`"]
            .iter()
            .all(|name| unrouted[0].contains(name)),
        "{unrouted:?}"
    );
    // Its NPCs walk a straight line.
    let straight = &tables["vale"].sim.routes[&key];
    assert!((straight.length() - 400.0).abs() < 0.01, "{straight:?}");
    // Joined, the route follows the causeway, with no warning.
    let (tables, warnings) = cooked(&islands(true));
    assert!(
        !warnings.iter().any(|w| w.contains("no route")),
        "{warnings:?}"
    );
    let route = &tables["vale"].sim.routes[&key];
    assert!(route.length() > 450.0, "{route:?}");
    assert!(route.point_at(200.0).z > 28.0, "{route:?}");
}
