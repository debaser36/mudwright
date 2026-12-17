use std::collections::BTreeMap;
use std::sync::atomic::AtomicU32;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use mudwright_assets::{AssetKind, CookOutput, CookedPart};
use mudwright_content::schema::{ContentKind, Field, FieldType, Schema};
use mudwright_content::{ModSetup, ModState, find_mods};

use super::*;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-boot-mods-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Holds each texture's cook until the test lets it go, when on: the cook reports that it
/// started, then waits for a go.
#[derive(Default)]
struct Gate {
    on: AtomicBool,
    started: Mutex<Option<Sender<()>>>,
    go: Mutex<Option<Receiver<()>>>,
    /// How long each cook works, standing in for a real texture's cook.
    work: Mutex<Duration>,
}

impl Gate {
    /// Turns the gate on and gives the test its ends: started cooks and goes.
    fn open(&self) -> (Receiver<()>, Sender<()>) {
        let (started_tx, started_rx) = channel();
        let (go_tx, go_rx) = channel();
        *self.started.lock().unwrap() = Some(started_tx);
        *self.go.lock().unwrap() = Some(go_rx);
        self.on.store(true, Ordering::Relaxed);
        (started_rx, go_tx)
    }

    fn cook(&self) {
        if self.on.load(Ordering::Relaxed) {
            if let Some(s) = &*self.started.lock().unwrap() {
                let _ = s.send(());
            }
            if let Some(g) = &*self.go.lock().unwrap() {
                let _ = g.recv();
            }
        }
        std::thread::sleep(*self.work.lock().unwrap());
    }
}

/// A release build's game with one gated texture kind, its user data, and its cache.
struct Game {
    dir: Dir,
    gate: Arc<Gate>,
    kinds: Arc<KindRegistry>,
    assets: Arc<AssetKinds>,
}

impl Game {
    fn new() -> Self {
        let mut kinds = KindRegistry::with_engine_kinds();
        kinds.register(ContentKind {
            name: "item".to_owned(),
            schema: Schema::new(vec![Field::optional("value", FieldType::Int)]),
            cook_version: 1,
            check: None,
        });
        let gate = Arc::new(Gate::default());
        let in_cook = gate.clone();
        let mut assets = AssetKinds::new();
        assets.register(AssetKind {
            name: "test_texture".to_owned(),
            extensions: vec!["tex".to_owned()],
            cook_version: 1,
            settings: BTreeMap::new(),
            cook: Box::new(move |input, _| {
                in_cook.cook();
                Ok(CookOutput {
                    assets: vec![CookedPart {
                        sub_asset: None,
                        parts: vec![input.bytes.to_vec()],
                        references: Vec::new(),
                        kind: None,
                    }],
                    ..CookOutput::default()
                })
            }),
            load: None,
            placeholder: false,
            adds_to: None,
        });
        Self {
            dir: Dir::new(),
            gate,
            kinds: Arc::new(kinds),
            assets: Arc::new(assets),
        }
    }

    /// Installs a folder mod with one item and `textures` textures.
    fn install(&self, id: &str, textures: usize) {
        let root = format!("user/mods/{id}");
        self.dir.write(
            &format!("{root}/mod.toml"),
            &format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1\"\n"),
        );
        self.dir.write(
            &format!("{root}/content.toml"),
            &format!("[[item]]\nid = \"{id}_item\"\n"),
        );
        for i in 0..textures {
            self.dir
                .write(&format!("{root}/textures/t{i}.tex"), &format!("{id} {i}"));
        }
    }

    /// Boot's scan, then the mod cook started on `pool`.
    fn start(&self, pool: &mut WorkerPool<()>) -> BootMods {
        self.start_over(pool, Vec::new())
    }

    /// [`Self::start`] over the given shipped packages.
    fn start_over(&self, pool: &mut WorkerPool<()>, shipped: Vec<PathBuf>) -> BootMods {
        let list = find_mods(&ModSetup {
            user_data: self.dir.0.join("user"),
            new_active: true,
            ..ModSetup::default()
        })
        .list;
        let inputs = ModCookInputs {
            shipped,
            kinds: self.kinds.clone(),
            logic: Arc::new(LogicRegistry::new()),
            assets: self.assets.clone(),
            game_build: Some(1),
            cache: self.dir.0.join("cache"),
            cook_cache: self.dir.0.join("cache"),
            format_version: FORMAT_VERSION,
        };
        BootMods::start(pool, list, inputs)
    }
}

/// Waits for the cook's result and applies it.
fn finish(pool: &mut WorkerPool<()>, mods: &mut BootMods) -> ModCookDone {
    pool.wait_for_results(1);
    pool.apply_results(&mut (), || true);
    assert!(mods.finished());
    mods.take().unwrap()
}

fn has(cook: &BootCook, id: &str) -> bool {
    cook.content.iter().any(|c| c.entry.id == id)
}

// req: ENG-MOD-020
#[test]
fn a_cooking_mods_progress_rises_from_0_to_200() {
    let game = Game::new();
    game.install("textures", 200);
    let (started, go) = game.gate.open();
    let mut pool = WorkerPool::new();
    let mut mods = game.start(&mut pool);
    for i in 0..200 {
        started.recv().unwrap();
        assert_eq!(
            mods.progress(),
            [ModProgress {
                id: "textures".to_owned(),
                name: "textures".to_owned(),
                done: i,
                total: 200
            }]
        );
        assert!(!mods.finished());
        go.send(()).unwrap();
    }
    let (list, cook) = finish(&mut pool, &mut mods);
    assert_eq!(mods.progress()[0].done, 200);
    assert_eq!(list.ready(), ["textures"]);
    assert_eq!(cook.assets_cooked, 200);
}

