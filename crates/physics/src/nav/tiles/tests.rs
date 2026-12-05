use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use mudwright_core::WorkerPool;
use mudwright_core::math::{Quat, Vec3};

use super::*;
use crate::nav::crowd::tests::{at, npc, step};
use crate::nav::tests::{
    EAST, SHORE_EAST, SHORE_WEST, T00, WEST, block, body, crosses, ground, lake_and_water, samples,
    wall, world,
};
use crate::{BodyKind, Layer, NavPath, NavState, Owner};

/// The middle of tile (0, 0).
const CENTER: Vec3 = Vec3::new(12.8, 0.0, 12.8);
/// The bound ENG-PHYS-045 and ENG-PHYS-061 give for paths to follow a change.
const FOLLOW: Duration = Duration::from_secs(2);

fn near(position: Vec3, radius: f32) -> Invoker {
    Invoker::Near { position, radius }
}

/// The tiles, logging their builds, and a pool of 3 workers.
struct Rig {
    nav: NavTiles,
    pool: WorkerPool<()>,
}

impl Rig {
    fn new() -> Self {
        let mut nav = NavTiles::new(NavAgent::default());
        nav.record_builds();
        Rig {
            nav,
            pool: WorkerPool::with_logical_cores(4),
        }
    }

    /// One frame's step 2: worker results, then the tiles, in Play's slice.
    fn frame(&mut self, w: &mut PhysicsWorld, invokers: &[Invoker], pending: &BTreeSet<TileCoord>) {
        self.frame_in(w, invokers, pending, Some(NAV_SLICE));
    }

    /// One frame's step 2 in `slice`; with none, how many builds it submits depends only on the
    /// workers, not on how fast the thread happens to run.
    fn frame_in(
        &mut self,
        w: &mut PhysicsWorld,
        invokers: &[Invoker],
        pending: &BTreeSet<TileCoord>,
        slice: Option<Duration>,
    ) {
        self.pool.apply_results(&mut (), || true);
        self.nav.update(w, invokers, pending, &mut self.pool, slice);
    }

    /// Runs frames until `done` holds after one, waiting for a build between frames rather
    /// than spinning; returns the frames run.
    fn until(
        &mut self,
        w: &mut PhysicsWorld,
        invokers: &[Invoker],
        pending: &BTreeSet<TileCoord>,
        mut done: impl FnMut(&mut PhysicsWorld, &mut NavTiles) -> bool,
    ) -> usize {
        for frame in 1..=10_000 {
            self.frame(w, invokers, pending);
            if done(w, &mut self.nav) {
                return frame;
            }
            if self.pool.pending() > 0 {
                self.pool.wait_for_results(1);
            }
        }
        panic!("never done");
    }

    /// Runs frames until no build is running or wanted.
    fn settle(&mut self, w: &mut PhysicsWorld, invokers: &[Invoker]) {
        self.until(w, invokers, &BTreeSet::new(), |_, nav| nav.building() == 0);
    }
}

fn complete(w: &mut PhysicsWorld, from: Vec3, to: Vec3) -> Option<NavPath> {
    w.find_path(from, to).filter(|p| p.complete)
}

// req: ENG-PHYS-023
#[test]
fn tiles_are_built_by_worker_jobs_never_on_the_main_thread() {
    let (mut w, _) = lake_and_water(1.5);
    let mut rig = Rig::new();
    rig.settle(&mut w, &[near(CENTER, 20.0)]);
    let builds = rig.nav.take_builds();
    // Tile (0, 0) and the 8 around it lie within 20 m of its middle.
    assert_eq!(builds.len(), 9, "{builds:?}");
    let main = std::thread::current().name().map(str::to_owned);
    for b in &builds {
        assert!(b.added);
        let thread = b.thread.as_deref().unwrap_or_default();
        assert!(thread.starts_with("worker-"), "{b:?}");
        assert_ne!(b.thread, main);
    }
    assert!(rig.nav.is_current());
    assert_eq!(
        w.tiles().collect::<Vec<_>>(),
        rig.nav.tiles().collect::<Vec<_>>()
    );
    assert!(complete(&mut w, SHORE_WEST, SHORE_EAST).is_some());
}

