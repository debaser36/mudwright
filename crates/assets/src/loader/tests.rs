use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use super::*;
use crate::kinds::{AssetKind, CookOutput};
use crate::package::{CookedAsset, KindId, Package, write_package};
use mudwright_core::JobClass;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-loader-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Two kinds: `texture`, with a placeholder, and `collision`, without; each load function
/// counts its calls.
fn kinds(loads: Arc<AtomicUsize>) -> KindRegistry {
    let mut kinds = KindRegistry::new();
    for (name, placeholder) in [("texture", true), ("collision", false)] {
        let loads = loads.clone();
        kinds.register(AssetKind {
            name: name.to_owned(),
            extensions: vec![name.to_owned()],
            cook_version: 1,
            settings: Default::default(),
            cook: Box::new(|_, _| Ok(CookOutput::default())),
            load: Some(Arc::new(move |_, bytes| {
                loads.fetch_add(1, Ordering::Relaxed);
                Ok(Arc::new(bytes.into_vec()) as Value)
            })),
            placeholder,
            adds_to: None,
        });
    }
    kinds
}

fn asset(name: &str, kind: &str, bytes: &[u8], deps: &[&str]) -> CookedAsset {
    CookedAsset {
        id: AssetId::of(name),
        name: name.to_owned(),
        kind: KindId::of(kind),
        parts: vec![bytes.to_vec()],
        dependencies: deps.iter().map(|d| AssetId::of(d)).collect(),
        sub_assets: Vec::new(),
        file_level: true,
    }
}

struct World {
    _dir: Dir,
    pool: WorkerPool<Assets>,
    assets: Assets,
    stack: Arc<PackageStack>,
    loads: Arc<AtomicUsize>,
}

fn world(list: &[CookedAsset]) -> World {
    let dir = Dir::new();
    let path = dir.0.join("base.pak");
    write_package(&path, list).unwrap();
    let mut stack = PackageStack::new();
    stack.push(Package::open(&path).unwrap());
    let stack = Arc::new(stack);
    let loads = Arc::new(AtomicUsize::new(0));
    let assets = Assets::new(Arc::new(kinds(loads.clone())), stack.clone());
    World {
        _dir: dir,
        pool: WorkerPool::with_logical_cores(4),
        assets,
        stack,
        loads,
    }
}

impl World {
    fn r(name: &str) -> AssetRef {
        AssetRef::parse(name).unwrap()
    }

    /// Runs step 2 until nothing is pending.
    fn settle(&mut self) {
        for _ in 0..10_000 {
            step2(&mut self.pool, &mut self.assets);
            if self.pool.pending() == 0 {
                step2(&mut self.pool, &mut self.assets);
                if self.pool.pending() == 0 {
                    return;
                }
            }
            self.pool.wait_for_results(1);
        }
        panic!("loading didn't settle");
    }

    fn bytes_read(&self) -> u64 {
        self.stack.package(0).unwrap().bytes_read()
    }

    fn state(&self, name: &str) -> AssetState {
        self.assets.state(AssetId::of(name))
    }
}

// req: ENG-ASSET-014
#[test]
fn an_asset_unloads_when_its_last_owning_handle_drops() {
    let mut w = world(&[
        asset("models/crate", "texture", b"crate", &["textures/wood"]),
        asset("textures/wood", "texture", b"wood", &[]),
    ]);
    let h = w
        .assets
        .request(&World::r("models/crate"), Priority::Urgent);
    let h2 = h.clone();
    w.settle();
    assert_eq!(w.state("models/crate"), AssetState::Ready);
    drop(h);
    w.settle();
    assert!(w.assets.is_loaded(AssetId::of("models/crate")));
    drop(h2);
    // By the end of the next frame's step 2, the asset and, through its dependency
    // handles, its dependency are unloaded.
    step2(&mut w.pool, &mut w.assets);
    assert_eq!(w.assets.loaded_count(), 0);
}

