use std::sync::Arc;

use mudwright_content::{KindRegistry, LogicRegistry, validate};

use super::*;
use crate::place::{NoBounds, register_world_kinds};

fn tables(places: &str) -> BTreeMap<String, AreaTable> {
    let mut kinds = KindRegistry::with_engine_kinds();
    register_world_kinds(&mut kinds, Arc::new(NoBounds));
    let files = vec![
        (
            "r.toml".to_owned(),
            "[[region]]\nid = \"vale\"\n".to_owned(),
        ),
        ("p.toml".to_owned(), places.to_owned()),
    ];
    let v = validate(&files, &kinds, &LogicRegistry::new());
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    area_tables(v.entries.values(), &NoBounds)
}

fn place(id: &str, extra: &str, items: &str) -> String {
    format!("[[place]]\nid = \"{id}\"\nregion = \"vale\"\n{extra}scenery = [{items}]\n\n")
}

fn size(path: &str) -> u64 {
    match path {
        "town/houses.glb" => 300,
        "town/ground.png" => 100,
        "dungeon/halls.glb" => 200,
        "far/tower.glb" => 50,
        _ => 0,
    }
}

// req: ENG-WORLD-012
#[test]
fn the_report_lists_sizes_and_the_worst_case_set() {
    let content = [
        place(
            "town",
            "",
            "{ position = [0, 0, 0], asset = \"town/houses.glb\" }, { position = [40, 0, 0], asset = \"town/ground.png\" }",
        ),
        // A dungeon 60 m below the town, loading at 40 m.
        place(
            "dungeon",
            "load_distance = 40\n",
            "{ position = [10, -60, 0], asset = \"dungeon/halls.glb\" }, { position = [30, -60, 0], asset = \"town/ground.png\" }",
        ),
        place("tower", "", "{ position = [2000, 0, 0], asset = \"far/tower.glb\" }"),
    ]
    .concat();
    let t = &tables(&content)["vale"];
    let report = region_report(t, &BTreeMap::new(), &size, 10_000);
    assert_eq!(
        report.sizes,
        [
            ("dungeon".to_owned(), 300),
            ("tower".to_owned(), 50),
            ("town".to_owned(), 400)
        ]
    );
    // Town and dungeon together, the shared texture counted once.
    assert_eq!(report.worst_total, 600);
    assert_eq!(report.worst_set, ["dungeon", "town"]);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    // A position inside the dungeon has it in its set.
    assert!(loaded_set_at(t, Vec3::new(20.0, -60.0, 0.0)).contains(&"dungeon".to_owned()));
    let shown = report.to_string();
    assert!(
        shown.contains("area `town`: 400 bytes") && shown.contains("600 bytes in dungeon, town"),
        "{shown}"
    );
    // Over the budget: a warning naming the position.
    let report = region_report(t, &BTreeMap::new(), &size, 500);
    assert_eq!(report.warnings.len(), 1);
    assert!(
        report.warnings[0].contains("at (") && report.warnings[0].contains("600 bytes"),
        "{}",
        report.warnings[0]
    );
}

// req: ENG-WORLD-017
#[test]
fn a_load_distance_shorter_than_the_lead_warns_and_is_required_at_the_bounds() {
    let content = place(
        "closet",
        "load_distance = 20\n",
        "{ position = [0, 0, 0] }, { position = [4, 3, 2] }",
    );
    let t = &tables(&content)["vale"];
    let report = region_report(t, &BTreeMap::new(), &size, u64::MAX);
    assert_eq!(report.warnings.len(), 1);
    assert!(
        report.warnings[0].contains("`closet`"),
        "{}",
        report.warnings[0]
    );
    let closet = &t.areas["closet"];
    assert_eq!(
        closet.relation(Vec3::new(4.0, 0.0, 0.0), true),
        Relation::Required,
        "inside"
    );
    assert_eq!(
        closet.relation(Vec3::new(-0.01, 0.0, 0.0), true),
        Relation::Wanted,
        "just outside"
    );
    assert_eq!(
        closet.relation(Vec3::new(-21.0, 0.0, 0.0), true),
        Relation::Unwanted
    );
}

#[test]
fn relations_follow_load_distance_lead_and_activity() {
    let content = [
        place("hill", "", "{ position = [0, 0, 0] }"),
        place(
            "sky",
            "always_loaded = true\n",
            "{ position = [0, 500, 0] }",
        ),
    ]
    .concat();
    let t = &tables(&content)["vale"];
    let hill = &t.areas["hill"];
    let at = |x: f32| Vec3::new(x, 0.0, 0.0);
    assert_eq!(hill.relation(at(264.0), true), Relation::Required);
    assert_eq!(hill.relation(at(265.0), true), Relation::Wanted);
    assert_eq!(hill.relation(at(300.0), true), Relation::Wanted);
    assert_eq!(hill.relation(at(301.0), true), Relation::Unwanted);
    assert_eq!(
        hill.relation(at(0.0), false),
        Relation::Unwanted,
        "inactive"
    );
    assert!(!hill.past_margin(at(320.0)) && hill.past_margin(at(321.0)));
    let sky = &t.areas["sky"];
    assert_eq!(sky.relation(at(3999.0), true), Relation::Required);
    assert!(!sky.past_margin(at(3999.0)));
}

// req: ENG-WORLD-012
#[test]
fn the_worst_case_includes_a_running_prefetch() {
    let mut kinds = KindRegistry::with_engine_kinds();
    register_world_kinds(&mut kinds, Arc::new(NoBounds));
    let files = vec![
        ("r.toml".to_owned(), "[[region]]\nid = \"vale\"\n\n[[region]]\nid = \"cave\"\n".to_owned()),
        (
            "p.toml".to_owned(),
            "[[place]]\nid = \"town\"\nregion = \"vale\"\nscenery = [{ position = [0, 0, 0], asset = \"town/houses.glb\" }]\nentities = [{ id = \"gate\", position = [20, 0, 0], transition = { region = \"cave\", target = \"hall#entry\" } }]\n\n[[place]]\nid = \"hall\"\nregion = \"cave\"\nscenery = [{ position = [0, 0, 0], asset = \"dungeon/halls.glb\" }]\nentities = [{ id = \"entry\", position = [0, 0, 0] }]\n".to_owned(),
        ),
    ];
    let v = validate(&files, &kinds, &LogicRegistry::new());
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    let tables = area_tables(v.entries.values(), &NoBounds);
    let report = region_report(&tables["vale"], &tables, &size, u64::MAX);
    assert_eq!(
        report.worst_total,
        300 + 200,
        "the town and the prefetched hall"
    );
}
