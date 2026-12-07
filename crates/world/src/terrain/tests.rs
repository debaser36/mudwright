use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, Instant};

use mudwright_assets::{AssetId, CookInput, CookedAsset, step2};
use mudwright_core::WorkerPool;
use mudwright_core::math::Vec3;
use mudwright_ecs::Entity;
use mudwright_physics::{Hit, LayerMask, Layers, Owner, PhysicsWorld, QueryFilter};
use mudwright_terrain::testkit::{gray16, layer};

use super::*;
use crate::area::AreaTable;
use crate::ids::placed_id;
use crate::regions::Regions;
use crate::stream::{Persistent, Slice};
use crate::testkit::{Fixture, cooked, job_tail, terrain_asset, within_budget};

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
    r.streaming_mut()
        .step_terrain(&mut f.world, &mut f.assets, &mut f.pool);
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
    // The layer's base color and orm textures, which the color map bakes from, re-cook the
    // terrain when they change, and when they appear.
    assert_eq!(
        out.other_files,
        ["t/height.png", "t/l0_color.png", "t/l0_orm.png"].map(Path::new)
    );
    let [part, color_map] = out.assets.as_slice() else {
        panic!("{} assets", out.assets.len());
    };
    let map_ref = AssetRef::parse("terrain/vale#color_map").unwrap();
    assert!(part.references.contains(&map_ref), "{:?}", part.references);
    assert!(part.references.len() > 1, "the layer's textures");
    assert_eq!(color_map.sub_asset.as_deref(), Some(COLOR_MAP_NAME));
    assert_eq!(
        color_map.kind.as_deref(),
        Some(mudwright_render::TEXTURE_KIND)
    );
    let load = kind.load.unwrap();
    let value = load(0, part.parts[0].clone().into()).unwrap();
    let terrain = value.downcast::<Terrain>().unwrap();
    assert_eq!(terrain.cells_x(), 64);
    assert_eq!(terrain.color_map.as_deref(), Some("terrain/vale#color_map"));
    assert!(!kind.placeholder);
    // A broken source fails the cook, naming it; broken bytes fail the load.
    let broken = CookInput {
        bytes: b"heightmap = 3",
        ..input
    };
    let error = (kind.cook)(&broken, &read).unwrap_err();
    assert!(error.contains("terrain/vale.terrain"), "{error}");
    assert!(load(0, vec![1, 2, 3].into()).is_err());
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

// req: ENG-WORLD-033
#[test]
fn a_region_whose_terrain_another_region_handed_over_fails_to_load_naming_it() {
    // Both regions name one terrain asset. The cave's prefetch holds the vale's loaded asset,
    // whose grid is with physics already, so the cave would get ground without data.
    let shared = CONTENT.replace("terrain/cave", "terrain/vale");
    let mut f = Fixture::with_assets(&shared, vec![terrain_asset("terrain/vale", 33)]);
    f.world
        .insert_resource(Physics::new(PhysicsWorld::new(Layers::new(), 1.0 / 60.0)));
    let mut r = Regions::new(f.tables.clone(), "vale");
    hold(&mut f, &mut r, 300.0);
    frame(&mut f, &mut r, 460.0);
    let arrival = cross(&mut f, &mut r);
    for _ in 0..3 {
        frame(&mut f, &mut r, arrival.x);
    }
    assert_eq!(r.streaming().terrain_stage(), Some(TerrainStage::Failed));
    let failures = r.streaming_mut().take_load_failures();
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        failures[0].contains("terrain/vale") && failures[0].contains("`cave`"),
        "{}",
        failures[0]
    );
}

/// The fixture with physics, into which step 2 puts the terrain's height field.
fn physical(cave_samples: u32) -> Fixture {
    let mut f = fixture(cave_samples);
    f.world
        .insert_resource(Physics::new(PhysicsWorld::new(Layers::new(), 1.0 / 60.0)));
    f
}

fn terrain_body(f: &Fixture) -> Option<mudwright_physics::BodyId> {
    f.world.resource::<Physics>().terrain_body()
}

/// What a ray straight down from 50 m above `(x, z)` hits.
fn ground_below(f: &mut Fixture, x: f32, z: f32) -> Option<Hit> {
    let mut p = f.world.resource_mut::<Physics>();
    p.world.step();
    p.world.cast_ray(
        Vec3::new(x, 50.0, z),
        Vec3::NEG_Y,
        100.0,
        QueryFilter::layers(LayerMask::ALL),
    )
}