// req: ENG-PHYS-022
#[test]
fn invokers_want_the_tiles_within_their_radius_and_drop_them_10_m_beyond_it() {
    let mut w = world();
    ground(&mut w, "valley");
    let mut rig = Rig::new();
    let at = |x: f32| [near(Vec3::new(x, 0.0, 12.8), 20.0)];
    rig.settle(&mut w, &at(12.8));
    let nine: Vec<TileCoord> = (-1..=1)
        .flat_map(|x| (-1..=1).map(move |z| TileCoord { x, z }))
        .collect();
    assert_eq!(w.tiles().collect::<Vec<_>>(), nine);
    // 27.8 m from the column x = -1: past the radius, within the margin.
    rig.settle(&mut w, &at(27.8));
    assert!(w.has_tile(TileCoord { x: -1, z: 0 }));
    // 30.1 m from it: dropped from the navmesh. Column 2 is still 21.1 m away.
    rig.settle(&mut w, &at(30.1));
    assert!(!w.has_tile(TileCoord { x: -1, z: 0 }));
    assert!(!w.has_tile(TileCoord { x: 2, z: 0 }));
    assert_eq!(w.tiles().count(), 6);
    // One far from the player wants only its own tile and the 8 around it.
    rig.settle(&mut w, &[Invoker::Far(Vec3::new(100.0, 0.0, 100.0))]);
    let far: Vec<TileCoord> = (2..=4)
        .flat_map(|x| (2..=4).map(move |z| TileCoord { x, z }))
        .collect();
    assert_eq!(w.tiles().collect::<Vec<_>>(), far);
}

#[test]
fn the_tiles_nearest_an_invoker_build_first_and_one_fewer_job_than_workers_runs() {
    let mut w = world();
    ground(&mut w, "valley");
    let mut rig = Rig::new();
    let invokers = [near(CENTER, 20.0)];
    // Without the slice: a slow first tile input would otherwise use it up and leave one job.
    rig.frame_in(&mut w, &invokers, &BTreeSet::new(), None);
    assert_eq!(rig.nav.building(), 2, "3 workers run 2 tile jobs");
    // Both finish before the next frame submits more.
    rig.pool.wait_for_results(2);
    let mut builds = Vec::new();
    rig.until(&mut w, &invokers, &BTreeSet::new(), |_, nav| {
        assert!(nav.building() <= 2);
        builds.extend(nav.take_builds());
        builds.len() >= 2
    });
    let first: BTreeSet<TileCoord> = builds[..2].iter().map(|b| b.coord).collect();
    assert_eq!(first, BTreeSet::from([TileCoord { x: -1, z: 0 }, T00]));
    rig.until(&mut w, &invokers, &BTreeSet::new(), |_, nav| {
        assert!(nav.building() <= 2);
        nav.building() == 0
    });
    builds.extend(rig.nav.take_builds());
    assert_eq!(builds.len(), 9);
}

