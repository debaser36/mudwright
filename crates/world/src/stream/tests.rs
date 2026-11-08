use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use mudwright_assets::{
    AssetId, AssetKind, CookOutput, CookedAsset, KindId, KindRegistry as AssetKinds, Package,
    PackageStack, step2, write_package,
};
use mudwright_content::{KindRegistry, LogicRegistry, validate};
use mudwright_core::WorkerPool;

use super::*;
use crate::area::area_tables;
use crate::place::{NoBounds, register_world_kinds};

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-stream-{}-{}",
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

fn asset_kinds() -> AssetKinds {
    let mut kinds = AssetKinds::new();
    for (name, placeholder) in [("texture", true), ("collision", false)] {
        kinds.register(AssetKind {
            name: name.to_owned(),
            extensions: vec![name.to_owned()],
            cook_version: 1,
            settings: Default::default(),
            cook: Box::new(|_, _| Ok(CookOutput::default())),
            load: Some(Arc::new(|_, bytes| {
                Ok(Arc::new(bytes) as mudwright_assets::Value)
            })),
            placeholder,
        });
    }
    kinds
}

fn cooked(name: &str, kind: &str) -> CookedAsset {
    CookedAsset {
        id: AssetId::of(name),
        name: name.to_owned(),
        kind: KindId::of(kind),
        parts: vec![format!("bytes of {name}").into_bytes()],
        dependencies: Vec::new(),
        sub_assets: Vec::new(),
        file_level: true,
    }
}

struct Fixture {
    dir: Dir,
    pool: WorkerPool<Assets>,
    assets: Assets,
    stack: Arc<PackageStack>,
    world: World,
    places: Places,
    entries: BTreeMap<String, Checked>,
    streaming: Streaming,
    tables: BTreeMap<String, AreaTable>,
}

const ASSETS: [(&str, &str); 3] = [
    ("tex/shared", "texture"),
    ("col/rock", "collision"),
    ("tex/other", "texture"),
];

impl Fixture {
    fn new(places: &str) -> Self {
        let dir = Dir::new();
        let path = dir.0.join("base.pak");
        let list: Vec<CookedAsset> = ASSETS.iter().map(|(n, k)| cooked(n, k)).collect();
        write_package(&path, &list).unwrap();
        let mut stack = PackageStack::new();
        stack.push(Package::open(&path).unwrap());
        let stack = Arc::new(stack);
        let assets = Assets::new(Arc::new(asset_kinds()), stack.clone());
        let mut kinds = KindRegistry::with_engine_kinds();
        register_world_kinds(&mut kinds, Arc::new(NoBounds));
        let files = vec![
            (
                "r.toml".to_owned(),
                "[[region]]\nid = \"vale\"\n\n[[region]]\nid = \"cave\"\n".to_owned(),
            ),
            ("p.toml".to_owned(), places.to_owned()),
        ];
        let v = validate(&files, &kinds, &LogicRegistry::new());
        assert!(v.errors.is_empty(), "{:?}", v.errors);
        let tables = area_tables(v.entries.values(), &NoBounds);
        let table = tables.get("vale").cloned().unwrap_or_default();
        let active = table.areas.keys().cloned().collect();
        let entries: BTreeMap<String, Checked> = v
            .entries
            .into_iter()
            .filter(|((k, _), _)| k == "place")
            .map(|((_, id), c)| (id, c))
            .collect();
        let places: Places = Arc::new(entries.clone());
        let mut world = World::new();
        register_components(&mut world);
        world.end_startup();
        Self {
            dir,
            pool: WorkerPool::with_logical_cores(4),
            assets,
            stack,
            world,
            places,
            entries,
            streaming: Streaming::new(table, active),
            tables,
        }
    }

    fn update(&mut self, x: f32) {
        self.streaming.update(
            Vec3::new(x, 0.0, 0.0),
            &mut self.assets,
            &mut self.pool,
            &self.places,
        );
    }

    /// Loads assets until nothing is pending, then runs the streaming step without a limit.
    fn settle(&mut self) {
        for _ in 0..10_000 {
            step2(&mut self.pool, &mut self.assets);
            if self.pool.pending() == 0 {
                step2(&mut self.pool, &mut self.assets);
                if self.pool.pending() == 0 {
                    break;
                }
            }
            self.pool.wait_for_results(1);
        }
        self.streaming
            .step(&mut self.world, &self.assets, Slice::Unlimited);
    }

    fn bytes_read(&self) -> u64 {
        self.stack.package(0).unwrap().bytes_read()
    }

    fn stage(&self, area: &str) -> Option<AreaStage> {
        self.streaming.stage(area)
    }
}

fn place(id: &str, x: f32, extra: &str, entities: &str, asset: &str) -> String {
    format!(
        "[[place]]\nid = \"{id}\"\nregion = \"vale\"\n{extra}scenery = [{{ position = [{x}, 0, 0], asset = \"{asset}\" }}]\nentities = [{entities}]\n\n"
    )
}

// req: ENG-WORLD-009
#[test]
fn an_area_starts_loading_within_one_update_of_its_load_distance() {
    let mut f = Fixture::new(
        &[
            place("cellar", 0.0, "load_distance = 40\n", "", "tex/other"),
            place("hill", 0.0, "", "", "tex/shared"),
        ]
        .concat(),
    );
    let mut entered: BTreeMap<&str, f32> = BTreeMap::new();
    // Approaching from 400 m in 5 m steps, one update each.
    for step in 0..=80 {
        let x = 400.0 - step as f32 * 5.0;
        f.update(x);
        for (area, load) in [("cellar", 40.0), ("hill", 300.0)] {
            let inside = x <= load;
            assert_eq!(f.stage(area).is_some(), inside, "{area} at {x} m");
            if inside {
                entered.entry(area).or_insert(x);
            }
        }
    }
    assert_eq!(entered, BTreeMap::from([("cellar", 40.0), ("hill", 300.0)]));
}

// req: ENG-WORLD-010
#[test]
fn an_always_loaded_area_stays_while_the_player_crosses_the_region() {
    let mut f = Fixture::new(&place(
        "sky",
        0.0,
        "always_loaded = true\n",
        "",
        "tex/other",
    ));
    f.update(-3999.0);
    f.settle();
    assert_eq!(
        f.stage("sky"),
        Some(AreaStage::Loaded),
        "loaded with no tick run"
    );
    for x in (-3999..=3999).step_by(100) {
        f.update(x as f32);
        f.settle();
        assert_eq!(f.stage("sky"), Some(AreaStage::Loaded));
    }
}