// req: ENG-TER-034
#[test]
fn the_terrain_counts_as_loaded_once_physics_holds_its_height_field() {
    let mut f = physical(33);
    let mut r = Regions::new(f.tables.clone(), "vale");
    let mut building = 0;
    for _ in 0..100 {
        frame(&mut f, &mut r, 0.0);
        if r.streaming().terrain_stage() != Some(TerrainStage::Building) {
            if building > 0 {
                break;
            }
            continue;
        }
        building += 1;
        assert!(terrain_body(&f).is_none());
        assert!(
            !r.streaming().surroundings_loaded(),
            "loaded before physics holds the terrain"
        );
    }
    assert!(
        building > 0,
        "the height field was built in the frame the asset loaded"
    );
    assert_eq!(r.streaming().terrain_stage(), Some(TerrainStage::Loaded));
    assert!(r.streaming().surroundings_loaded());
    // The player stands on the drawn ground: the flat terrain at height 0, to within its
    // 3 mm height step, named as terrain.
    let body = terrain_body(&f).unwrap();
    let hit = ground_below(&mut f, 10.0, -20.0).unwrap();
    assert_eq!((hit.body, hit.owner.clone()), (body, Owner::Terrain));
    assert!(hit.point.y.abs() < 3e-3, "{}", hit.point.y);
    assert_eq!(hit.terrain_layer, Some(0));
    // Block jobs, then the one height field job.
    let jobs = r.streaming().terrain_jobs();
    assert!(jobs.len() >= 2, "{jobs:?}");
    let (last, blocks) = jobs.split_last().unwrap();
    assert_eq!(last.kind, TerrainJobKind::HeightField);
    assert!(blocks.iter().all(|j| j.kind == TerrainJobKind::Expand));
}

// req: ENG-AUD-027
#[test]
fn a_hit_on_the_terrain_names_the_surface_tag_of_its_layer() {
    let mut grass = mudwright_terrain::testkit::shaped(129, 1.0, |_, _| 0.0);
    grass.layers[0].surface = Some("grass".to_owned());
    let vale = CookedAsset {
        parts: vec![grass.to_bytes()],
        ..cooked("terrain/vale", TERRAIN_KIND)
    };
    let mut f = Fixture::with_assets(CONTENT, vec![vale, terrain_asset("terrain/cave", 33)]);
    f.world
        .insert_resource(Physics::new(PhysicsWorld::new(Layers::new(), 1.0 / 60.0)));
    let mut r = Regions::new(f.tables.clone(), "vale");
    for _ in 0..100 {
        frame(&mut f, &mut r, 0.0);
        if r.streaming().terrain_stage() == Some(TerrainStage::Loaded) {
            break;
        }
    }
    let hit = ground_below(&mut f, 10.0, -20.0).unwrap();
    assert_eq!(hit.owner, Owner::Terrain);
    let tag = crate::surface_sound::surface_tag(&f.world, &hit);
    assert_eq!(tag.as_deref(), Some("grass"));
}

// req: ENG-TER-031
#[test]
fn with_a_renderer_the_terrain_counts_as_loaded_once_its_upload_is_complete_too() {
    let mut f = physical(33);
    let mut scene = Scene::new();
    scene.rendered = true;
    f.world.insert_resource(scene);
    let mut r = Regions::new(f.tables.clone(), "vale");
    for _ in 0..100 {
        frame(&mut f, &mut r, 0.0);
        if terrain_body(&f).is_some() {
            break;
        }
    }
    let body = terrain_body(&f).expect("physics never got the field");
    let id = r.streaming().terrain_asset().unwrap();
    let terrain = f.assets.value(id).unwrap().downcast::<Terrain>().unwrap();
    // The scene draws the terrain, whose upload isn't complete; another terrain's report, as
    // one left from the region before, doesn't count.
    let other = Arc::new((*terrain).clone());
    {
        let mut scene = f.world.resource_mut::<Scene>();
        scene.terrain = Some(Arc::clone(&terrain));
        scene.uploaded_terrain = Arc::downgrade(&other);
    }
    for _ in 0..3 {
        frame(&mut f, &mut r, 0.0);
        assert_eq!(r.streaming().terrain_stage(), Some(TerrainStage::Building));
        assert!(
            !r.streaming().surroundings_loaded(),
            "loaded before render's upload is complete"
        );
    }
    // The renderer reports the upload complete after a frame.
    f.world.resource_mut::<Scene>().uploaded_terrain = Arc::downgrade(&terrain);
    frame(&mut f, &mut r, 0.0);
    assert_eq!(r.streaming().terrain_stage(), Some(TerrainStage::Loaded));
    assert!(r.streaming().surroundings_loaded());
    assert_eq!(terrain_body(&f), Some(body), "the field was built once");
}

