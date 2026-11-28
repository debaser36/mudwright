use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, Instant};

use mudwright_assets::{AssetId, CookInput, step2};
use mudwright_core::math::Vec3;
use mudwright_ecs::Entity;
use mudwright_terrain::testkit::{gray16, layer};

use super::*;
use crate::area::AreaTable;
use crate::ids::placed_id;
use crate::regions::Regions;
use crate::stream::{Persistent, Slice};
use crate::testkit::{Fixture, terrain_asset, within_budget};

/// Two regions with terrain: `vale`, walked across from -450 m to 440 m, with a gate at 500 m
/// whose prefetch distance is 50 m, and `cave`, whose hall the gate leads to.
const CONTENT: &str = r#"[[region]]
id = "vale"
terrain = "terrain/vale"

[[region]]
id = "cave"
terrain = "terrain/cave"

[[place]]
id = "west"
region = "vale"
load_distance = 150
entities = [{ id = "post", position = [-400, 0, 0] }]

[[place]]
id = "middle"
region = "vale"
load_distance = 150
entities = [{ id = "post", position = [0, 0, 0] }]

[[place]]
id = "east"
region = "vale"
load_distance = 150
entities = [
  { id = "post", position = [400, 0, 0] },
  { id = "gate", position = [500, 0, 0], transition = { region = "cave", target = "hall#entry", prefetch_distance = 50 } },
]

[[place]]
id = "hall"
region = "cave"
load_distance = 150
entities = [
  { id = "entry", position = [1000, 0, 0] },
  { id = "bat", position = [1010, 0, 0] },
]
"#;

fn fixture(cave_samples: u32) -> Fixture {
    Fixture::with_assets(
        CONTENT,
        vec![
            terrain_asset("terrain/vale", 129),
            terrain_asset("terrain/cave", cave_samples),
        ],
    )
}

fn load_assets(f: &mut Fixture) {
    for _ in 0..10_000 {
        step2(&mut f.pool, &mut f.assets);
        if f.pool.pending() == 0 {
            step2(&mut f.pool, &mut f.assets);
            if f.pool.pending() == 0 {
                return;
            }
        }
        f.pool.wait_for_results(1);
    }
}

/// One frame at `x`: the load-set update, loading, and step 2's streaming work.
fn frame(f: &mut Fixture, r: &mut Regions, x: f32) {
    r.update(
        Vec3::new(x, 0.0, 0.0),
        &mut f.assets,
        &mut f.pool,
        &f.places,
    );
    load_assets(f);
    r.streaming_mut()
        .step(&mut f.world, &f.assets, Slice::Unlimited);
}

/// Loading at `x`: frames until the surroundings the player needs are loaded.
fn hold(f: &mut Fixture, r: &mut Regions, x: f32) {
    for _ in 0..100 {
        frame(f, r, x);
        r.streaming_mut().raise_required(&mut f.assets);
        if r.streaming().surroundings_loaded() {
            return;
        }
    }
    panic!("the surroundings at {x} never load");
}

fn all_active(t: &AreaTable) -> BTreeSet<String> {
    t.areas.keys().cloned().collect()
}

fn cross(f: &mut Fixture, r: &mut Regions) -> Vec3 {
    let point = r
        .streaming()
        .table()
        .transitions
        .iter()
        .find(|t| t.entity == "east#gate")
        .cloned()
        .unwrap();
    r.cross(
        &point,
        &mut f.world,
        &mut f.assets,
        &mut f.pool,
        &f.places,
        &all_active,
    )
}

fn cave_spawned(f: &Fixture) -> bool {
    let cave: BTreeSet<u64> = ["entry", "bat"]
        .iter()
        .map(|n| placed_id("hall", n))
        .collect();
    f.world
        .query::<(Entity, &Persistent)>()
        .any(|(_, p)| cave.contains(&p.0))
}

#[test]
fn the_terrain_kind_cooks_a_source_and_loads_the_terrain() {
    let kind = terrain_kind();
    let source = format!(
        "heightmap = \"t/height\"\nheight_range = [-100.0, 100.0]\n{}",
        layer(0, "")
    );
    let height = gray16(65, 65, |c, r| (c * 500 + r * 20) as u16);
    let read = |p: &Path| (p == Path::new("t/height.png")).then(|| height.clone());
    let settings = BTreeMap::new();
    let input = CookInput {
        bytes: source.as_bytes(),
        file: Path::new("terrain/vale.terrain"),
        settings: &settings,
    };
    let out = (kind.cook)(&input, &read).unwrap();
    assert_eq!(out.other_files, [Path::new("t/height.png")]);
    let part = &out.assets[0];
    assert!(!part.references.is_empty(), "the layer's textures");
    let load = kind.load.unwrap();
    let value = load(0, part.parts[0].clone()).unwrap();
    let terrain = value.downcast::<Terrain>().unwrap();
    assert_eq!(terrain.cells_x(), 64);
    assert!(!kind.placeholder);
    // A broken source fails the cook, naming it; broken bytes fail the load.
    let broken = CookInput {
        bytes: b"heightmap = 3",
        ..input
    };
    let error = (kind.cook)(&broken, &read).unwrap_err();
    assert!(error.contains("terrain/vale.terrain"), "{error}");
    assert!(load(0, vec![1, 2, 3]).is_err());
}