// req: ENG-PHYS-045
#[test]
fn a_tile_whose_barricade_goes_is_rebuilt_and_paths_pass_the_gap_within_2_s() {
    let mut w = world();
    ground(&mut w, "village");
    wall(&mut w, "village", -5.0, 9.0);
    wall(&mut w, "village", 11.0, 31.0);
    let barricade = body(
        &mut w,
        BodyKind::Static,
        Layer::WORLD,
        Owner::Entity(7),
        (Vec3::new(12.0, 0.0, 9.0), Vec3::new(13.0, 2.0, 11.0)),
        Quat::IDENTITY,
    );
    let mut rig = Rig::new();
    let invokers = [near(CENTER, 20.0)];
    rig.settle(&mut w, &invokers);
    rig.nav.take_builds();
    assert!(complete(&mut w, WEST, EAST).is_none());

    // An NPC bound for the far side waits at the barricade.
    let id = npc(&mut w, 10, WEST);
    w.set_nav_target(id, Some(EAST));
    for _ in 0..600 {
        step(&mut w);
    }
    assert_eq!(w.nav_state(id), Some(NavState::Waiting));
    let plans = w.nav_plans(id);

    let removed = Instant::now();
    w.remove_body(barricade);
    rig.until(&mut w, &invokers, &BTreeSet::new(), |w, _| {
        step(w);
        w.nav_plans(id) > plans
            && complete(w, WEST, EAST).is_some_and(|p| crosses(&p, [12.0, 9.0], [13.0, 11.0]))
    });
    assert!(removed.elapsed() <= FOLLOW, "{:?}", removed.elapsed());
    // It walks on through the gap.
    for _ in 0..1200 {
        step(&mut w);
        let p = at(&w, id);
        if p.x > 11.7 && p.x < 13.3 {
            assert!(p.z > 9.0 && p.z < 11.0, "passed the wall at {p}");
        }
    }
    assert_eq!(w.nav_state(id), Some(NavState::Arrived));
    // Only the tile under it was built again.
    let builds = rig.nav.take_builds();
    assert_eq!(
        builds
            .iter()
            .map(|b| (b.coord, b.added))
            .collect::<Vec<_>>(),
        [(T00, true)]
    );
}

// req: ENG-PHYS-045
#[test]
fn a_build_whose_inputs_change_while_it_runs_is_discarded_and_built_again() {
    let mut w = world();
    ground(&mut w, "village");
    let mut rig = Rig::new();
    let invokers = [near(CENTER, 5.0)];
    rig.frame(&mut w, &invokers, &BTreeSet::new());
    assert_eq!(rig.nav.building(), 1);
    // A wall across the whole tile goes up while the build runs.
    wall(&mut w, "village", -5.0, 31.0);
    rig.pool.wait_for_results(1);
    rig.frame(&mut w, &invokers, &BTreeSet::new());
    let builds = rig.nav.take_builds();
    assert_eq!(
        builds
            .iter()
            .map(|b| (b.coord, b.added))
            .collect::<Vec<_>>(),
        [(T00, false)]
    );
    assert!(!w.has_tile(T00), "the stale result never shows");
    assert_eq!(rig.nav.building(), 1, "built again");
    rig.settle(&mut w, &invokers);
    let builds = rig.nav.take_builds();
    assert_eq!(
        builds
            .iter()
            .map(|b| (b.coord, b.added))
            .collect::<Vec<_>>(),
        [(T00, true)]
    );
    assert!(complete(&mut w, WEST, EAST).is_none(), "the wall blocks");
}

/// Whether the path enters the lake, x 10–16, anywhere but on the bridge, z 18–20.
fn wades(path: &NavPath) -> bool {
    samples(path)
        .iter()
        .any(|p| p.x > 10.0 && p.x < 16.0 && !(p.z > 18.0 && p.z < 20.0))
}