// req: ENG-WORLD-018
#[test]
fn walking_back_and_forth_across_the_load_distance_loads_once() {
    let mut f = Fixture::new(&place(
        "farm",
        0.0,
        "load_distance = 100\n",
        "",
        "tex/other",
    ));
    f.update(95.0);
    f.settle();
    let read = f.bytes_read();
    assert!(read > 0);
    // 60 s of walking ±10 m across the load distance, an update every 0.25 s.
    for i in 0..240 {
        let x = if (i / 8) % 2 == 0 { 110.0 } else { 90.0 };
        f.update(x);
        f.settle();
        assert_eq!(f.stage("farm"), Some(AreaStage::Loaded), "update {i}");
    }
    assert_eq!(f.bytes_read(), read, "no second read");
}

// req: ENG-WORLD-019
#[test]
fn crossing_between_two_areas_reads_a_shared_texture_once() {
    let mut f = Fixture::new(
        &[
            place("west", 0.0, "load_distance = 60\n", "", "tex/shared"),
            place("east", 100.0, "load_distance = 60\n", "", "tex/shared"),
        ]
        .concat(),
    );
    f.update(0.0);
    f.settle();
    let read = f.bytes_read();
    for x in (0..=100).step_by(5) {
        f.update(x as f32);
        f.settle();
    }
    assert_eq!(f.stage("west"), None);
    assert_eq!(f.stage("east"), Some(AreaStage::Loaded));
    assert_eq!(f.bytes_read(), read, "the texture stayed loaded");
}

const CRATES: &str = "{ id = \"a\", position = [1, 0, 0] }, { id = \"b\", position = [2, 0, 0] }";

// req: ENG-WORLD-023, ENG-ARCH-017
#[test]
fn a_destroyed_entity_doesnt_spawn_again_and_resolves_as_gone() {
    let mut f = Fixture::new(&place(
        "yard",
        0.0,
        "load_distance = 50\n",
        CRATES,
        "tex/other",
    ));
    f.update(0.0);
    f.settle();
    let a = placed_id("yard", "a");
    let b = placed_id("yard", "b");
    assert!(matches!(f.streaming.resolve(a), Resolved::Live(_)));
    f.streaming.destroy(&mut f.world, a);
    assert_eq!(f.streaming.resolve(a), Resolved::Gone);
    f.update(500.0);
    f.settle();
    assert_eq!(f.stage("yard"), None);
    // New entities reuse the runtime slots; nothing resolves to them.
    let strangers: Vec<Entity> = (0..4).map(|_| f.world.spawn()).collect();
    assert_eq!(f.streaming.resolve(b), Resolved::NotLoaded);
    assert_eq!(f.streaming.resolve(a), Resolved::Gone);
    f.update(0.0);
    f.settle();
    assert_eq!(f.streaming.live_in("yard"), [b]);
    assert_eq!(f.streaming.resolve(a), Resolved::Gone);
    let Resolved::Live(e) = f.streaming.resolve(b) else {
        panic!("b is live");
    };
    assert!(!strangers.contains(&e));
    assert_eq!(f.world.get::<Persistent>(e).map(|p| p.0), Some(b));
    assert_eq!(f.world.entity_count(), 5);
}

// req: ENG-WORLD-024, ENG-WORLD-041
#[test]
fn an_unchanged_entity_spawned_during_play_is_stored_and_returns() {
    let mut f = Fixture::new(&place(
        "yard",
        0.0,
        "load_distance = 50\n",
        CRATES,
        "tex/other",
    ));
    f.update(0.0);
    f.settle();
    let dropped = 7;
    let t = Transform::from_translation(Vec3::new(3.0, 0.0, 0.0));
    f.streaming.spawn_at(&mut f.world, dropped, t);
    assert_eq!(
        f.streaming.holder(dropped),
        Some(Holder::Area("yard".to_owned()))
    );
    assert_eq!(f.world.entity_count(), 3);
    f.update(500.0);
    f.settle();
    assert_eq!(f.world.entity_count(), 0);
    assert!(matches!(
        f.streaming.state_of(dropped),
        Some(EntityState::Stored { .. })
    ));
    // The placed ones were unchanged, so they are pristine again.
    assert_eq!(f.streaming.state_of(placed_id("yard", "a")), None);
    f.update(0.0);
    f.settle();
    assert_eq!(f.world.entity_count(), 3);
    assert!(matches!(f.streaming.resolve(dropped), Resolved::Live(_)));
    // Exactly one state each.
    for id in [dropped, placed_id("yard", "a"), placed_id("yard", "b")] {
        assert!(matches!(
            f.streaming.state_of(id),
            Some(EntityState::Live(_))
        ));
    }
}