// req: ENG-MOD-021, ENG-LOOP-033
#[test]
fn skipping_mid_cook_finishes_without_the_mods_still_cooking() {
    let game = Game::new();
    game.install("mod_a", 2);
    game.install("mod_b", 200);
    game.install("mod_c", 2);
    let (started, go) = game.gate.open();
    let mut pool = WorkerPool::new();
    let mut mods = game.start(&mut pool);
    // mod_a's two textures, then mod_b's first 100.
    for _ in 0..102 {
        started.recv().unwrap();
        go.send(()).unwrap();
    }
    started.recv().unwrap();
    assert!(!mods.finished(), "Boot waits while mods cook");
    mods.stop();
    go.send(()).unwrap();
    let (list, cook) = finish(&mut pool, &mut mods);
    assert_eq!(list.ready(), ["mod_a"]);
    for id in ["mod_b", "mod_c"] {
        let e = list.get(id).unwrap();
        assert_eq!((e.state, e.active), (ModState::Skipped, true));
        assert!(!has(&cook, &format!("{id}_item")));
    }
    assert!(has(&cook, "mod_a_item"));
    // The next start cooks the skipped mods, without the textures already finished.
    game.gate.on.store(false, Ordering::Relaxed);
    let mut next = game.start(&mut pool);
    let (list, cook) = finish(&mut pool, &mut next);
    assert_eq!(list.ready(), ["mod_a", "mod_b", "mod_c"]);
    assert_eq!(cook.assets_cooked, 99 + 2);
}

// req: ENG-LOOP-052, ENG-PLAT-062
#[test]
fn quitting_during_a_cook_of_jobs_under_100_ms_ends_it_within_1_s() {
    let game = Game::new();
    game.install("slow", 600);
    *game.gate.work.lock().unwrap() = Duration::from_millis(90);
    let (started, go) = game.gate.open();
    let mut pool = WorkerPool::new();
    let mut mods = game.start(&mut pool);
    for _ in 0..3 {
        started.recv().unwrap();
        go.send(()).unwrap();
    }
    started.recv().unwrap();
    // Exit: queued jobs are dropped, and the cook stops after the file being cooked.
    let quit = Instant::now();
    mods.stop();
    pool.shutdown();
    go.send(()).unwrap();
    let (list, _) = finish(&mut pool, &mut mods);
    assert!(
        quit.elapsed() < Duration::from_secs(1),
        "{:?}",
        quit.elapsed()
    );
    assert_eq!(list.get("slow").unwrap().state, ModState::Skipped);
    assert_eq!(pool.pending(), 0, "Exit has no job left to wait for");
    // The next start cooks only the files not cooked before.
    game.gate.on.store(false, Ordering::Relaxed);
    *game.gate.work.lock().unwrap() = Duration::ZERO;
    let mut pool = WorkerPool::new();
    let mut next = game.start(&mut pool);
    let (_, cook) = finish(&mut pool, &mut next);
    assert_eq!(cook.assets_cooked, 600 - 4);
}

#[test]
fn the_job_decodes_the_shipped_packages_entries_and_logs_one_it_cant_read() {
    let game = Game::new();
    game.dir.write(
        "sources/game.toml",
        "[[item]]\nid = \"sword\"\nvalue = 10\n",
    );
    let package = game.dir.0.join("game.mwpk");
    mudwright_content::cook_content_mode(
        &game.dir.0.join("sources"),
        &game.kinds,
        &LogicRegistry::new(),
        &package,
    )
    .unwrap();
    game.install("mod_a", 1);
    let missing = game.dir.0.join("missing.mwpk");
    let mut pool = WorkerPool::new();
    let mut mods = game.start_over(&mut pool, vec![package, missing]);
    let (list, cook) = finish(&mut pool, &mut mods);
    assert_eq!(list.ready(), ["mod_a"]);
    assert!(has(&cook, "sword") && has(&cook, "mod_a_item"));
    assert!(
        cook.log.iter().any(
            |l| l.starts_with("the mod cook can't read the game's entries")
                && l.contains("missing.mwpk")
        ),
        "{:?}",
        cook.log
    );
}

// req: ENG-MOD-014
#[test]
fn taking_the_cook_in_records_two_mods_providing_one_texture_and_stacks_the_later() {
    let game = Game::new();
    // Both provide `textures/t0`, mod_b later in the load order.
    game.install("mod_a", 1);
    game.install("mod_b", 1);
    let mut pool = WorkerPool::new();
    let mut mods = game.start(&mut pool);
    let done = finish(&mut pool, &mut mods);
    let mut stack = PackageStack::new();
    let (list, content) = take_in(done, &mut stack);
    assert!(content.iter().any(|c| c.entry.id == "mod_b_item"));
    let conflicts = list.asset_conflicts();
    assert_eq!(conflicts.len(), 1);
    let c = conflicts[0];
    assert!(c.path.starts_with("textures/t0"), "{}", c.path);
    assert_eq!((c.earlier.as_str(), c.later.as_str()), ("mod_a", "mod_b"));
    let pairs = list.conflict_pairs();
    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs[0].assets, std::slice::from_ref(&c.path));
    // The stack gives mod_b's texture.
    let id = stack
        .package(1)
        .unwrap()
        .entries()
        .find(|e| e.file_level)
        .unwrap()
        .id;
    let (_, package) = stack.find(id).unwrap();
    assert_eq!(package.path().file_stem().unwrap(), "mod_b");
}