// req: ENG-PHYS-061
#[test]
fn a_raised_ford_turns_paths_to_the_bridge_within_2_s_and_a_lowered_one_back() {
    // 0.5 m deep: wading depth.
    let (mut w, ford) = lake_and_water(0.5);
    let mut rig = Rig::new();
    let invokers = [near(CENTER, 5.0)];
    rig.settle(&mut w, &invokers);
    let path = complete(&mut w, SHORE_WEST, SHORE_EAST).unwrap();
    assert!(wades(&path), "{path:?}");

    // An NPC sets out to cross it, and the ford rises before it reaches the water.
    let id = npc(&mut w, 10, SHORE_WEST);
    w.set_nav_target(id, Some(SHORE_EAST));
    while at(&w, id).x < 8.5 {
        step(&mut w);
    }
    let plans = w.nav_plans(id);

    // 1.5 m: swimming depth, above the default capsule's 1.26 m.
    let raised = Instant::now();
    w.set_water_surface(ford, 1.5);
    rig.until(&mut w, &invokers, &BTreeSet::new(), |w, _| {
        step(w);
        w.nav_plans(id) > plans && complete(w, SHORE_WEST, SHORE_EAST).is_some_and(|p| !wades(&p))
    });
    assert!(raised.elapsed() <= FOLLOW, "{:?}", raised.elapsed());
    // It takes the bridge, never the water.
    for _ in 0..3600 {
        step(&mut w);
        let p = at(&w, id);
        if p.x > 10.0 && p.x < 16.0 {
            assert!(p.z > 18.0 && p.z < 20.0, "in the water at {p}");
        }
    }
    assert_eq!(w.nav_state(id), Some(NavState::Arrived));

    let lowered = Instant::now();
    w.set_water_surface(ford, 0.5);
    rig.until(&mut w, &invokers, &BTreeSet::new(), |w, _| {
        complete(w, SHORE_WEST, SHORE_EAST).is_some_and(|p| wades(&p))
    });
    assert!(lowered.elapsed() <= FOLLOW, "{:?}", lowered.elapsed());
}

// req: ENG-PHYS-062
#[test]
fn a_pending_tile_keeps_its_last_build_and_is_built_once_it_is_no_longer_pending() {
    let mut w = world();
    ground(&mut w, "village");
    let mut rig = Rig::new();
    let invokers = [near(CENTER, 5.0)];
    rig.settle(&mut w, &invokers);
    rig.nav.take_builds();
    // An area inserts a row of 50 rocks over 10 frames.
    let pending = BTreeSet::from([T00]);
    for frame in 0..10 {
        for i in 0..5 {
            let x = 1.0 + (frame * 5 + i) as f32 * 0.5;
            block(
                &mut w,
                "quarry",
                Vec3::new(x, 0.0, 12.0),
                Vec3::new(x + 0.4, 1.0, 12.4),
            );
        }
        rig.frame(&mut w, &invokers, &pending);
        assert_eq!(rig.nav.building(), 0);
        assert!(w.has_tile(T00), "the last build stays in use");
    }
    rig.settle(&mut w, &invokers);
    let builds = rig.nav.take_builds();
    assert_eq!(
        builds
            .iter()
            .map(|b| (b.coord, b.added))
            .collect::<Vec<_>>(),
        [(T00, true)]
    );
}

/// A source directory that is removed when dropped.
#[cfg(debug_assertions)]
struct TempDir(std::path::PathBuf);

#[cfg(debug_assertions)]
impl TempDir {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-tile-jobs-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }
}

#[cfg(debug_assertions)]
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A texture-like kind whose cook takes `COOK`, as a texture's takes seconds, and whose
/// load function is short.
#[cfg(debug_assertions)]
fn slow_kinds() -> mudwright_assets::KindRegistry {
    use mudwright_assets::{AssetKind, CookOutput, CookedPart, KindRegistry, Value};
    let mut kinds = KindRegistry::new();
    kinds.register(AssetKind {
        name: "slow".to_owned(),
        extensions: vec!["slow".to_owned()],
        cook_version: 1,
        settings: Default::default(),
        cook: Box::new(|input, _| {
            std::thread::sleep(Duration::from_millis(30));
            Ok(CookOutput {
                assets: vec![CookedPart {
                    sub_asset: None,
                    parts: vec![input.bytes.to_vec()],
                    references: Vec::new(),
                    kind: None,
                }],
                other_files: Vec::new(),
                warnings: Vec::new(),
            })
        }),
        load: Some(Arc::new(|_, bytes: mudwright_assets::Blocks| {
            Ok(Arc::new(bytes.into_vec()) as Value)
        })),
        placeholder: true,
        adds_to: None,
    });
    kinds
}