// Supports ENG-TER-022's RAM figure: the loader keeps no copy of a loaded part's bytes.
#[test]
fn a_part_of_several_blocks_reaches_its_load_function_in_one_exact_buffer_and_none_stays() {
    // What is in memory is what is in use: once the value is loaded, the loader holds none of
    // the bytes it was made from, and the load function got them without a copy.
    let bytes: Vec<u8> = (0..3 * crate::package::BLOCK_SIZE + 17)
        .map(|i| (i % 251) as u8)
        .collect();
    let mut w = world(&[asset("textures/big", "texture", &bytes, &[])]);
    let _h = w
        .assets
        .request(&World::r("textures/big"), Priority::Urgent);
    w.settle();
    let id = AssetId::of("textures/big");
    let value = w.assets.value(id).unwrap().downcast::<Vec<u8>>().unwrap();
    assert!(*value == bytes, "the part arrives whole");
    assert_eq!(
        value.capacity(),
        bytes.len(),
        "the part's buffer has its exact size"
    );
    for (_, stage) in &w.assets.slots[&id].jobs {
        if let Stage::Load { bytes, .. } = stage {
            assert!(
                bytes.0.lock().unwrap().is_none(),
                "the loader keeps the bytes"
            );
        }
    }
}

#[test]
fn each_kinds_meter_counts_its_parts_from_their_reads_until_they_unload() {
    let bytes = vec![9; 2 * crate::package::BLOCK_SIZE + 5];
    let mut w = world(&[
        asset("textures/big", "texture", &bytes, &[]),
        asset("shapes/box", "collision", &[1; 100], &[]),
    ]);
    let texture = w.assets.memory(KindId::of("texture")).unwrap().clone();
    let collision = w.assets.memory(KindId::of("collision")).unwrap().clone();
    assert!(w.assets.memory(KindId::of("sound")).is_none());
    let big = w
        .assets
        .request(&World::r("textures/big"), Priority::Urgent);
    let _box = w.assets.request(&World::r("shapes/box"), Priority::Urgent);
    w.settle();
    assert_eq!(texture.current(), bytes.len() as u64);
    assert_eq!(collision.current(), 100);
    // The test kind's load function copies the three blocks into one buffer, which holds the
    // part twice until the blocks are gone.
    assert_eq!(texture.peak(), 2 * bytes.len() as u64);
    // A value that handed its data over counts what it keeps.
    w.assets.set_value_memory(AssetId::of("textures/big"), 10);
    assert_eq!(texture.current(), 10);
    drop(big);
    step2(&mut w.pool, &mut w.assets);
    assert_eq!((texture.current(), collision.current()), (0, 100));
}

// req: ENG-ASSET-015
#[test]
fn requests_for_a_loading_or_loaded_asset_read_it_once() {
    let mut w = world(&[asset("textures/wood", "texture", &[7; 100_000], &[])]);
    let toc = w.bytes_read();
    let mut handles = Vec::new();
    // 100 requests across 10 frames.
    for _ in 0..10 {
        for _ in 0..10 {
            handles.push(
                w.assets
                    .request(&World::r("textures/wood"), Priority::Urgent),
            );
        }
        step2(&mut w.pool, &mut w.assets);
    }
    w.settle();
    let entry = w
        .stack
        .package(0)
        .unwrap()
        .entry(AssetId::of("textures/wood"))
        .unwrap()
        .clone();
    assert_eq!(w.bytes_read() - toc, entry.parts[0].stored_size());
    assert_eq!(w.loads.load(Ordering::Relaxed), 1);
}