// req: ENG-WORLD-013
#[test]
fn a_walk_across_the_region_reads_no_terrain_and_the_next_crossing_releases_it() {
    let mut f = fixture(33);
    let mut r = Regions::new(f.tables.clone(), "vale");
    hold(&mut f, &mut r, -450.0);
    assert_eq!(r.streaming().terrain_stage(), Some(TerrainStage::Loaded));
    let read = f.bytes_read();
    assert!(read > 0, "the terrain was read");
    // The areas hold no assets, so every read would be terrain data.
    let mut x = -450.0;
    while x <= 440.0 {
        frame(&mut f, &mut r, x);
        assert!(r.streaming().surroundings_loaded(), "held at {x} m");
        x += 10.0;
    }
    assert_eq!(f.bytes_read(), read, "no terrain data read on the walk");
    assert!(f.assets.is_loaded(AssetId::of("terrain/vale")));
    // The next crossing releases it.
    frame(&mut f, &mut r, 480.0);
    let arrival = cross(&mut f, &mut r);
    hold(&mut f, &mut r, arrival.x);
    frame(&mut f, &mut r, arrival.x);
    assert!(!f.assets.is_loaded(AssetId::of("terrain/vale")));
    assert_eq!(
        r.streaming().terrain_asset(),
        Some(AssetId::of("terrain/cave"))
    );
}

// req: ENG-WORLD-003
#[test]
fn the_prefetch_loads_the_target_terrain_and_the_hold_after_it_ends_within_a_second() {
    let mut f = fixture(1025);
    let mut r = Regions::new(f.tables.clone(), "vale");
    hold(&mut f, &mut r, 300.0);
    assert!(r.prefetching().is_none());
    let read = f.bytes_read();
    // Inside the gate's prefetch distance: the cave's terrain is read, and none of its
    // entities exist.
    frame(&mut f, &mut r, 460.0);
    assert_eq!(
        r.prefetching().map(|p| p.entity.as_str()),
        Some("east#gate")
    );
    assert!(f.bytes_read() > read, "the target terrain was read");
    assert!(f.assets.is_loaded(AssetId::of("terrain/cave")));
    assert!(!cave_spawned(&f));
    // With the prefetch complete, the Hold after the crossing ends within 1 s.
    let before = f.bytes_read();
    let start = Instant::now();
    let arrival = cross(&mut f, &mut r);
    let mut frames = 0;
    while !r.streaming().surroundings_loaded() {
        frame(&mut f, &mut r, arrival.x);
        frames += 1;
        assert!(frames < 100);
    }
    within_budget(
        "Hold after a prefetched crossing",
        start.elapsed(),
        Duration::from_secs(1),
    );
    assert_eq!(f.bytes_read(), before, "nothing read again");
    assert!(cave_spawned(&f));
}

// req: ENG-WORLD-042
#[test]
fn turning_back_releases_the_prefetched_terrain() {
    let mut f = fixture(33);
    let mut r = Regions::new(f.tables.clone(), "vale");
    hold(&mut f, &mut r, 300.0);
    frame(&mut f, &mut r, 460.0);
    assert!(f.assets.is_loaded(AssetId::of("terrain/cave")));
    // Past the prefetch distance plus the margin, 70 m from the gate.
    frame(&mut f, &mut r, 429.0);
    assert!(r.prefetching().is_none());
    frame(&mut f, &mut r, 429.0);
    assert!(!f.assets.is_loaded(AssetId::of("terrain/cave")));
    assert!(f.assets.is_loaded(AssetId::of("terrain/vale")));
    assert_eq!(r.region(), "vale");
}

// req: ENG-WORLD-033
#[test]
fn a_terrain_that_fails_to_load_is_a_load_failure_naming_it() {
    let mut broken = terrain_asset("terrain/cave", 33);
    broken.parts = vec![b"not a terrain".to_vec()];
    let mut f = Fixture::with_assets(CONTENT, vec![terrain_asset("terrain/vale", 33), broken]);
    let mut r = Regions::new(f.tables.clone(), "vale");
    hold(&mut f, &mut r, 300.0);
    assert!(r.streaming_mut().take_load_failures().is_empty());
    let arrival = cross(&mut f, &mut r);
    for _ in 0..3 {
        frame(&mut f, &mut r, arrival.x);
    }
    assert_eq!(r.streaming().terrain_stage(), Some(TerrainStage::Failed));
    assert!(!r.streaming().surroundings_loaded());
    let failures = r.streaming_mut().take_load_failures();
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(failures[0].contains("terrain/cave"), "{}", failures[0]);
}