// req: ENG-TER-034
#[test]
fn at_a_crossing_the_old_terrain_leaves_physics_before_the_new_ones_build_and_the_new_one_enters() {
    let mut f = physical(33);
    let mut r = Regions::new(f.tables.clone(), "vale");
    hold(&mut f, &mut r, 300.0);
    let vale = terrain_body(&f).unwrap();
    frame(&mut f, &mut r, 460.0);
    // The prefetched terrain holds only its cooked data: no field is built for it.
    assert!(f.assets.is_loaded(AssetId::of("terrain/cave")));
    assert_eq!(terrain_body(&f), Some(vale));
    let arrival = cross(&mut f, &mut r);
    frame(&mut f, &mut r, arrival.x);
    let p = f.world.resource::<Physics>();
    assert!(
        p.world.owner(vale).is_none(),
        "the old terrain's body stays"
    );
    assert!(p.terrain_body().is_none());
    drop(p);
    hold(&mut f, &mut r, arrival.x);
    let cave = terrain_body(&f).unwrap();
    assert_ne!(cave, vale);
    let hit = ground_below(&mut f, 5.0, 5.0).unwrap();
    assert_eq!(hit.body, cave);
}

// req: ENG-TER-034
#[test]
fn a_maximum_size_terrains_build_logs_expansion_jobs_within_5_ms_and_one_height_field_job() {
    let terrain = Arc::new(mudwright_terrain::testkit::maximum(false));
    let mut pool: WorkerPool<()> = WorkerPool::with_logical_cores(4);
    // ENG-ASSET-026's measure, the 99.9th percentile, the 99th on a shared machine (`job_tail`).
    // A shared machine can also preempt a worker for longer than a job runs, once, in any
    // build: a Windows runner held one for 17 ms. A job that really overruns does so in every
    // build, so the best of three counts.
    let bound = Duration::from_millis(5);
    let (mut tail, mut median) = (("", Duration::MAX), Duration::MAX);
    for _ in 0..3 {
        let memory = KindMemory::default();
        let mut build = HeightBuild::start(Arc::clone(&terrain), &memory, &mut pool);
        let mut log = Vec::new();
        let built = loop {
            pool.apply_results(&mut (), || true);
            if let Some(built) = build.poll(&mut pool, &mut log) {
                break built;
            }
            assert!(pool.pending() > 0, "the build waits for nothing");
            pool.wait_for_results(1);
        };
        let (field, _, charge) = built.unwrap();
        assert_eq!(field.origin(), [-4000.0, -4000.0]);
        // The meter counts the field the matrix became.
        assert_eq!(charge.bytes(), field.bytes() as u64);
        assert_eq!(memory.current(), charge.bytes());
        let (last, blocks) = log.split_last().unwrap();
        assert_eq!(last.kind, TerrainJobKind::HeightField);
        assert!(blocks.iter().all(|j| j.kind == TerrainJobKind::Expand));
        assert!(blocks.len() > 2000, "{} expansion jobs", blocks.len());
        let mut times: Vec<Duration> = blocks.iter().map(|j| j.time).collect();
        times.sort();
        median = median.min(times[times.len() / 2]);
        let this = job_tail(times);
        if this.1 < tail.1 {
            tail = this;
        }
        if tail.1 <= bound {
            break;
        }
    }
    within_budget(
        &format!("the {} percentile of the expansion jobs", tail.0),
        tail.1,
        bound,
    );
    assert!(median < Duration::from_millis(1), "median {median:?}");
}

// req: ENG-TER-022
#[test]
fn an_active_maximum_size_terrain_adds_at_most_355_mb_of_ram_once_physics_and_render_hold_it() {
    // The memory table's grid, 8,001 × 8,001 samples with weights at half resolution, read
    // from the fixture's package as a game reads it.
    let cave = CookedAsset {
        parts: vec![mudwright_terrain::testkit::maximum(true).to_bytes()],
        ..cooked("terrain/cave", TERRAIN_KIND)
    };
    let mut f = Fixture::with_assets(CONTENT, vec![terrain_asset("terrain/vale", 129), cave]);
    f.world
        .insert_resource(Physics::new(PhysicsWorld::new(Layers::new(), 1.0 / 60.0)));
    let mut scene = Scene::new();
    scene.rendered = true;
    f.world.insert_resource(scene);
    let mut r = Regions::new(f.tables.clone(), "cave");
    // The counting allocator counts the process's RAM, and nextest runs each test in a process
    // of its own, so the count is this test's.
    let before = mudwright_platform::allocated();

    // Loading in the hall: physics builds its height field, and render's upload, which the
    // renderer reports, completes.
    for _ in 0..1000 {
        frame(&mut f, &mut r, 1000.0);
        if terrain_body(&f).is_some() {
            break;
        }
    }
    assert!(terrain_body(&f).is_some(), "physics never got the field");
    let id = r.streaming().terrain_asset().unwrap();
    let terrain = f.assets.value(id).unwrap().downcast::<Terrain>().unwrap();
    assert!(terrain.has_weights() && terrain.has_holes());
    {
        let mut scene = f.world.resource_mut::<Scene>();
        scene.terrain = Some(Arc::clone(&terrain));
        scene.uploaded_terrain = Arc::downgrade(&terrain);
    }
    frame(&mut f, &mut r, 1000.0);
    assert_eq!(r.streaming().terrain_stage(), Some(TerrainStage::Loaded));
    assert!(r.streaming().surroundings_loaded());

    // The asset keeps only the quadtree's bounds and the strongest-layer map, which physics'
    // hits share; physics' height field is the rest.
    assert!(terrain.grid().is_none(), "the asset keeps its grid");
    let added = mudwright_platform::allocated().saturating_sub(before);
    assert!(
        added <= 355_000_000,
        "the active terrain adds {} MB of RAM",
        added / 1_000_000
    );
}

