use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use mudwright_assets::{AssetRef, Assets, Priority, step2};
use mudwright_content::{
    ContentKind, Field, FieldType, KindRegistry, LogicRegistry, MANIFEST, MOD_LIST_FILE, MODS_DIR,
    Schema, StoredList, StoredMod,
};
use mudwright_core::WorkerPool;
use mudwright_render::TextureData;

use super::*;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-dev-mods-{}-{}",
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

fn kinds() -> Arc<KindRegistry> {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(ContentKind {
        name: "item".to_owned(),
        schema: Schema::new(vec![Field::optional("value", FieldType::Int)]),
        cook_version: 1,
        check: None,
    });
    Arc::new(kinds)
}

/// A game content root holding the item `sword`, and a user data directory with folder mods,
/// each with one file `items.toml`.
struct Setup {
    _dir: Dir,
    game: PathBuf,
    user_data: PathBuf,
}

impl Setup {
    fn new(mods: &[(&str, &str)]) -> Self {
        let dir = Dir::new();
        let game = dir.0.join("content");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(
            game.join("items.toml"),
            "[[item]]\nid = \"sword\"\nvalue = 1\n",
        )
        .unwrap();
        let user_data = dir.0.join("user");
        for (id, items) in mods {
            let folder = user_data.join(MODS_DIR).join(id);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(
                folder.join(MANIFEST),
                format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1\"\n"),
            )
            .unwrap();
            std::fs::write(folder.join("items.toml"), items).unwrap();
        }
        Self {
            _dir: dir,
            game,
            user_data,
        }
    }

    fn store_list(&self, mods: &[(&str, bool)]) {
        let list = StoredList {
            mods: mods
                .iter()
                .map(|(id, active)| StoredMod {
                    id: (*id).to_owned(),
                    active: *active,
                })
                .collect(),
        };
        std::fs::write(self.user_data.join(MOD_LIST_FILE), list.to_toml()).unwrap();
    }

    fn boot(&self, run_list: Option<&[&str]>) -> (DevContent, ModList) {
        let (mut content, errors) =
            DevContent::boot(&self.game, kinds(), Arc::new(LogicRegistry::new()));
        assert!(errors.is_empty(), "{errors:?}");
        let ids: Option<Vec<String>> =
            run_list.map(|l| l.iter().map(|s| (*s).to_owned()).collect());
        let mut list = find_dev_mods(&ModSetup::default(), &self.user_data, ids.as_deref());
        run_dev_mods(&mut list, &mut content);
        (content, list)
    }
}

fn value(content: &DevContent, id: &str) -> Option<String> {
    let entry = content.store()?.get("item", id)?;
    Some(format!("{:?}", entry.entry.fields.get("value")?.kind))
}

