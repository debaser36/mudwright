//! The streaming test fixture, shared by the world crate's tests.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use mudwright_assets::{
    AssetId, AssetKind, CookOutput, CookedAsset, KindId, KindRegistry as AssetKinds, Package,
    PackageStack, step2, write_package,
};
use mudwright_content::{KindRegistry, LogicRegistry, validate};
use mudwright_core::WorkerPool;

use crate::area::AreaTable;
use crate::area::area_tables;
use crate::place::{BoundsSource, NoBounds, register_world_kinds};
use crate::stream::*;
use mudwright_assets::Assets;
use mudwright_content::Checked;
use mudwright_core::math::Vec3;
use mudwright_ecs::World;
use std::collections::BTreeMap;

/// Counts the RAM the tests allocate, for the memory budgets they check (ENG-TER-022).
#[global_allocator]
static ALLOCATOR: mudwright_platform::CountingAllocator = mudwright_platform::CountingAllocator;

pub(crate) struct Dir(pub(crate) PathBuf);

impl Dir {
    pub(crate) fn new() -> Self {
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

/// A test asset kind whose value is its bytes.
fn test_kind(name: &str, placeholder: bool) -> AssetKind {
    AssetKind {
        name: name.to_owned(),
        extensions: vec![name.to_owned()],
        cook_version: 1,
        settings: Default::default(),
        cook: Box::new(|_, _| Ok(CookOutput::default())),
        load: Some(Arc::new(|_, bytes| {
            Ok(Arc::new(bytes) as mudwright_assets::Value)
        })),
        placeholder,
        adds_to: None,
    }
}

/// The test texture and collision kinds, with the world layer's terrain and animation clip
/// kinds.
pub(crate) fn asset_kinds() -> AssetKinds {
    let mut kinds = AssetKinds::new();
    for (name, placeholder) in [("texture", true), ("collision", false)] {
        kinds.register(test_kind(name, placeholder));
    }
    kinds.register(crate::terrain::terrain_kind());
    kinds.register(crate::animation::clip_kind());
    kinds
}

/// A cooked flat test terrain of `samples` per side at 1 m spacing, as the asset `name`.
pub(crate) fn terrain_asset(name: &str, samples: u32) -> CookedAsset {
    let terrain = mudwright_terrain::testkit::shaped(samples, 1.0, |_, _| 0.0);
    CookedAsset {
        parts: vec![terrain.to_bytes()],
        ..cooked(name, crate::terrain::TERRAIN_KIND)
    }
}

/// Render's texture, mesh, and material kinds, with the test collision kind.
pub(crate) fn render_kinds() -> AssetKinds {
    let mut kinds = AssetKinds::new();
    kinds.register(mudwright_render::texture_kind());
    kinds.register(mudwright_render::mesh_kind());
    kinds.register(mudwright_render::material_kind());
    kinds.register(test_kind("collision", false));
    kinds.register(crate::terrain::terrain_kind());
    kinds
}

/// The test texture kind, with physics' own collision kind.
pub(crate) fn physics_kinds() -> AssetKinds {
    let mut kinds = AssetKinds::new();
    kinds.register(test_kind("texture", true));
    kinds.register(mudwright_physics::collision_kind());
    kinds.register(crate::terrain::terrain_kind());
    kinds
}

/// What a fixture is built with besides its content.
struct Setup<'a> {
    /// Cooked assets that replace or join the fixture's own.
    extra: Vec<CookedAsset>,
    /// Render's asset kinds, with real meshes and textures.
    rendered: bool,
    /// Physics' collision kind.
    physical: bool,
    /// The cooker's knowledge of assets, for the area tables.
    source: &'a dyn BoundsSource,
}

pub(crate) fn cooked(name: &str, kind: &str) -> CookedAsset {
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

pub(crate) struct Fixture {
    pub(crate) dir: Dir,
    pub(crate) pool: WorkerPool<Assets>,
    pub(crate) assets: Assets,
    pub(crate) stack: Arc<PackageStack>,
    pub(crate) world: World,
    pub(crate) places: Places,
    pub(crate) entries: BTreeMap<String, Checked>,
    pub(crate) streaming: Streaming,
    pub(crate) tables: BTreeMap<String, AreaTable>,
    /// Every validated entry, by kind and ID.
    pub(crate) all: BTreeMap<(String, String), Checked>,
}

pub(crate) const ASSETS: [(&str, &str); 3] = [
    ("tex/shared", "texture"),
    ("col/rock", "collision"),
    ("tex/other", "texture"),
];

impl Fixture {
    pub(crate) fn new(places: &str) -> Self {
        Self::new_with(places, |_| {})
    }

    /// A fixture whose world also registers the test's components before startup ends.
    pub(crate) fn new_with(places: &str, register: impl FnOnce(&mut World)) -> Self {
        Self::new_full(places, register, &LogicRegistry::new())
    }

    /// A fixture whose content compiles against the test's query functions and effects.
    pub(crate) fn new_full(
        places: &str,
        register: impl FnOnce(&mut World),
        logic: &LogicRegistry,
    ) -> Self {
        Self::build(places, register, logic, None)
    }

    /// A fixture with render's asset kinds and scene: the entries' meshes and bodies are real
    /// meshes, the textures real textures, and the world has render-extract's resources.
    pub(crate) fn rendered(places: &str) -> Self {
        Self::rendered_with(places, Vec::new())
    }

    /// As [`Self::rendered`], with cooked assets that replace or join the fixture's own.
    pub(crate) fn rendered_with(places: &str, extra: Vec<CookedAsset>) -> Self {
        Self::build(places, |_| {}, &LogicRegistry::new(), Some(extra))
    }

    /// A fixture as [`Self::new`], whose package also holds `extra`.
    pub(crate) fn with_assets(places: &str, extra: Vec<CookedAsset>) -> Self {
        Self::build_with(
            places,
            |_| {},
            &LogicRegistry::new(),
            Setup {
                extra,
                rendered: false,
                physical: false,
                source: &NoBounds,
            },
        )
    }

    /// A fixture as [`Self::new_full`]; with `extra`, as [`Self::rendered_with`].
    pub(crate) fn build(
        places: &str,
        register: impl FnOnce(&mut World),
        logic: &LogicRegistry,
        extra: Option<Vec<CookedAsset>>,
    ) -> Self {
        let rendered = extra.is_some();
        Self::packaged(places, register, logic, extra.unwrap_or_default(), rendered)
    }

    /// A fixture whose package also holds `extra`; with `rendered`, over render's asset kinds
    /// and scene.
    pub(crate) fn packaged(
        places: &str,
        register: impl FnOnce(&mut World),
        logic: &LogicRegistry,
        extra: Vec<CookedAsset>,
        rendered: bool,
    ) -> Self {
        Self::build_with(
            places,
            register,
            logic,
            Setup {
                extra,
                rendered,
                physical: false,
                source: &NoBounds,
            },
        )
    }

    /// A fixture whose package also holds `extra`, whose collision kind is physics' own, and
    /// whose area tables come from what `source` says, as the cooker's would.
    pub(crate) fn physical(
        places: &str,
        register: impl FnOnce(&mut World),
        extra: Vec<CookedAsset>,
        source: &dyn BoundsSource,
    ) -> Self {
        Self::physical_full(places, register, &LogicRegistry::new(), extra, source)
    }

    /// As [`Self::physical`], with content that compiles against the test's query functions
    /// and effects.
    pub(crate) fn physical_full(
        places: &str,
        register: impl FnOnce(&mut World),
        logic: &LogicRegistry,
        extra: Vec<CookedAsset>,
        source: &dyn BoundsSource,
    ) -> Self {
        Self::build_with(
            places,
            register,
            logic,
            Setup {
                extra,
                rendered: false,
                physical: true,
                source,
            },
        )
    }

    fn build_with(
        places: &str,
        register: impl FnOnce(&mut World),
        logic: &LogicRegistry,
        setup: Setup<'_>,
    ) -> Self {
        let Setup {
            extra,
            rendered,
            physical,
            source,
        } = setup;
        let dir = Dir::new();
        let path = dir.0.join("base.pak");
        let cook = |n: &str, k: &str| match (rendered, k) {
            (true, "texture") => CookedAsset {
                parts: vec![mudwright_render::TextureData::placeholder().encode()],
                ..cooked(n, k)
            },
            (true, "mesh") => CookedAsset {
                parts: vec![mudwright_render::MeshData::placeholder().encode()],
                ..cooked(n, k)
            },
            _ => cooked(n, k),
        };
        let mut list: Vec<CookedAsset> = ASSETS.iter().map(|(n, k)| cook(n, k)).collect();
        // The meshes and bodies the test content's entries name, as textures.
        let mut named: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        for prefix in ["\"items/", "\"bodies/"] {
            for (i, _) in places.match_indices(prefix) {
                let rest = &places[i + 1..];
                if let Some(end) = rest.find('"') {
                    named.insert(&rest[..end]);
                }
            }
        }
        let kind = if rendered { "mesh" } else { "texture" };
        list.extend(named.into_iter().map(|n| cook(n, kind)));
        list.retain(|a| extra.iter().all(|x| x.id != a.id));
        list.extend(extra);
        write_package(&path, &list).unwrap();
        let mut stack = PackageStack::new();
        stack.push(Package::open(&path).unwrap());
        let stack = Arc::new(stack);
        let kinds = if rendered {
            render_kinds()
        } else if physical {
            physics_kinds()
        } else {
            asset_kinds()
        };
        let assets = Assets::new(Arc::new(kinds), stack.clone());
        let mut world = World::new();
        register_components(&mut world);
        if rendered {
            crate::extract::register_extract(&mut world);
        }
        register(&mut world);
        world.end_startup();
        let (v, definitions) = validated(&world, places, logic);
        let tables = area_tables(v.entries.values(), source);
        let table = tables.get("vale").cloned().unwrap_or_default();
        let active = table.areas.keys().cloned().collect();
        let all = v.entries.clone();
        let entries: BTreeMap<String, Checked> = v
            .entries
            .into_iter()
            .filter(|((k, _), _)| k == "place")
            .map(|((_, id), c)| (id, c))
            .collect();
        let places: Places = Arc::new(entries.clone());
        let mut streaming = Streaming::new(table, active);
        streaming.set_definitions(definitions);
        Self {
            dir,
            pool: WorkerPool::with_logical_cores(4),
            assets,
            stack,
            world,
            places,
            entries,
            streaming,
            tables,
            all,
        }
    }

    pub(crate) fn update(&mut self, x: f32) {
        self.streaming.update(
            Vec3::new(x, 0.0, 0.0),
            &mut self.assets,
            &mut self.pool,
            &self.places,
        );
    }

    /// Loads assets until nothing is pending, then runs the streaming step without a limit.
    pub(crate) fn settle(&mut self) {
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

    /// Builds the area tables again as the cooker does, with routes from `routes` and the
    /// default clock, and starts streaming over `vale`'s anew; returns the cooker's warnings.
    pub(crate) fn recook(&mut self, routes: &dyn crate::sim::RouteSource) -> Vec<String> {
        let cook = crate::sim::SimCook {
            clock: crate::clock::ClockSettings::default(),
            routes,
        };
        let (tables, warnings) = crate::area::area_tables_sim(self.all.values(), &NoBounds, &cook);
        let table = tables.get("vale").cloned().unwrap_or_default();
        let active = table.areas.keys().cloned().collect();
        let definitions = self.streaming.definitions().clone();
        self.streaming = Streaming::new(table, active);
        self.streaming.set_definitions(definitions);
        self.tables = tables;
        warnings
    }

    pub(crate) fn bytes_read(&self) -> u64 {
        self.stack.package(0).unwrap().bytes_read()
    }

    pub(crate) fn stage(&self, area: &str) -> Option<AreaStage> {
        self.streaming.stage(area)
    }
}

/// Validates test content in the regions `vale` and `cave`, with its definitions; content
/// with region entries of its own replaces those two. Text after a line `#!dlg`, a TOML
/// comment, is a dialogue file of its own.
pub(crate) fn validate_content(
    world: &World,
    places: &str,
    logic: &LogicRegistry,
) -> (
    mudwright_content::Validated,
    Arc<crate::define::Definitions>,
) {
    validate_with(world, places, logic, Arc::new(NoBounds))
}

/// As [`validate_content`], with what `source` knows of the assets.
pub(crate) fn validate_with(
    world: &World,
    places: &str,
    logic: &LogicRegistry,
    source: Arc<dyn BoundsSource>,
) -> (
    mudwright_content::Validated,
    Arc<crate::define::Definitions>,
) {
    let (kinds, entity_kinds) = content_kinds(world, source);
    let mut files = Vec::new();
    if !places.contains("[[region]]") {
        files.push((
            "r.toml".to_owned(),
            "[[region]]\nid = \"vale\"\n\n[[region]]\nid = \"cave\"\n".to_owned(),
        ));
    }
    match places.split_once("\n#!dlg\n") {
        Some((toml, dlg)) => {
            files.push(("p.toml".to_owned(), toml.to_owned()));
            files.push(("d.dlg".to_owned(), dlg.to_owned()));
        }
        None => files.push(("p.toml".to_owned(), places.to_owned())),
    }
    let v = validate(&files, &kinds, logic);
    let definitions = Arc::new(entity_kinds.definitions(v.entries.values()));
    (v, definitions)
}

/// The content kinds test content validates against, with the defining kinds of `world`'s
/// components.
pub(crate) fn content_kinds(
    world: &World,
    source: Arc<dyn BoundsSource>,
) -> (KindRegistry, crate::define::EntityKinds) {
    let mut kinds = KindRegistry::with_engine_kinds();
    register_world_kinds(&mut kinds, source);
    let entity_kinds = crate::define::EntityKinds::new(crate::define::ComponentTypes::of(world));
    entity_kinds.register(&mut kinds);
    (kinds, entity_kinds)
}

/// As [`validate_content`], for content that must be valid.
fn validated(
    world: &World,
    places: &str,
    logic: &LogicRegistry,
) -> (
    mudwright_content::Validated,
    Arc<crate::define::Definitions>,
) {
    let (v, definitions) = validate_content(world, places, logic);
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    (v, definitions)
}

/// Validates test content again, as a reload job does, giving every valid entry.
pub(crate) fn checked(world: &World, places: &str, logic: &LogicRegistry) -> Vec<Checked> {
    validated(world, places, logic)
        .0
        .entries
        .into_values()
        .collect()
}

/// Validates edited test content as a reload job does: its definitions, and the area table
/// of `vale` with the routine table, routes, and visitor lists rebuilt.
pub(crate) fn rebuilt(
    world: &World,
    places: &str,
    logic: &LogicRegistry,
) -> (Arc<crate::define::Definitions>, AreaTable) {
    rebuilt_from(world, places, logic, &NoBounds)
}

/// As [`rebuilt`], with the area table from what `source` says, as the cooker's would.
pub(crate) fn rebuilt_from(
    world: &World,
    places: &str,
    logic: &LogicRegistry,
    source: &dyn BoundsSource,
) -> (Arc<crate::define::Definitions>, AreaTable) {
    let (v, definitions) = validated(world, places, logic);
    let table = area_tables(v.entries.values(), source)
        .remove("vale")
        .unwrap_or_default();
    (definitions, table)
}

pub(crate) fn place(id: &str, x: f32, extra: &str, entities: &str, asset: &str) -> String {
    format!(
        "[[place]]\nid = \"{id}\"\nregion = \"vale\"\n{extra}scenery = [{{ position = [{x}, 0, 0], asset = \"{asset}\" }}]\nentities = [{entities}]\n\n"
    )
}

/// A logger that captures each thread's log lines, for tests that check warnings.
pub(crate) mod logs {
    use std::cell::RefCell;
    use std::sync::Once;

    use log::{Level, Log, Metadata, Record};

    struct Capture;

    thread_local! {
        static LINES: RefCell<Vec<(Level, String)>> = const { RefCell::new(Vec::new()) };
    }

    impl Log for Capture {
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }
        fn log(&self, record: &Record<'_>) {
            LINES.with(|l| {
                l.borrow_mut()
                    .push((record.level(), record.args().to_string()));
            });
        }
        fn flush(&self) {}
    }

    /// Installs the capturing logger, once per process, and clears this thread's lines.
    pub(crate) fn start() {
        static INSTALL: Once = Once::new();
        INSTALL.call_once(|| {
            let _ = log::set_logger(&Capture);
            log::set_max_level(log::LevelFilter::Trace);
        });
        LINES.with(|l| l.borrow_mut().clear());
    }

    /// This thread's lines at a level since [`start`].
    pub(crate) fn at(level: Level) -> Vec<String> {
        LINES.with(|l| {
            l.borrow()
                .iter()
                .filter(|(lv, _)| *lv == level)
                .map(|(_, m)| m.clone())
                .collect()
        })
    }
}

/// Asserts a measured time is within a budget the spec sets for the reference machine.
/// On a shared CI runner, which is neither the reference machine nor quiet, it allows three
/// times the bound, which still catches a change in the order of the cost. So it does in a
/// slot of a parallel batch (`MUDWRIGHT_SLOT`), where the other slots load the same cores. The
/// quiet dev server checks the bound itself, and the reference machine confirms it
/// (`ref-machine`).
pub(crate) fn within_budget(what: &str, measured: std::time::Duration, bound: std::time::Duration) {
    let allowed = if shared_machine() { bound * 3 } else { bound };
    eprintln!("{what}: {measured:?} (bound {bound:?})");
    assert!(measured <= allowed, "{what}: {measured:?} over {allowed:?}");
}

/// Whether the tests run on a shared machine: a CI runner, or a slot of a parallel batch.
pub(crate) fn shared_machine() -> bool {
    std::env::var_os("CI").is_some() || std::env::var_os("MUDWRIGHT_SLOT").is_some()
}

/// The tail of short jobs' times that ENG-ASSET-026 bounds, its name, and its value. A shared
/// machine takes a worker off its core for a time slice of 20 ms or more, a few times in a
/// run of 2,000 jobs, which only the slowest 1 % absorbs: there the 99th percentile counts.
/// The quiet dev server checks the 99.9th, and the reference machine confirms it.
pub(crate) fn job_tail(mut times: Vec<std::time::Duration>) -> (&'static str, std::time::Duration) {
    times.sort();
    let (name, per_mille) = if shared_machine() {
        ("99th", 990)
    } else {
        ("99.9th", 999)
    };
    let at = (times.len() * per_mille).div_ceil(1000).max(1) - 1;
    (name, times.get(at).copied().unwrap_or_default())
}