const MB: u64 = 1_000_000;

/// Asserts that the terrain kind's count is within 2 % of the RAM the process gained, which
/// the counting allocator measures.
fn counts_what_is_allocated(counted: u64, before: usize, what: &str) {
    let added = mudwright_platform::allocated().saturating_sub(before) as u64;
    assert!(
        counted.abs_diff(added) <= counted / 50,
        "{what}: the terrain kind counts {} MB, the process gained {} MB",
        counted / MB,
        added / MB
    );
}

// req: ENG-TER-033
#[test]
fn maximum_size_terrains_peak_at_600_mb_while_loading_and_640_mb_through_a_prefetch_and_crossing() {
    // Both regions' terrains are the memory table's grid, 8,001 × 8,001 samples with weights
    // at half resolution, read from the fixture's package as a game reads them.
    let bytes = mudwright_terrain::testkit::maximum(true).to_bytes();
    let terrain = |name: &str| CookedAsset {
        parts: vec![bytes.clone()],
        ..cooked(name, TERRAIN_KIND)
    };
    let assets = vec![terrain("terrain/vale"), terrain("terrain/cave")];
    drop(bytes);
    let mut f = Fixture::with_assets(CONTENT, assets);
    f.world
        .insert_resource(Physics::new(PhysicsWorld::new(Layers::new(), 1.0 / 60.0)));
    // Memory tracking per asset kind (ENG-ASSET, Lifetime and memory). The counting allocator
    // counts the process's RAM, and nextest runs each test in a process of its own.
    let memory = f.assets.memory(KindId::of(TERRAIN_KIND)).unwrap().clone();
    let mut r = Regions::new(f.tables.clone(), "vale");
    let before = mudwright_platform::allocated();

    // Loading in the vale, until physics holds the height field and the asset its grid no more.
    hold(&mut f, &mut r, 300.0);
    assert_eq!(r.streaming().terrain_stage(), Some(TerrainStage::Loaded));
    let loading = memory.peak();
    assert!(loading <= 600 * MB, "loading peaks at {} MB", loading / MB);
    // The peak is the build's: the grid, which waits for physics' height field, next to the
    // matrix that becomes it.
    assert!(loading >= 500 * MB, "the build isn't counted: {loading} B");
    counts_what_is_allocated(memory.current(), before, "the active terrain");

    // From the start of the cave's prefetch through the end of the Hold after crossing to it,
    // sampled every frame; the peak covers what happens between the samples.
    memory.reset_peak();
    let mut samples = Vec::new();
    for _ in 0..3 {
        frame(&mut f, &mut r, 460.0);
        samples.push(memory.current());
    }
    assert!(f.assets.is_loaded(AssetId::of("terrain/cave")));
    // The prefetched terrain holds only its cooked data.
    counts_what_is_allocated(
        memory.current(),
        before,
        "the active and the prefetched terrain",
    );
    let arrival = cross(&mut f, &mut r);
    samples.push(memory.current());
    while !r.streaming().surroundings_loaded() {
        assert!(samples.len() < 100, "the Hold never ends");
        frame(&mut f, &mut r, arrival.x);
        r.streaming_mut().raise_required(&mut f.assets);
        samples.push(memory.current());
    }
    let most = samples.iter().max().copied().unwrap_or_default();
    assert!(most <= 640 * MB, "a frame holds {} MB", most / MB);
    assert!(
        memory.peak() <= 640 * MB,
        "the prefetch and crossing peak at {} MB",
        memory.peak() / MB
    );
    // The vale's terrain went with the crossing.
    frame(&mut f, &mut r, arrival.x);
    assert!(!f.assets.is_loaded(AssetId::of("terrain/vale")));
    counts_what_is_allocated(memory.current(), before, "the cave's active terrain");
}