// req: ENG-ASSET-016
#[test]
fn a_thousand_requests_take_under_a_millisecond_and_read_nothing() {
    let list: Vec<CookedAsset> = (0..1000)
        .map(|i| asset(&format!("small/a{i}"), "texture", &[i as u8; 64], &[]))
        .collect();
    let refs: Vec<AssetRef> = (0..1000)
        .map(|i| World::r(&format!("small/a{i}")))
        .collect();
    // The best of 5 frames, each on a fresh runtime, so other tests running in parallel
    // don't decide the measurement.
    let mut best = std::time::Duration::MAX;
    let mut best_frame = std::time::Duration::MAX;
    for _ in 0..5 {
        let mut w = world(&list);
        // Every read takes 500 ms.
        w.assets
            .set_read_delay(std::time::Duration::from_millis(500));
        let toc = w.bytes_read();
        let start = std::time::Instant::now();
        let handles: Vec<OwningHandle> = refs
            .iter()
            .map(|r| w.assets.request(r, Priority::Urgent))
            .collect();
        best = best.min(start.elapsed());
        // The rest of the frame's step 2 submits the reads and waits for none of them.
        step2(&mut w.pool, &mut w.assets);
        best_frame = best_frame.min(start.elapsed());
        assert_eq!(w.bytes_read(), toc);
        assert_eq!(w.assets.state(AssetId::of("small/a0")), AssetState::Loading);
        w.pool.shutdown();
        drop(handles);
    }
    eprintln!("1,000 requests: {best:?} at best, the frame {best_frame:?}");
    // Neither the requests nor the frame wait for any of the 500 ms reads.
    assert!(
        best_frame < std::time::Duration::from_millis(100),
        "{best_frame:?}"
    );
    // The Accept's bounds are measured on the reference machine; CI runners are slower.
    if std::env::var_os("MUDWRIGHT_REQUEST_BENCH").is_some() {
        assert!(best < std::time::Duration::from_millis(1), "{best:?}");
        assert!(
            best_frame < std::time::Duration::from_millis(16),
            "{best_frame:?}"
        );
    }
}

// req: ENG-ASSET-017
#[test]
fn an_asset_is_ready_only_with_its_dependencies() {
    let mut w = world(&[
        asset("models/crate", "texture", b"crate", &["materials/wood"]),
        asset("materials/wood", "texture", b"m", &["textures/wood"]),
        asset("textures/wood", "texture", &[1; 3_000_000], &[]),
        asset("models/wall", "collision", b"wall", &["shapes/missing"]),
    ]);
    let _crate = w
        .assets
        .request(&World::r("models/crate"), Priority::Urgent);
    // Step 2 once: the crate's own small block can be ready while the big texture isn't.
    step2(&mut w.pool, &mut w.assets);
    assert_eq!(w.state("models/crate"), AssetState::Loading);
    w.settle();
    assert_eq!(w.state("models/crate"), AssetState::Ready);
    // A dependency that fails without a placeholder fails its dependents, with its error.
    let _wall = w.assets.request(&World::r("models/wall"), Priority::Urgent);
    w.settle();
    match w.state("models/wall") {
        AssetState::Failed(e) => assert!(
            e.contains("shapes/missing") || e.contains("doesn't exist"),
            "{e}"
        ),
        other => panic!("{other:?}"),
    }
}

// req: ENG-ASSET-018, ENG-ASSET-044
#[test]
fn a_group_reports_progress_and_keeps_its_assets() {
    let mut w = world(&[
        asset("a/one", "texture", b"1", &[]),
        asset("a/two", "texture", b"2", &[]),
        asset("a/three", "collision", b"3", &[]),
    ]);
    let list: Vec<AssetRef> = ["a/one", "a/two", "a/missing"]
        .iter()
        .map(|n| World::r(n))
        .collect();
    let group = LoadGroup::request(&mut w.assets, &list, Priority::Background);
    assert_eq!(
        group.progress(&w.assets),
        (1, 3),
        "the missing asset is finished at once"
    );
    w.settle();
    assert_eq!(group.progress(&w.assets), (3, 3));
    let failed = group.failures(&w.assets);
    assert_eq!(failed.len(), 1);
    assert!(failed[0].1.contains("a/missing"));
    assert!(
        !failed[0].2,
        "a missing asset of unknown kind has no placeholder"
    );
    // Kept loaded until the group is dropped.
    for _ in 0..3 {
        w.settle();
    }
    assert!(w.assets.is_loaded(AssetId::of("a/one")));
    drop(group);
    step2(&mut w.pool, &mut w.assets);
    assert_eq!(w.assets.loaded_count(), 0);
}