fn many(n: usize) -> String {
    (0..n)
        .map(|i| {
            format!(
                "{{ id = \"e{i}\", position = [{}, 0, {}] }}",
                i % 70,
                i / 70
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

// req: ENG-WORLD-025
#[test]
fn a_large_area_spawns_in_slices_or_in_one_pass_in_hold() {
    let content = place(
        "town",
        0.0,
        "load_distance = 200\n",
        &many(5000),
        "tex/other",
    );
    let mut f = Fixture::new(&content);
    f.update(0.0);
    for _ in 0..1000 {
        step2(&mut f.pool, &mut f.assets);
        if f.pool.pending() == 0 {
            break;
        }
        f.pool.wait_for_results(1);
    }
    step2(&mut f.pool, &mut f.assets);
    let mut frames = 0;
    while f.stage("town") != Some(AreaStage::Loaded) {
        let start = Instant::now();
        f.streaming.step(
            &mut f.world,
            &f.assets,
            Slice::Budget(Duration::from_millis(1)),
        );
        assert!(start.elapsed() < Duration::from_millis(16), "a hitch");
        frames += 1;
        assert!(frames < 10_000);
    }
    assert!(frames > 1, "spawned over several frames");
    assert_eq!(f.world.entity_count(), 5000);
    // In Hold, one pass.
    let mut g = Fixture::new(&content);
    g.update(0.0);
    g.settle();
    assert_eq!(g.stage("town"), Some(AreaStage::Loaded));
    assert_eq!(g.world.entity_count(), 5000);
}

// req: ENG-WORLD-036
#[test]
fn an_area_left_mid_load_or_mid_spawn_stops_and_one_wanted_while_unloading_reloads() {
    let content = place("town", 0.0, "load_distance = 50\n", &many(300), "tex/other");
    // Left during its load: the group drops, nothing spawns.
    let mut f = Fixture::new(&content);
    f.update(0.0);
    assert_eq!(f.stage("town"), Some(AreaStage::Loading));
    f.update(500.0);
    f.settle();
    assert_eq!(f.stage("town"), None);
    assert_eq!(f.world.entity_count(), 0);
    // Left during a slice: what spawned unloads.
    let mut f = Fixture::new(&content);
    f.update(0.0);
    for _ in 0..1000 {
        step2(&mut f.pool, &mut f.assets);
        if f.pool.pending() == 0 {
            break;
        }
        f.pool.wait_for_results(1);
    }
    step2(&mut f.pool, &mut f.assets);
    f.streaming
        .step(&mut f.world, &f.assets, Slice::Budget(Duration::ZERO));
    f.streaming.step(
        &mut f.world,
        &f.assets,
        Slice::Budget(Duration::from_micros(50)),
    );
    assert_eq!(f.stage("town"), Some(AreaStage::Spawning));
    f.update(500.0);
    f.settle();
    assert_eq!(f.stage("town"), None);
    assert_eq!(f.world.entity_count(), 0);
    // Wanted again during unloading: it ends loaded with each entity once.
    let mut f = Fixture::new(&content);
    f.update(0.0);
    f.settle();
    f.update(500.0);
    f.streaming
        .step(&mut f.world, &f.assets, Slice::Budget(Duration::ZERO));
    assert_eq!(f.stage("town"), Some(AreaStage::Unloading));
    f.update(0.0);
    // One frame finishes unloading, the next spawns it again.
    f.settle();
    f.settle();
    assert_eq!(f.stage("town"), Some(AreaStage::Loaded));
    assert_eq!(f.world.entity_count(), 300);
    let mut ids: Vec<u64> = f.streaming.live_in("town");
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 300);
}

/// Flips one byte of an asset's stored block in place, so the open package reads it.
fn flip(f: &Fixture, name: &str) {
    use std::io::{Read, Seek, SeekFrom, Write};
    let package = f.stack.package(0).unwrap();
    let block = package.entry(AssetId::of(name)).unwrap().parts[0].blocks[0];
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(f.dir.0.join("base.pak"))
        .unwrap();
    let at = block.offset + 2;
    file.seek(SeekFrom::Start(at)).unwrap();
    let mut b = [0u8];
    file.read_exact(&mut b).unwrap();
    file.seek(SeekFrom::Start(at)).unwrap();
    file.write_all(&[b[0] ^ 0xff]).unwrap();
}

// req: ENG-WORLD-037
#[test]
fn a_failed_area_loads_again_once_required_reading_its_assets_afresh() {
    let content = place("ruin", 0.0, "load_distance = 100\n", "", "col/rock");
    // Restored before it is required: it loads, and nothing fails.
    let mut f = Fixture::new(&content);
    flip(&f, "col/rock");
    f.update(90.0);
    f.settle();
    assert_eq!(f.stage("ruin"), Some(AreaStage::Failed));
    assert!(
        f.streaming.take_load_failures().is_empty(),
        "wanted, not required"
    );
    assert!(f.streaming.surroundings_loaded());
    flip(&f, "col/rock");
    f.update(50.0);
    f.settle();
    assert_eq!(f.stage("ruin"), Some(AreaStage::Loaded));
    assert!(f.streaming.take_load_failures().is_empty());
    // Left corrupted: becoming required is a load failure.
    let mut f = Fixture::new(&content);
    flip(&f, "col/rock");
    f.update(90.0);
    f.settle();
    f.update(50.0);
    f.settle();
    let failures = f.streaming.take_load_failures();
    assert_eq!(failures.len(), 1);
    assert!(failures[0].contains("`ruin`"), "{}", failures[0]);
}

// req: ENG-WORLD-034
#[test]
fn an_area_that_isnt_required_yet_doesnt_hold_the_player() {
    let mut f = Fixture::new(&place(
        "farm",
        0.0,
        "load_distance = 100\n",
        "",
        "tex/other",
    ));
    // 1 m further out than load distance minus lead, with the area still loading.
    f.update(100.0 - crate::area::LEAD + 1.0);
    assert_eq!(f.stage("farm"), Some(AreaStage::Loading));
    assert!(f.streaming.surroundings_loaded());
    // At load distance minus lead, it is required and missing.
    f.update(100.0 - crate::area::LEAD);
    assert!(!f.streaming.surroundings_loaded());
    f.settle();
    assert!(f.streaming.surroundings_loaded());
}

use crate::holder::Holder;

fn walk(f: &mut Fixture, npc: u64, x: f32) {
    let Resolved::Live(e) = f.streaming.resolve(npc) else {
        panic!("{npc} isn't live");
    };
    let t = Transform::from_translation(Vec3::new(x, 0.0, 0.0));
    f.world.teleport(e, t);
}

/// Spawns an NPC during play; `area` is the holder the rules give it there.
fn npc_at(f: &mut Fixture, id: u64, area: &str, x: f32) {
    let t = Transform::from_translation(Vec3::new(x, 0.0, 0.0));
    f.streaming.spawn_at(&mut f.world, id, t);
    assert_eq!(f.streaming.holder(id), Some(Holder::Area(area.to_owned())));
}

fn held(f: &Fixture, id: u64) -> Option<Holder> {
    f.streaming.holder(id)
}

fn area(name: &str) -> Option<Holder> {
    Some(Holder::Area(name.to_owned()))
}

// req: ENG-WORLD-027
#[test]
fn the_holder_of_a_moving_entity_is_the_nearest_loaded_area() {
    let content = [
        place("west", 0.0, "", "", "tex/other"),
        place("east", 100.0, "", "", "tex/other"),
        place("cottage", 200.0, "load_distance = 10\n", "", "tex/other"),
        place("b_meadow", 500.0, "", "", "tex/other"),
        place("a_meadow", 500.0, "", "", "tex/other"),
        place("sky", 0.0, "always_loaded = true\n", "", "tex/other"),
    ]
    .concat();
    let mut f = Fixture::new(&content);
    f.update(50.0);
    f.settle();
    npc_at(&mut f, 1, "west", 0.0);
    assert_eq!(held(&f, 1), area("west"));
    // Walking across the gap: the holder changes, and the NPC is present throughout.
    for x in (0..=100).step_by(10) {
        walk(&mut f, 1, x as f32);
        f.streaming.check_holders(&mut f.world);
        assert!(
            matches!(f.streaming.resolve(1), Resolved::Live(_)),
            "at {x} m"
        );
    }
    assert_eq!(held(&f, 1), area("east"));
    // Past an unloaded cottage: the holder stays.
    walk(&mut f, 1, 200.0);
    f.streaming.check_holders(&mut f.world);
    assert_eq!(f.stage("cottage"), None);
    assert_eq!(held(&f, 1), area("east"));
    // Inside two overlapping areas, neither its holder: the first entry ID, every run.
    f.update(450.0);
    f.settle();
    for _ in 0..3 {
        walk(&mut f, 1, 300.0);
        f.streaming.check_holders(&mut f.world);
        walk(&mut f, 1, 500.0);
        f.streaming.check_holders(&mut f.world);
        assert_eq!(held(&f, 1), area("a_meadow"));
    }
    assert_ne!(held(&f, 1), area("sky"), "never an always-loaded area");
}

// req: ENG-WORLD-027
#[test]
fn an_area_still_loading_or_failed_takes_no_entity() {
    let content = [
        place("west", 0.0, "", "", "tex/other"),
        place("ruin", 100.0, "load_distance = 60\n", "", "col/rock"),
        place("camp", 0.0, "load_distance = 30\n", "", "tex/shared"),
    ]
    .concat();
    let mut f = Fixture::new(&content);
    flip(&f, "col/rock");
    f.update(70.0);
    f.settle();
    assert_eq!(f.stage("ruin"), Some(AreaStage::Failed));
    npc_at(&mut f, 1, "west", 70.0);
    walk(&mut f, 1, 100.0);
    f.streaming.check_holders(&mut f.world);
    assert_eq!(held(&f, 1), area("west"), "not the failed area");
    // An area still loading takes nothing either.
    f.update(0.0);
    assert_eq!(f.stage("camp"), Some(AreaStage::Loading));
    walk(&mut f, 1, 0.0);
    f.streaming.check_holders(&mut f.world);
    assert_eq!(held(&f, 1), area("west"));
}

// req: ENG-WORLD-028
#[test]
fn an_entity_whose_holder_unloads_returns_where_it_stood() {
    let mut f = Fixture::new(&place("yard", 0.0, "load_distance = 50\n", "", "tex/other"));
    f.update(0.0);
    f.settle();
    npc_at(&mut f, 1, "yard", 0.0);
    walk(&mut f, 1, 7.5);
    f.update(500.0);
    f.settle();
    assert_eq!(f.streaming.resolve(1), Resolved::NotLoaded);
    f.update(0.0);
    f.settle();
    let Resolved::Live(e) = f.streaming.resolve(1) else {
        panic!("not live");
    };
    assert_eq!(f.world.get::<Transform>(e).unwrap().translation.x, 7.5);
}

// req: ENG-WORLD-029
#[test]
fn a_stored_entity_moved_to_a_loaded_area_spawns_there_next_step() {
    let content = [
        place("yard", 0.0, "load_distance = 50\n", "", "tex/other"),
        place("mill", 1000.0, "load_distance = 50\n", "", "tex/other"),
    ]
    .concat();
    let mut f = Fixture::new(&content);
    f.update(1000.0);
    f.settle();
    f.streaming
        .store(1, "yard", Transform::from_translation(Vec3::ZERO));
    assert!(matches!(
        f.streaming.state_of(1),
        Some(EntityState::Stored { .. })
    ));
    let target = Transform::from_translation(Vec3::new(1010.0, 0.0, 0.0));
    f.streaming.move_stored(1, "mill", target);
    f.streaming.step(
        &mut f.world,
        &f.assets,
        Slice::Budget(Duration::from_millis(1)),
    );
    let Resolved::Live(e) = f.streaming.resolve(1) else {
        panic!("not spawned");
    };
    assert_eq!(f.world.get::<Transform>(e).unwrap().translation.x, 1010.0);
    assert_eq!(held(&f, 1), area("mill"));
}

// req: ENG-WORLD-030
#[test]
fn a_carried_entity_follows_its_carrier_and_isnt_stored() {
    let content = [
        place(
            "shop",
            0.0,
            "load_distance = 50\n",
            "{ id = \"lamp\", position = [1, 0, 0] }",
            "tex/other",
        ),
        place("road", 500.0, "load_distance = 50\n", "", "tex/other"),
    ]
    .concat();
    let mut f = Fixture::new(&content);
    f.update(0.0);
    f.settle();
    let player = f
        .streaming
        .spawn_player(&mut f.world, 99, Transform::IDENTITY);
    let lamp = placed_id("shop", "lamp");
    f.streaming.carry(&mut f.world, lamp, 99);
    assert_eq!(held(&f, lamp), Some(Holder::Carried(99)));
    f.world.teleport(
        player,
        Transform::from_translation(Vec3::new(500.0, 0.0, 0.0)),
    );
    f.update(500.0);
    f.settle();
    assert_eq!(f.stage("shop"), None);
    assert!(
        matches!(f.streaming.resolve(lamp), Resolved::Live(_)),
        "it stayed with the player"
    );
    assert_eq!(held(&f, 99), Some(Holder::Player));
    // Coming back, the shop doesn't spawn it again.
    f.update(0.0);
    f.settle();
    assert_eq!(f.streaming.live_in("shop"), Vec::<u64>::new());
    assert_eq!(f.world.entity_count(), 2);
}

// req: ENG-WORLD-039
#[test]
fn an_entity_with_no_loaded_area_is_held_by_the_region_near_the_focus() {
    let mut f = Fixture::new(&place(
        "village",
        0.0,
        "load_distance = 100\n",
        "",
        "tex/other",
    ));
    f.update(0.0);
    f.settle();
    npc_at(&mut f, 1, "village", 0.0);
    // The NPC follows the player 500 m into the wilderness.
    for x in (0..=500).step_by(25) {
        walk(&mut f, 1, x as f32 + 2.0);
        f.update(x as f32);
        f.settle();
        f.streaming.check_holders(&mut f.world);
    }
    assert_eq!(f.stage("village"), None);
    assert_eq!(held(&f, 1), Some(Holder::Region));
    assert!(matches!(f.streaming.resolve(1), Resolved::Live(_)));
    // The player teleports away: the NPC is stored, held by the nearest area.
    f.update(3000.0);
    f.settle();
    match f.streaming.state_of(1) {
        Some(EntityState::Stored { holder, .. }) => assert_eq!(holder, "village"),
        other => panic!("{other:?}"),
    }
}

// req: ENG-WORLD-040
#[test]
fn holders_are_rechecked_just_before_an_area_unloads() {
    let content = [
        place("hut", 0.0, "load_distance = 50\n", "", "tex/other"),
        place("hall", 100.0, "load_distance = 200\n", "", "tex/other"),
    ]
    .concat();
    let mut f = Fixture::new(&content);
    f.update(10.0);
    f.settle();
    npc_at(&mut f, 1, "hut", 0.0);
    let Resolved::Live(before) = f.streaming.resolve(1) else {
        panic!()
    };
    // Moved next to the hall in the tick before the hut unloads; no periodic check ran.
    walk(&mut f, 1, 95.0);
    f.update(150.0);
    f.settle();
    assert_eq!(f.stage("hut"), None);
    assert_eq!(held(&f, 1), area("hall"));
    assert_eq!(
        f.streaming.resolve(1),
        Resolved::Live(before),
        "not despawned"
    );
}

const VARIANTS: &str = "[[place]]\nid = \"intact\"\nregion = \"vale\"\nload_distance = 100\nwhen = 'not vars.world.burned'\nscenery = [{ position = [0, 0, 0], asset = \"tex/other\" }]\nentities = [{ id = \"house\", position = [0, 0, 0] }]\n\n[[place]]\nid = \"ruins\"\nregion = \"vale\"\nload_distance = 100\nwhen = 'vars.world.burned'\nscenery = [{ position = [0, 0, 0], asset = \"tex/shared\" }]\nentities = [{ id = \"ashes\", position = [0, 0, 0] }]\n\n[[vars]]\nid = \"world\"\nvars = { burned = false }\n";

/// Evaluates the areas' real conditions against a world whose `vars.world.burned` is set.
fn holds(burned: bool) -> impl Fn(&mudwright_content::CompiledCondition) -> bool {
    let mut world = World::new();
    let mut vars = crate::effects::WorldVars::default();
    vars.0.insert(
        "vars.world.burned".to_owned(),
        mudwright_content::RunValue::Bool(burned),
    );
    world.insert_resource(vars);
    let fns = crate::effects::LogicFns::default();
    move |c| crate::effects::condition_holds(&world, &fns, c)
}

fn variants() -> Fixture {
    let mut f = Fixture::new(VARIANTS);
    f.streaming.check_conditions(&holds(false));
    f
}

// req: ENG-WORLD-020
#[test]
fn an_inactive_area_isnt_wanted_and_world_state_alone_changes_nothing() {
    let mut f = variants();
    f.update(0.0);
    f.settle();
    assert_eq!(f.stage("intact"), Some(AreaStage::Loaded));
    assert_eq!(
        f.stage("ruins"),
        None,
        "inactive, with the player inside its bounds"
    );
    // The variable flips, but nothing checks: walking away and back changes nothing.
    for x in [0.0, 500.0, 0.0] {
        f.update(x);
        f.settle();
        f.settle();
    }
    assert_eq!(f.stage("intact"), Some(AreaStage::Loaded));
    assert_eq!(f.stage("ruins"), None);
    // Entering the region or loading a world checks the conditions again.
    f.streaming.check_conditions(&holds(true));
    f.update(0.0);
    f.settle();
    f.settle();
    assert_eq!(
        (f.stage("intact"), f.stage("ruins")),
        (None, Some(AreaStage::Loaded))
    );
}

// req: ENG-WORLD-022
#[test]
fn the_refresh_effect_swaps_variants_without_drawing_both() {
    let mut f = variants();
    f.update(0.0);
    f.settle();
    f.streaming
        .refresh(&holds(true), &mut f.assets, &mut f.pool, &f.places);
    // The player waits in Hold: a required area is missing.
    assert!(!f.streaming.surroundings_loaded());
    let mut frames = 0;
    while !f.streaming.surroundings_loaded() {
        f.settle();
        let both =
            !f.streaming.live_in("intact").is_empty() && !f.streaming.live_in("ruins").is_empty();
        assert!(!both, "a frame with both");
        frames += 1;
        assert!(frames < 100);
    }
    assert_eq!(
        (f.stage("intact"), f.stage("ruins")),
        (None, Some(AreaStage::Loaded))
    );
    // Beyond both load distances, a refresh enters no Hold.
    let mut f = variants();
    f.update(1000.0);
    f.settle();
    f.streaming
        .refresh(&holds(true), &mut f.assets, &mut f.pool, &f.places);
    assert!(f.streaming.surroundings_loaded());
    assert_eq!((f.stage("intact"), f.stage("ruins")), (None, None));
}

use crate::bound::BoundCheck;

fn at(e: Entity, w: &World) -> Vec3 {
    w.get::<Transform>(e).unwrap().translation
}

// req: ENG-WORLD-005
#[test]
fn an_entity_that_leaves_the_bound_is_destroyed_for_good() {
    let mut f = Fixture::new(&place(
        "yard",
        0.0,
        "load_distance = 50\n",
        "{ id = \"coin\", position = [1, 0, 0] }",
        "tex/other",
    ));
    f.update(0.0);
    f.settle();
    let player = f
        .streaming
        .spawn_player(&mut f.world, 99, Transform::IDENTITY);
    let coin = placed_id("yard", "coin");
    let Resolved::Live(e) = f.streaming.resolve(coin) else {
        panic!()
    };
    f.world
        .teleport(e, Transform::from_translation(Vec3::new(1.0, -4001.0, 0.0)));
    let mut bound = BoundCheck::new();
    let warnings = bound.check(&mut f.world, &mut f.streaming, player);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains(&format!("{coin:#x}")));
    assert_eq!(f.streaming.resolve(coin), Resolved::Gone);
    f.update(500.0);
    f.settle();
    f.update(0.0);
    f.settle();
    assert!(f.streaming.live_in("yard").is_empty(), "it doesn't return");
}

// req: ENG-WORLD-004
#[test]
fn a_player_who_leaves_the_bound_returns_to_the_last_safe_position() {
    let mut f = Fixture::new(&place(
        "yard",
        0.0,
        "load_distance = 50\n",
        "{ id = \"horse\", position = [2, 0, 0] }",
        "tex/other",
    ));
    f.update(0.0);
    f.settle();
    let player = f
        .streaming
        .spawn_player(&mut f.world, 99, Transform::IDENTITY);
    let mut bound = BoundCheck::new();
    let fall = |f: &mut Fixture, e: Entity| {
        let p = at(e, &f.world);
        f.world
            .teleport(e, Transform::from_translation(Vec3::new(p.x, -4100.0, p.z)));
    };
    // The last on-ground sample.
    bound.sample(Vec3::new(5.0, 0.0, 3.0), true);
    bound.sample(Vec3::new(6.0, 20.0, 3.0), false);
    fall(&mut f, player);
    let warnings = bound.check(&mut f.world, &mut f.streaming, player);
    assert_eq!(warnings.len(), 1);
    assert!(at(player, &f.world).distance(Vec3::new(5.0, 0.0, 3.0)) < 1.0);
    // Right after a teleport: the arrival position.
    bound.arrived(Vec3::new(-30.0, 2.0, 7.0));
    fall(&mut f, player);
    bound.check(&mut f.world, &mut f.streaming, player);
    assert!(at(player, &f.world).distance(Vec3::new(-30.0, 2.0, 7.0)) < 1.0);
    // A rider on a mount that falls through the world: detached and returned, and the
    // mount is gone.
    let horse = placed_id("yard", "horse");
    let Resolved::Live(mount) = f.streaming.resolve(horse) else {
        panic!()
    };
    f.world.attach(player, mount);
    fall(&mut f, mount);
    let warnings = bound.check(&mut f.world, &mut f.streaming, player);
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(f.world.is_alive(player) && f.world.parent(player).is_none());
    assert!(at(player, &f.world).distance(Vec3::new(-30.0, 2.0, 7.0)) < 1.0);
    assert_eq!(f.streaming.resolve(horse), Resolved::Gone);
    // A game hook that handles the case: the player stays where it puts them.
    bound.set_hook(Box::new(|world, e| {
        world.teleport(e, Transform::from_translation(Vec3::new(100.0, 0.0, 0.0)));
        true
    }));
    fall(&mut f, player);
    let warnings = bound.check(&mut f.world, &mut f.streaming, player);
    assert!(warnings.is_empty());
    assert_eq!(at(player, &f.world), Vec3::new(100.0, 0.0, 0.0));
}

use crate::regions::Regions;

const TWO_REGIONS: &str = r#"[[place]]
id = "town"
region = "vale"
load_distance = 100
scenery = [{ position = [0, 0, 0], asset = "tex/other" }]
entities = [
  { id = "gate", position = [50, 0, 0], transition = { region = "cave", target = "hall#entry" } },
  { id = "back", position = [-50, 0, 0], transition = { region = "cave", target = "deep#side" } },
  { id = "guard", position = [5, 0, 0] },
]

[[place]]
id = "hall"
region = "cave"
load_distance = 100
scenery = [{ position = [1000, 0, 0], asset = "tex/shared" }]
entities = [
  { id = "entry", position = [1000, 0, 0], transition = { region = "vale", target = "town#gate" } },
  { id = "bat", position = [1010, 0, 0] },
]

[[place]]
id = "deep"
region = "cave"
load_distance = 100
scenery = [{ position = [3000, 0, 0], asset = "col/rock" }]
entities = [{ id = "side", position = [3000, 0, 0] }]
"#;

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

fn region_update(f: &mut Fixture, r: &mut Regions, x: f32) {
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

fn all_active(t: &AreaTable) -> BTreeSet<String> {
    t.areas.keys().cloned().collect()
}

// req: ENG-WORLD-001
#[test]
fn after_each_crossing_everything_loaded_belongs_to_the_target_region() {
    let mut f = Fixture::new(TWO_REGIONS);
    let mut r = Regions::new(f.tables.clone(), "vale");
    region_update(&mut f, &mut r, 40.0);
    let player = r.streaming_mut().spawn_player(
        &mut f.world,
        99,
        Transform::from_translation(Vec3::new(40.0, 0.0, 0.0)),
    );
    let guard = placed_id("town", "guard");
    r.streaming_mut().carry(&mut f.world, guard, 99);
    for crossing in 0..20 {
        let point = r
            .streaming()
            .table()
            .transitions
            .iter()
            .find(|t| t.entity.ends_with("#gate") || t.entity.ends_with("#entry"))
            .cloned()
            .unwrap();
        let arrival = r.cross(
            &point,
            &mut f.world,
            &mut f.assets,
            &mut f.pool,
            &f.places,
            &all_active,
        );
        assert_eq!(
            f.world.get::<Transform>(player).unwrap().translation,
            arrival
        );
        // Hold until the surroundings are loaded.
        let mut frames = 0;
        while !r.streaming().surroundings_loaded() {
            region_update(&mut f, &mut r, arrival.x);
            frames += 1;
            assert!(frames < 100);
        }
        let region = r.region().to_owned();
        let table = &f.tables[&region];
        for area in r.streaming().in_load_set() {
            assert!(
                table.areas.contains_key(&area),
                "crossing {crossing}: `{area}` of another region"
            );
        }
        let own: BTreeSet<u64> = f
            .entries
            .values()
            .filter(|c| c.entry.fields.get("region").and_then(Value::as_str) == Some(&region))
            .flat_map(|c| placed_entities(c).into_iter().map(|p| p.id))
            .collect();
        for (_, p) in f.world.query::<(Entity, &Persistent)>() {
            assert!(
                own.contains(&p.0) || p.0 == 99 || p.0 == guard,
                "crossing {crossing}: {:#x}",
                p.0
            );
        }
        assert!(
            matches!(r.streaming().resolve(guard), Resolved::Live(_)),
            "carried along"
        );
    }
}

// req: ENG-WORLD-003
#[test]
fn approaching_a_transition_point_prefetches_the_far_side_without_spawning() {
    let mut f = Fixture::new(TWO_REGIONS);
    let mut r = Regions::new(f.tables.clone(), "vale");
    region_update(&mut f, &mut r, 200.0);
    assert!(r.prefetching().is_none());
    let read = f.bytes_read();
    // 10 m from the gate and 60 m from the other point: only the nearer is prefetched.
    region_update(&mut f, &mut r, 40.0);
    assert_eq!(
        r.prefetching().map(|p| p.entity.as_str()),
        Some("town#gate")
    );
    assert!(f.bytes_read() > read, "the far side's assets were read");
    assert!(f.assets.is_loaded(AssetId::of("tex/shared")));
    assert!(!f.assets.is_loaded(AssetId::of("col/rock")));
    let cave: BTreeSet<u64> = ["entry", "bat"]
        .iter()
        .map(|n| placed_id("hall", n))
        .collect();
    assert!(
        f.world
            .query::<(Entity, &Persistent)>()
            .all(|(_, p)| !cave.contains(&p.0))
    );
    // Crossing with the prefetch complete: the target is required and ready at once.
    let point = r.prefetching().cloned().unwrap();
    let before = f.bytes_read();
    r.cross(
        &point,
        &mut f.world,
        &mut f.assets,
        &mut f.pool,
        &f.places,
        &all_active,
    );
    load_assets(&mut f);
    r.streaming_mut()
        .step(&mut f.world, &f.assets, Slice::Unlimited);
    assert!(r.streaming().surroundings_loaded());
    assert_eq!(f.bytes_read(), before, "nothing read again");
}

// req: ENG-WORLD-042
#[test]
fn turning_back_releases_the_prefetch() {
    let mut f = Fixture::new(TWO_REGIONS);
    let mut r = Regions::new(f.tables.clone(), "vale");
    region_update(&mut f, &mut r, 100.0);
    assert!(r.prefetching().is_some());
    assert!(f.assets.is_loaded(AssetId::of("tex/shared")));
    let loaded = f.assets.loaded_count();
    // Still within prefetch distance plus margin: kept.
    region_update(&mut f, &mut r, 165.0);
    assert!(r.prefetching().is_some());
    region_update(&mut f, &mut r, 171.0);
    assert!(r.prefetching().is_none());
    region_update(&mut f, &mut r, 171.0);
    assert!(
        f.assets.loaded_count() < loaded,
        "the far side's assets are released"
    );
    assert!(!f.assets.is_loaded(AssetId::of("tex/shared")));
    assert_eq!(r.region(), "vale", "no crossing");
}

/// The validated place and its area info from a new version of the content.
fn reloaded(content: &str, id: &str) -> (Checked, crate::area::AreaInfo) {
    let f = Fixture::new(content);
    let entry = f.entries[id].clone();
    let info = f.tables["vale"].areas[id].clone();
    (entry, info)
}

const CAMP: &str = "{ id = \"alive\", position = [1, 0, 0] }, { id = \"killed\", position = [2, 0, 0] }, { id = \"chest\", position = [3, 0, 0] }";

// req: ENG-WORLD-031
#[test]
fn reloading_a_place_applies_changed_components_and_keeps_other_state() {
    let content = place("camp", 0.0, "load_distance = 50\n", CAMP, "tex/other");
    let mut f = Fixture::new(&content);
    f.update(0.0);
    f.settle();
    let id = |n: &str| placed_id("camp", n);
    f.streaming.destroy(&mut f.world, id("killed"));
    let Resolved::Live(alive) = f.streaming.resolve(id("alive")) else {
        panic!()
    };
    // The live NPC has run-time state the file doesn't hold.
    f.world
        .teleport(alive, Transform::from_translation(Vec3::new(1.5, 0.0, 0.0)));
    // Move the chest in the file, and change the killed NPC's definition.
    let edited = content
        .replace(
            "{ id = \"chest\", position = [3, 0, 0] }",
            "{ id = \"chest\", position = [9, 0, 0] }",
        )
        .replace(
            "{ id = \"killed\", position = [2, 0, 0] }",
            "{ id = \"killed\", position = [2, 0, 5] }",
        );
    let (entry, info) = reloaded(&edited, "camp");
    let warnings = f.streaming.reload_place(&mut f.world, &entry, info);
    assert!(warnings.is_empty(), "{warnings:?}");
    let Resolved::Live(chest) = f.streaming.resolve(id("chest")) else {
        panic!()
    };
    assert_eq!(at(chest, &f.world).x, 9.0, "the new position shows");
    assert_eq!(
        at(alive, &f.world).x,
        1.5,
        "the live NPC's state is unchanged"
    );
    assert_eq!(
        f.streaming.resolve(id("killed")),
        Resolved::Gone,
        "it stays dead"
    );
    // Removing the live NPC's name despawns it with a warning; the killed one's name stays
    // in the destroyed record.
    let fewer = edited
        .replace("{ id = \"alive\", position = [1, 0, 0] }, ", "")
        .replace("{ id = \"killed\", position = [2, 0, 5] }, ", "");
    let (entry, info) = reloaded(&fewer, "camp");
    let warnings = f.streaming.reload_place(&mut f.world, &entry, info);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(!f.world.is_alive(alive));
    assert_eq!(f.streaming.resolve(id("killed")), Resolved::Gone);
    // A stored NPC whose name is removed: its stored state is dropped with a warning.
    let mut f = Fixture::new(&content);
    f.update(0.0);
    f.settle();
    let Resolved::Live(alive) = f.streaming.resolve(id("alive")) else {
        panic!()
    };
    f.world
        .teleport(alive, Transform::from_translation(Vec3::new(1.5, 0.0, 0.0)));
    f.update(500.0);
    f.settle();
    assert!(matches!(
        f.streaming.state_of(id("alive")),
        Some(EntityState::Stored { .. })
    ));
    let without = content.replace("{ id = \"alive\", position = [1, 0, 0] }, ", "");
    let (entry, info) = reloaded(&without, "camp");
    let warnings = f.streaming.reload_place(&mut f.world, &entry, info);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(f.streaming.state_of(id("alive")), None);
}

// req: ENG-WORLD-011
#[test]
fn overlapping_areas_load_independently() {
    let base = place(
        "village",
        0.0,
        "",
        "{ id = \"well\", position = [0, 0, 0] }",
        "tex/other",
    );
    let added = place(
        "village_extra",
        0.0,
        "",
        "{ id = \"stall\", position = [2, 0, 0] }",
        "tex/shared",
    );
    let mut f = Fixture::new(&[base.clone(), added].concat());
    f.update(0.0);
    f.settle();
    assert_eq!(
        f.streaming.live_in("village"),
        [placed_id("village", "well")]
    );
    assert_eq!(
        f.streaming.live_in("village_extra"),
        [placed_id("village_extra", "stall")]
    );
    // Without the added entry, only its entities are gone.
    let mut f = Fixture::new(&base);
    f.update(0.0);
    f.settle();
    assert_eq!(
        f.streaming.live_in("village"),
        [placed_id("village", "well")]
    );
    assert_eq!(f.world.entity_count(), 1);
}

// req: ENG-WORLD-015
#[test]
fn scenery_creates_no_entities() {
    let rocks: Vec<String> = (0..3000)
        .map(|i| {
            format!(
                "{{ position = [{}, 0, {}], asset = \"tex/other\" }}",
                i % 60,
                i / 60
            )
        })
        .collect();
    let content = format!(
        "[[place]]\nid = \"field\"\nregion = \"vale\"\nscenery = [{}]\nentities = [{{ id = \"scarecrow\", position = [0, 0, 0] }}]\n",
        rocks.join(", ")
    );
    let mut f = Fixture::new(&content);
    f.update(0.0);
    f.settle();
    assert_eq!(f.stage("field"), Some(AreaStage::Loaded));
    assert_eq!(f.world.entity_count(), 1, "only the scarecrow");
}

// req: ENG-WORLD-044
#[test]
fn a_run_time_spawn_exists_at_once_whether_or_not_its_assets_are_loaded() {
    let mut f = Fixture::new(&place("yard", 0.0, "load_distance = 50\n", "", "tex/other"));
    f.assets.set_read_delay(Duration::from_millis(500));
    f.update(0.0);
    // The area is still loading; the spawn exists in the simulation regardless.
    let e = f.streaming.spawn_at(
        &mut f.world,
        5,
        Transform::from_translation(Vec3::new(1.0, 0.0, 0.0)),
    );
    assert!(f.world.is_alive(e));
    assert_eq!(f.world.get::<Persistent>(e).map(|p| p.0), Some(5));
}

// req: ENG-WORLD-031
#[test]
fn reloading_an_unloaded_place_changes_only_what_changed() {
    let content = [
        place("camp", 0.0, "load_distance = 50\n", CAMP, "tex/other"),
        place(
            "shed",
            30.0,
            "load_distance = 50\n",
            "{ id = \"cart\", position = [30, 0, 0] }",
            "tex/other",
        ),
    ]
    .concat();
    let mut f = Fixture::new(&content);
    f.update(0.0);
    f.settle();
    let id = |p: &str, n: &str| placed_id(p, n);
    // The live NPC moves at run time; the shed's cart is moved into the camp.
    let Resolved::Live(alive) = f.streaming.resolve(id("camp", "alive")) else {
        panic!()
    };
    f.world
        .teleport(alive, Transform::from_translation(Vec3::new(1.5, 0.0, 0.0)));
    let Resolved::Live(cart) = f.streaming.resolve(id("shed", "cart")) else {
        panic!()
    };
    f.world
        .teleport(cart, Transform::from_translation(Vec3::new(2.0, 0.0, 0.0)));
    f.streaming.check_holders(&mut f.world);
    f.update(500.0);
    f.settle();
    // Only the chest moves in the file.
    let edited = content.replace(
        "{ id = \"chest\", position = [3, 0, 0] }",
        "{ id = \"chest\", position = [9, 0, 0] }",
    );
    let (entry, info) = reloaded(&edited, "camp");
    let warnings = f.streaming.reload_place(&mut f.world, &entry, info);
    assert!(warnings.is_empty(), "{warnings:?}");
    // The content store now serves the new entry.
    f.entries.insert("camp".to_owned(), entry);
    f.places = Arc::new(f.entries.clone());
    match f.streaming.state_of(id("camp", "alive")) {
        Some(EntityState::Stored { transform, .. }) => assert_eq!(transform.translation.x, 1.5),
        other => panic!("{other:?}"),
    }
    assert!(
        matches!(
            f.streaming.state_of(id("shed", "cart")),
            Some(EntityState::Stored { .. })
        ),
        "another place's entity held here is kept"
    );
    // The chest shows at its new position when the camp loads again.
    f.update(0.0);
    f.settle();
    let Resolved::Live(chest) = f.streaming.resolve(id("camp", "chest")) else {
        panic!()
    };
    assert_eq!(at(chest, &f.world).x, 9.0);
}

// req: ENG-WORLD-019
#[test]
fn one_update_requests_the_new_area_before_releasing_the_old() {
    let mut f = Fixture::new(
        &[
            place("west", 0.0, "load_distance = 60\n", "", "tex/shared"),
            place("east", 1000.0, "load_distance = 60\n", "", "tex/shared"),
        ]
        .concat(),
    );
    f.update(0.0);
    f.settle();
    let read = f.bytes_read();
    // A teleport: one update admits east and releases west.
    f.update(1000.0);
    f.settle();
    assert_eq!(
        (f.stage("west"), f.stage("east")),
        (None, Some(AreaStage::Loaded))
    );
    assert_eq!(f.bytes_read(), read, "the shared texture stayed loaded");
}

// req: ENG-WORLD-027
#[test]
fn a_tie_keeps_the_current_holder() {
    let meadow = |id: &str, from: f32, to: f32| {
        format!(
            "[[place]]\nid = \"{id}\"\nregion = \"vale\"\nscenery = [{{ position = [{from}, 0, 0] }}, {{ position = [{to}, 0, 0] }}]\n\n"
        )
    };
    let content = [
        meadow("b_meadow", 490.0, 530.0),
        meadow("a_meadow", 470.0, 510.0),
    ]
    .concat();
    let mut f = Fixture::new(&content);
    f.update(500.0);
    f.settle();
    // Inside b_meadow only: it holds the NPC.
    npc_at(&mut f, 1, "b_meadow", 520.0);
    // Inside both: a tie at 0, and the current holder stays, though a_meadow sorts first.
    walk(&mut f, 1, 500.0);
    f.streaming.check_holders(&mut f.world);
    assert_eq!(held(&f, 1), area("b_meadow"));
}