// req: ENG-PHYS-060
#[cfg(debug_assertions)]
#[test]
fn after_a_teleport_to_40_tiles_and_uncooked_assets_3_long_jobs_run_at_most_and_urgent_loads_start_within_5_ms()
 {
    // The OS may take a worker off its core for a time slice, once, in any run: a shared
    // Windows runner once started a load 6.7 ms late. A load that really waits for a long job
    // does so in every run, so the best of three runs counts.
    let bound = Duration::from_millis(5);
    let mut best = Duration::MAX;
    for _ in 0..3 {
        best = best.min(teleport_with_uncooked_assets());
        if best <= bound {
            break;
        }
    }
    assert!(
        best <= bound,
        "the best of 3 runs still started a load after {best:?}"
    );
}

/// The teleport of the test above, checking the jobs it runs; the longest an urgent load
/// waited to start.
#[cfg(debug_assertions)]
fn teleport_with_uncooked_assets() -> Duration {
    use mudwright_assets::{AssetRef, Assets, LoadGroup, PackageStack, Priority, step2};
    use mudwright_core::JobClass;

    // A development build with an empty cook cache, and 4 workers.
    let (src, cache) = (TempDir::new(), TempDir::new());
    let files = 12;
    for i in 0..files {
        std::fs::write(src.0.join(format!("rock{i}.slow")), format!("rock {i}")).unwrap();
    }
    let mut pool = WorkerPool::<Assets>::with_logical_cores(5);
    assert_eq!(pool.workers(), 4);
    pool.record_starts();
    let mut assets = Assets::with_sources(
        Arc::new(slow_kinds()),
        Arc::new(PackageStack::new()),
        &src.0,
        &cache.0,
        pool.workers(),
    );
    let mut w = world();
    block(
        &mut w,
        "plain",
        Vec3::new(-80.0, -1.0, -80.0),
        Vec3::new(130.0, 0.0, 105.0),
    );
    let mut nav = NavTiles::new(NavAgent::default());

    // The teleport: the player's 60 m want 32 tiles, and an engaged NPC far away 8 more; the
    // area's assets are requested for Hold.
    let invokers = [
        near(Vec3::ZERO, 60.0),
        Invoker::Far(Vec3::new(89.6, 0.0, 64.0)),
    ];
    let refs: Vec<AssetRef> = (0..files)
        .map(|i| AssetRef::parse(&format!("rock{i}")).unwrap())
        .collect();
    let group = LoadGroup::request(&mut assets, &refs, Priority::Urgent);
    // Step 2 ends with the assets' submissions, so the main thread waits right after them:
    // the engine's main thread has a core of its own (ENG-ARCH-042), which 4 workers on a
    // machine with 4 cores can't give it, and it mustn't hold the core the free worker needs.
    let mut first = true;
    loop {
        nav.update(
            &mut w,
            &invokers,
            &BTreeSet::new(),
            &mut pool,
            Some(NAV_SLICE),
        );
        step2(&mut pool, &mut assets);
        if first {
            assert_eq!(nav.tiles().count(), 40);
            first = false;
        }
        assert!(nav.building() <= 3);
        if group.progress(&assets) == (files, files) && nav.is_current() {
            break;
        }
        if pool.pending() > 0 {
            pool.wait_for_results(1);
        }
    }
    assert_eq!(assets.cooked_count(), files);
    assert_eq!(assets.peak_cooks(), 2);

    // Cooks and tile builds together never held all 4 workers.
    let log = pool.start_log();
    let long = |class| log.iter().filter(|s| s.long && s.class == class).count();
    assert_eq!(long(JobClass::Urgent), files, "the cooks");
    assert_eq!(long(JobClass::Lowest), 40, "the tile builds");
    assert!(
        pool.peak_long() <= 3,
        "{} long jobs at once",
        pool.peak_long()
    );
    // Each asset's load function is an urgent load job.
    let loads: Vec<Duration> = log
        .iter()
        .filter(|s| !s.long && s.class == JobClass::Urgent)
        .map(|s| s.waited)
        .collect();
    assert_eq!(loads.len(), files);
    loads.iter().max().copied().unwrap_or_default()
}