// req: ENG-ASSET-021, ENG-ASSET-023
#[test]
fn a_failed_asset_with_a_placeholder_counts_as_ready_and_its_load_function_isnt_called() {
    let dir = Dir::new();
    let path = dir.0.join("base.pak");
    write_package(
        &path,
        &[asset("textures/wood", "texture", &[9; 50_000], &[])],
    )
    .unwrap();
    // Corrupt one stored byte.
    let package = Package::open(&path).unwrap();
    let block = package.entry(AssetId::of("textures/wood")).unwrap().parts[0].blocks[0];
    drop(package);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[block.offset as usize + 3] ^= 0xff;
    std::fs::write(&path, bytes).unwrap();
    let mut stack = PackageStack::new();
    stack.push(Package::open(&path).unwrap());
    let loads = Arc::new(AtomicUsize::new(0));
    let mut w = World {
        assets: Assets::new(Arc::new(kinds(loads.clone())), Arc::new(stack)),
        stack: Arc::new(PackageStack::new()),
        pool: WorkerPool::with_logical_cores(4),
        _dir: dir,
        loads,
    };
    let _h = w
        .assets
        .request(&World::r("textures/wood"), Priority::Urgent);
    w.settle();
    assert_eq!(w.state("textures/wood"), AssetState::Ready);
    assert!(w.assets.value(AssetId::of("textures/wood")).is_none());
    assert_eq!(w.loads.load(Ordering::Relaxed), 0);
}

// req: ENG-ASSET-043
#[test]
fn a_higher_priority_request_raises_the_load_and_its_dependencies() {
    let mut list: Vec<CookedAsset> = (0..8)
        .map(|i| asset(&format!("filler/a{i}"), "texture", &[i; 64], &[]))
        .collect();
    list.push(asset(
        "models/crate",
        "texture",
        b"crate",
        &["textures/wood"],
    ));
    list.push(asset("textures/wood", "texture", &[3; 2_000_000], &[]));
    let mut w = world(&list);
    // Slow reads keep the workers busy, so the crate's reads stay queued.
    w.assets
        .set_read_delay(std::time::Duration::from_millis(100));
    let fillers: Vec<OwningHandle> = (0..8)
        .map(|i| {
            w.assets
                .request(&World::r(&format!("filler/a{i}")), Priority::Background)
        })
        .collect();
    let _bg = w
        .assets
        .request(&World::r("models/crate"), Priority::Background);
    step2(&mut w.pool, &mut w.assets);
    let crate_id = AssetId::of("models/crate");
    let wood = AssetId::of("textures/wood");
    let raised_at = w.assets.job_log.len();
    let _urgent = w
        .assets
        .request(&World::r("models/crate"), Priority::Urgent);
    w.settle();
    let log = &w.assets.job_log;
    // Before the raise, the crate's and the texture's reads were queued at background.
    assert!(log[..raised_at].iter().any(|&(id, stage, class)| id == wood
        && stage == "block"
        && class == JobClass::Background));
    // After it, every job of both, those resubmitted and those submitted later, is urgent.
    let after: Vec<_> = log[raised_at..]
        .iter()
        .filter(|(id, _, _)| *id == crate_id || *id == wood)
        .collect();
    assert!(
        after.iter().any(|&&(_, stage, _)| stage == "block"),
        "{after:?}"
    );
    assert!(
        after.iter().any(|&&(_, stage, _)| stage == "load"),
        "{after:?}"
    );
    assert!(
        after
            .iter()
            .all(|&&(_, _, class)| class == JobClass::Urgent),
        "{after:?}"
    );
    assert_eq!(w.state("models/crate"), AssetState::Ready);
    drop(fillers);
}

// req: ENG-ASSET-052
#[test]
fn a_request_for_an_asset_that_doesnt_exist_is_failed() {
    let mut w = world(&[asset("a/one", "collision", b"1", &[])]);
    let _h = w.assets.request(&World::r("a/gone"), Priority::Urgent);
    w.settle();
    match w.state("a/gone") {
        AssetState::Failed(e) => assert!(e.contains("`a/gone` doesn't exist"), "{e}"),
        other => panic!("{other:?}"),
    }
}