fn args(list: &[&str]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

// req: ENG-MOD-026
#[test]
fn an_active_folder_mod_runs_from_sources_and_its_items_hot_reload_within_2_s() {
    let setup = Setup::new(&[("a", "[[item]]\nid = \"axe\"\nvalue = 3\n")]);
    setup.store_list(&[("a", true)]);
    let (mut content, list) = setup.boot(None);
    assert_eq!(list.ready(), ["a"]);
    // No cook: nothing is written to a cache or a mod package.
    let names = |dir: &std::path::Path| {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    assert_eq!(names(&setup.user_data), [MOD_LIST_FILE, MODS_DIR]);
    assert_eq!(
        names(&setup.user_data.join(MODS_DIR).join("a")),
        ["items.toml", MANIFEST]
    );
    assert_eq!(value(&content, "axe"), Some("Int(3)".to_owned()));
    assert_eq!(value(&content, "sword"), Some("Int(1)".to_owned()));

    // The edit during Play: frames poll every 10 ms of simulated time.
    let mut pool: WorkerPool<()> = WorkerPool::new();
    let start = Instant::now();
    let mut now = start;
    content.poll(now, &mut pool);
    std::fs::write(
        setup.user_data.join(MODS_DIR).join("a").join("items.toml"),
        "[[item]]\nid = \"axe\"\nvalue = 40\n",
    )
    .unwrap();
    let report = loop {
        now += Duration::from_millis(10);
        content.poll(now, &mut pool);
        if pool.pending() > 0 {
            pool.wait_for_results(1);
        }
        pool.apply_results(&mut (), || true);
        if let Some(report) = content.take_applied() {
            break report;
        }
        assert!(now - start < Duration::from_secs(2), "no reload within 2 s");
    };
    let elapsed = (now - start) + start.elapsed();
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    assert!(report.errors.is_empty(), "{report:?}");
    assert_eq!(value(&content, "axe"), Some("Int(40)".to_owned()));
    pool.shutdown();
}

// req: ENG-MOD-026
#[test]
fn a_mod_with_invalid_content_is_disabled_as_a_whole() {
    let setup = Setup::new(&[
        (
            "a",
            "[[item]]\nid = \"axe\"\nvalue = 3\n\n[[item]]\nid = \"bad\"\nvalue = \"x\"\n",
        ),
        ("b", "[[item]]\nid = \"bow\"\nvalue = 2\n"),
    ]);
    setup.store_list(&[("a", true), ("b", true)]);
    let (content, list) = setup.boot(None);
    assert_eq!(list.ready(), ["b"]);
    assert_eq!(list.get("a").unwrap().state, ModState::Disabled);
    assert!(!list.get("a").unwrap().errors.is_empty());
    assert_eq!(value(&content, "axe"), None);
    assert_eq!(value(&content, "bow"), Some("Int(2)".to_owned()));
}

// req: ENG-MOD-027
#[test]
fn the_mods_option_loads_its_mods_in_its_order_and_keeps_the_stored_list() {
    let replace = |v: i64| format!("[[item]]\nid = \"sword\"\nreplace = true\nvalue = {v}\n");
    let setup = Setup::new(&[
        ("a", &replace(10)),
        ("b", &replace(20)),
        ("c", "[[item]]\nid = \"cup\"\nvalue = 1\n"),
    ]);
    setup.store_list(&[("a", true), ("c", true), ("b", false)]);
    let stored = setup.user_data.join(MOD_LIST_FILE);
    let before = std::fs::read(&stored).unwrap();

    let (rest_option, rest) = take_mods_option(args(&["--frame-cap", "60", "--mods", "b,a"]));
    assert_eq!(rest, args(&["--frame-cap", "60"]));
    let ids: Vec<&str> = rest_option
        .ids
        .as_deref()
        .unwrap()
        .iter()
        .map(String::as_str)
        .collect();
    let (content, list) = setup.boot(Some(&ids));
    // B, then A: A's replacement is the one in effect. C isn't loaded.
    assert_eq!(list.ready(), ["b", "a"]);
    assert_eq!(value(&content, "sword"), Some("Int(10)".to_owned()));
    assert_eq!(value(&content, "cup"), None);
    assert_eq!(std::fs::read(&stored).unwrap(), before);

    // `--mods b,x`: X names no installed mod, and B loads.
    let (content, list) = setup.boot(Some(&["b", "x"]));
    assert_eq!(list.ready(), ["b"]);
    assert_eq!(value(&content, "sword"), Some("Int(20)".to_owned()));
    assert_eq!(std::fs::read(&stored).unwrap(), before);
}

// req: ENG-MOD-027
#[test]
fn the_mods_option_parses_its_list() {
    let (option, rest) = take_mods_option(args(&["--mods", " b, ,a,"]));
    assert!(rest.is_empty());
    assert_eq!(option.ids, Some(vec!["b".to_owned(), "a".to_owned()]));
    assert_eq!(
        take_mods_option(args(&["--mods", ""])).0.ids,
        Some(Vec::new())
    );
    let (option, _) = take_mods_option(args(&["--mods"]));
    assert_eq!(option.ids, None);
    assert!(option.error.is_some());
    assert_eq!(
        take_mods_option(args(&["--vsync"])).0,
        ModsOption::default()
    );
}

/// A root's files: a 64-texel texture, and an import rule for every texture of its own.
fn textured(root: &Path, texture: &str, max_size: Option<u32>) {
    let png = mudwright_terrain::testkit::rgba8(64, 64, |x, y| [x as u8, y as u8, 7, 255]);
    std::fs::create_dir_all(root.join("textures")).unwrap();
    std::fs::write(root.join("textures").join(texture), png).unwrap();
    if let Some(size) = max_size {
        let rule = format!("[[rule]]\nfiles = \"*_tile.png\"\nmax_size = {size}\n");
        std::fs::write(root.join(mudwright_assets::RULES_FILE), rule).unwrap();
    }
}

// req: ENG-ASSET-055
#[test]
fn import_rules_of_the_game_and_of_each_mod_apply_to_their_own_files_only() {
    let setup = Setup::new(&[("plain", ""), ("ruled", ""), ("off", "")]);
    let mods = setup.user_data.join(MODS_DIR);
    textured(&setup.game, "game_tile.png", Some(16));
    textured(&mods.join("plain"), "plain_tile.png", None);
    textured(&mods.join("ruled"), "ruled_tile.png", Some(32));
    textured(&mods.join("off"), "off_tile.png", None);
    setup.store_list(&[("plain", true), ("ruled", true), ("off", false)]);
    let (_, list) = setup.boot(None);

    let roots = dev_roots(&setup.game, &list);
    let ids: Vec<Option<&str>> = roots.iter().map(|r| r.mod_id.as_deref()).collect();
    assert_eq!(ids, [None, Some("plain"), Some("ruled")]);
    let mut kinds = mudwright_assets::KindRegistry::new();
    crate::register_engine_asset_kinds(&mut kinds);
    let mut pool = WorkerPool::with_logical_cores(4);
    let cache = setup.user_data.join("cache");
    let mut assets = Assets::with_roots(Arc::new(kinds), Arc::default(), roots, &cache, 4);
    let names = ["game", "plain", "ruled", "off"].map(|n| format!("textures/{n}_tile"));
    let refs = names.map(|n| AssetRef::parse(&n).unwrap());
    let _handles = refs.clone().map(|r| assets.request(&r, Priority::Urgent));
    step2(&mut pool, &mut assets);
    while pool.pending() > 0 {
        pool.wait_for_results(1);
        step2(&mut pool, &mut assets);
    }
    let widths = refs.map(|r| {
        let texture = assets.value(r.id())?.downcast::<TextureData>().ok()?;
        Some(texture.width)
    });
    assert_eq!(widths, [Some(16), Some(64), Some(32), None]);
}