fn textured(name: &str, details: usize, seed: u8) -> CookedAsset {
    let mut a = asset(name, "texture", &[seed; 64], &[]);
    for d in 1..=details {
        a.parts.push(vec![seed.wrapping_add(d as u8); 20_000 * d]);
    }
    a
}

// req: ENG-ASSET-019, ENG-ASSET-029
#[test]
fn a_detail_part_loads_and_releases_alone() {
    let mut w = world(&[textured("textures/wall", 3, 10)]);
    let id = AssetId::of("textures/wall");
    let _h = w
        .assets
        .request(&World::r("textures/wall"), Priority::Urgent);
    w.settle();
    // Ready on the base part alone: Loading and Hold don't wait for detail.
    assert_eq!(w.assets.state(id), AssetState::Ready);
    let entry = w.stack.package(0).unwrap().entry(id).unwrap().clone();
    let before = w.bytes_read();
    let list = w.assets.wish_list(Priority::Background);
    w.assets.set_wishes(list, vec![(id, 3)]);
    w.settle();
    // Only the top detail part was read.
    assert_eq!(w.bytes_read() - before, entry.parts[3].stored_size());
    assert!(w.assets.detail(id, 3).is_some());
    assert!(w.assets.detail(id, 2).is_none());
    w.assets.release_detail(id, 3);
    assert!(w.assets.detail(id, 3).is_none());
    assert!(w.assets.value(id).is_some(), "the base part stays usable");
}

// req: ENG-ASSET-029
#[test]
fn a_detail_part_10_s_late_holds_back_neither_its_asset_nor_a_new_load() {
    let mut w = world(&[
        textured("textures/wall", 2, 10),
        textured("textures/floor", 2, 20),
    ]);
    w.assets
        .set_detail_read_delay(std::time::Duration::from_secs(10));
    let wall = AssetId::of("textures/wall");
    let floor = AssetId::of("textures/floor");
    let start = std::time::Instant::now();
    let _wall = w
        .assets
        .request(&World::r("textures/wall"), Priority::Urgent);
    w.settle();
    let list = w.assets.wish_list(Priority::Background);
    w.assets.set_wishes(list, vec![(wall, 1), (wall, 2)]);
    let before = w.bytes_read();
    w.settle();
    assert!(w.bytes_read() > before, "the detail parts were read");
    // A load requested while they are outstanding is ready on its base part alone.
    let _floor = w
        .assets
        .request(&World::r("textures/floor"), Priority::Urgent);
    w.settle();
    assert_eq!(w.assets.state(wall), AssetState::Ready);
    assert_eq!(w.assets.state(floor), AssetState::Ready);
    assert!(start.elapsed() < std::time::Duration::from_secs(10));
    assert!(w.assets.detail(wall, 1).is_none() && w.assets.detail(wall, 2).is_none());
}

#[test]
fn a_detail_part_held_back_arrives_once_its_delay_has_passed() {
    let delay = std::time::Duration::from_millis(50);
    let mut w = world(&[textured("textures/wall", 1, 10)]);
    w.assets.set_detail_read_delay(delay);
    let id = AssetId::of("textures/wall");
    let _h = w
        .assets
        .request(&World::r("textures/wall"), Priority::Urgent);
    w.settle();
    let list = w.assets.wish_list(Priority::Background);
    let start = std::time::Instant::now();
    w.assets.set_wishes(list, vec![(id, 1)]);
    w.settle();
    assert!(w.assets.detail(id, 1).is_none() || start.elapsed() >= delay);
    while w.assets.detail(id, 1).is_none() {
        assert!(
            start.elapsed() < delay * 100,
            "the detail part never arrived"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
        w.settle();
    }
    assert!(start.elapsed() >= delay);
}

// req: ENG-ASSET-020
#[test]
fn a_new_wish_list_starts_within_8_reads() {
    let list: Vec<CookedAsset> = (0..100)
        .map(|i| textured(&format!("t/a{i}"), 10, i as u8))
        .collect();
    let mut w = world(&list);
    let handles: Vec<OwningHandle> = (0..100)
        .map(|i| {
            w.assets
                .request(&World::r(&format!("t/a{i}")), Priority::Urgent)
        })
        .collect();
    w.settle();
    let old: Vec<(AssetId, usize)> = (0..100)
        .flat_map(|i| (1..=10).map(move |p| (AssetId::of(&format!("t/a{i}")), p)))
        .collect();
    let new: Vec<(AssetId, usize)> = vec![(AssetId::of("t/a99"), 10), (AssetId::of("t/a98"), 10)];
    let list = w.assets.wish_list(Priority::Background);
    w.assets.set_wishes(list, old);
    for _ in 0..5 {
        step2(&mut w.pool, &mut w.assets);
        assert!(w.assets.lists[0].in_flight <= LIST_READS);
    }
    let switched_at = w.assets.read_log.len();
    // The new list replaces the old: here as the same list's new contents.
    w.assets.set_wishes(list, new);
    w.settle();
    let first_new = w.assets.read_log[switched_at..]
        .iter()
        .position(|&(_, id, part)| id == AssetId::of("t/a99") && part == 10)
        .expect("the new list's first part was read");
    assert!(
        first_new <= LIST_READS,
        "{first_new} reads before the new list's first"
    );
    drop(handles);
}

// req: ENG-ASSET-024
#[test]
fn a_failed_detail_part_leaves_the_detail_already_loaded() {
    let dir = Dir::new();
    let path = dir.0.join("base.pak");
    write_package(&path, &[textured("textures/wall", 3, 10)]).unwrap();
    let id = AssetId::of("textures/wall");
    let top = Package::open(&path).unwrap().entry(id).unwrap().parts[3].blocks[0];
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[top.offset as usize + 5] ^= 0xff;
    std::fs::write(&path, bytes).unwrap();
    let mut stack = PackageStack::new();
    stack.push(Package::open(&path).unwrap());
    let loads = Arc::new(AtomicUsize::new(0));
    let mut w = World {
        assets: Assets::new(Arc::new(kinds(loads.clone())), Arc::new(stack)),
        stack: Arc::new(PackageStack::new()),
        pool: WorkerPool::with_logical_cores(4),
        _dir: dir,
        loads,
    };
    let _h = w
        .assets
        .request(&World::r("textures/wall"), Priority::Urgent);
    w.settle();
    let list = w.assets.wish_list(Priority::Background);
    w.assets.set_wishes(list, vec![(id, 2), (id, 3)]);
    w.settle();
    assert!(
        w.assets.detail(id, 2).is_some(),
        "the next lower level stays"
    );
    assert!(w.assets.detail(id, 3).is_none());
    assert!(w.assets.detail_failed(id, 3));
    assert!(!w.assets.detail_failed(id, 2));
    assert_eq!(w.assets.state(id), AssetState::Ready);
}

// req: ENG-ASSET-045
#[test]
fn each_wish_list_has_its_own_priority_and_read_limit() {
    let mut list: Vec<CookedAsset> = (0..50)
        .map(|i| textured(&format!("t/a{i}"), 10, i as u8))
        .collect();
    list.push(textured("music/track", 4, 200));
    let mut w = world(&list);
    let mut handles = Vec::new();
    for i in 0..50 {
        handles.push(
            w.assets
                .request(&World::r(&format!("t/a{i}")), Priority::Urgent),
        );
    }
    handles.push(w.assets.request(&World::r("music/track"), Priority::Urgent));
    w.settle();
    let textures = w.assets.wish_list(Priority::Background);
    let music = w.assets.wish_list(Priority::Urgent);
    w.assets.set_wishes(
        textures,
        (0..50)
            .flat_map(|i| (1..=10).map(move |p| (AssetId::of(&format!("t/a{i}")), p)))
            .collect(),
    );
    w.assets.set_wishes(
        music,
        (1..=4).map(|p| (AssetId::of("music/track"), p)).collect(),
    );
    step2(&mut w.pool, &mut w.assets);
    // Each list has its own limit: the music list's reads start beside the texture list's.
    assert!(w.assets.lists[0].in_flight <= LIST_READS);
    assert!(w.assets.lists[1].in_flight > 0 && w.assets.lists[1].in_flight <= LIST_READS);
    w.settle();
    assert!((1..=4).all(|p| w.assets.detail(AssetId::of("music/track"), p).is_some()));
    drop(handles);
}

/// The unfinished jobs of the group that holds `area/a0`.
fn group_jobs(w: &World) -> usize {
    w.assets.slots[&AssetId::of("area/a0")]
        .group
        .as_ref()
        .map_or(0, |g| g.0.get())
}

// req: ENG-ASSET-045
#[test]
fn a_raised_group_has_twice_the_workers_jobs_unfinished_and_never_buries_an_urgent_read() {
    let mut list: Vec<CookedAsset> = (0..200)
        .map(|i| asset(&format!("area/a{i}"), "texture", &[i as u8; 64], &[]))
        .collect();
    list.push(textured("music/track", 4, 200));
    let mut w = world(&list);
    let limit = GROUP_JOBS_PER_WORKER * w.pool.workers();
    let track = AssetId::of("music/track");
    let _track = w.assets.request(&World::r("music/track"), Priority::Urgent);
    w.settle();
    // Slow reads keep the workers busy, so the group's jobs stay queued.
    w.assets
        .set_read_delay(std::time::Duration::from_millis(20));
    let refs: Vec<AssetRef> = (0..200).map(|i| World::r(&format!("area/a{i}"))).collect();
    let group = LoadGroup::request(&mut w.assets, &refs, Priority::Background);
    step2(&mut w.pool, &mut w.assets);
    assert_eq!(group_jobs(&w), limit);
    assert_eq!(w.pool.pending(), limit);
    // Hold raises the group: its queued jobs are resubmitted as urgent, still within the limit.
    group.raise(&mut w.assets, Priority::Urgent);
    step2(&mut w.pool, &mut w.assets);
    assert!(w.pool.pending() <= limit);
    w.pool.record_starts();
    let music = w.assets.wish_list(Priority::Urgent);
    w.assets.set_wishes(music, vec![(track, 1)]);
    step2(&mut w.pool, &mut w.assets);
    let read = w.assets.slots[&track]
        .jobs
        .iter()
        .find(|(_, stage)| matches!(stage, Stage::Block { list: Some(_), .. }))
        .map(|(job, _)| *job)
        .unwrap();
    while w.assets.detail(track, 1).is_none() {
        assert!(group_jobs(&w) <= limit);
        w.pool.wait_for_results(1);
        step2(&mut w.pool, &mut w.assets);
    }
    // The urgent read started behind at most the group's jobs queued before it, not behind
    // the 200 reads and loads the group still had to do.
    let started = w.pool.started();
    let at = started.iter().position(|&j| j == read).unwrap();
    assert!(at <= limit, "the read started after {at} other jobs");
    assert!(group.progress(&w.assets).0 < 100);
    while group.progress(&w.assets).0 < 200 {
        assert!(group_jobs(&w) <= limit);
        w.pool.wait_for_results(1);
        step2(&mut w.pool, &mut w.assets);
    }
    assert_eq!(group_jobs(&w), 0);
}

// req: ENG-ASSET-028
#[test]
fn step_2_applies_results_only_within_its_slice() {
    let mut w = world(&[asset("textures/wood", "texture", b"wood", &[])]);
    let _h = w
        .assets
        .request(&World::r("textures/wood"), Priority::Urgent);
    step2(&mut w.pool, &mut w.assets);
    w.pool.wait_for_results(1);
    // An exhausted slice applies nothing; the result waits for the next frame.
    step2_sliced(&mut w.pool, &mut w.assets, || false);
    assert_eq!(w.pool.pending(), 1);
    assert_eq!(w.state("textures/wood"), AssetState::Loading);
    w.settle();
    assert_eq!(w.state("textures/wood"), AssetState::Ready);
}

fn corrupt_block(path: &std::path::Path, name: &str) {
    let block = Package::open(path)
        .unwrap()
        .entry(AssetId::of(name))
        .unwrap()
        .parts[0]
        .blocks[0];
    let mut bytes = std::fs::read(path).unwrap();
    bytes[block.offset as usize + 2] ^= 0xff;
    std::fs::write(path, bytes).unwrap();
}

fn world_from(dir: Dir, path: &std::path::Path) -> World {
    let mut stack = PackageStack::new();
    stack.push(Package::open(path).unwrap());
    let stack = Arc::new(stack);
    let loads = Arc::new(AtomicUsize::new(0));
    World {
        assets: Assets::new(Arc::new(kinds(loads.clone())), stack.clone()),
        stack,
        pool: WorkerPool::with_logical_cores(4),
        _dir: dir,
        loads,
    }
}

// req: ENG-ASSET-017, ENG-ASSET-018
#[test]
fn a_corrupt_dependency_with_a_placeholder_leaves_its_dependents_ready() {
    let dir = Dir::new();
    let path = dir.0.join("base.pak");
    let mut list = vec![
        asset("meshes/crate", "texture", b"mesh", &["materials/wood"]),
        asset("materials/wood", "texture", b"material", &["textures/wood"]),
        asset("textures/wood", "texture", &[5; 10_000], &[]),
    ];
    list.extend((0..9).map(|i| asset(&format!("group/a{i}"), "texture", &[i; 100], &[])));
    write_package(&path, &list).unwrap();
    corrupt_block(&path, "textures/wood");
    let mut w = world_from(dir, &path);
    let _mesh = w
        .assets
        .request(&World::r("meshes/crate"), Priority::Urgent);
    w.settle();
    assert_eq!(w.state("materials/wood"), AssetState::Ready);
    assert_eq!(w.state("meshes/crate"), AssetState::Ready);
    // A group of 10 with the corrupt one: 10 of 10 finished, naming it.
    let mut names: Vec<AssetRef> = (0..9).map(|i| World::r(&format!("group/a{i}"))).collect();
    names.push(World::r("textures/wood"));
    let group = LoadGroup::request(&mut w.assets, &names, Priority::Urgent);
    w.settle();
    assert_eq!(group.progress(&w.assets), (10, 10));
    let failed = group.failures(&w.assets);
    assert_eq!(failed.len(), 1);
    assert!(
        failed[0].1.contains("textures/wood") && failed[0].2,
        "{failed:?}"
    );
}

// req: ENG-MOD-032
#[test]
fn an_asset_request_takes_one_table_lookup_with_200_mod_packages() {
    let dir = Dir::new();
    let base = dir.0.join("base.pak");
    write_package(&base, &[asset("a/shared", "collision", b"game", &[])]).unwrap();
    let mut stack = PackageStack::new();
    stack.push(Package::open(&base).unwrap());
    for i in 0..200 {
        let path = dir.0.join(format!("mod{i}.pak"));
        let own = format!("mods/m{i}");
        let shared = format!("mod {i}");
        write_package(
            &path,
            &[
                asset(&own, "collision", own.as_bytes(), &[]),
                asset("a/shared", "collision", shared.as_bytes(), &[]),
            ],
        )
        .unwrap();
        stack.push(Package::open(&path).unwrap());
    }
    let stack = Arc::new(stack);
    let loads = Arc::new(AtomicUsize::new(0));
    let mut w = World {
        _dir: dir,
        pool: WorkerPool::with_logical_cores(4),
        assets: Assets::new(Arc::new(kinds(loads.clone())), stack.clone()),
        stack,
        loads,
    };
    // The asset every package holds, and one only the bottom mod holds.
    let mut handles = Vec::new();
    for name in ["a/shared", "mods/m0"] {
        let before = w.stack.lookups();
        handles.push(w.assets.request(&World::r(name), Priority::Urgent));
        assert_eq!(w.stack.lookups() - before, 1, "{name}");
        w.settle();
        assert_eq!(w.state(name), AssetState::Ready, "{name}");
    }
    let value = w.assets.value(AssetId::of("a/shared")).unwrap();
    assert_eq!(value.downcast_ref::<Vec<u8>>().unwrap(), b"mod 199");
}
