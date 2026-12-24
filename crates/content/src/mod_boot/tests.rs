use std::collections::BTreeMap as Map;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU32, Ordering};

use mudwright_assets::AssetKind;
use mudwright_assets::kinds::{CookOutput, CookedPart};
use mudwright_assets::package::FORMAT_VERSION;

use super::*;
use crate::cooked::{cook_content_mode, read_all};
use crate::mods::{ModSetup, find_mods};
use crate::schema::{ContentKind, Field, FieldType, Schema};
use crate::value::ValueKind;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-mod-boot-{}-{}",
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

fn kinds() -> KindRegistry {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(ContentKind {
        name: "item".to_owned(),
        schema: Schema::new(vec![
            Field::optional("value", FieldType::Int),
            Field::optional("weight", FieldType::Float),
        ]),
        cook_version: 1,
        check: None,
    });
    kinds
}

/// A texture kind whose cooked bytes are the source's.
fn assets() -> AssetKinds {
    let mut kinds = AssetKinds::new();
    kinds.register(AssetKind {
        name: "test_texture".to_owned(),
        extensions: vec!["tex".to_owned()],
        cook_version: 1,
        settings: Map::new(),
        cook: Box::new(|input, _| {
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
    kinds
}

/// A release build's install and user data: the game's cooked entries, `mods/`, and a cache.
struct Game {
    dir: Dir,
    shipped: Vec<Checked>,
    kinds: KindRegistry,
    logic: LogicRegistry,
    assets: AssetKinds,
    format_version: u32,
}

impl Game {
    fn new() -> Self {
        let dir = Dir::new();
        let kinds = kinds();
        let logic = LogicRegistry::new();
        dir.write(
            "sources/game.toml",
            "[[item]]\nid = \"sword\"\nvalue = 10\nweight = 2.5\n",
        );
        let package = dir.0.join("game.mwpk");
        cook_content_mode(&dir.0.join("sources"), &kinds, &logic, &package).unwrap();
        let shipped = read_all(&Package::open(&package).unwrap()).unwrap();
        Self {
            dir,
            shipped,
            kinds,
            logic,
            assets: assets(),
            format_version: FORMAT_VERSION,
        }
    }

    /// Installs a folder mod with one content file and `textures` textures.
    fn install(&self, id: &str, content: &str, textures: usize) {
        let root = format!("user/mods/{id}");
        self.dir.write(
            &format!("{root}/mod.toml"),
            &format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1\"\n"),
        );
        self.dir.write(&format!("{root}/content.toml"), content);
        for i in 0..textures {
            self.dir.write(
                &format!("{root}/textures/{id}{i}.tex"),
                &format!("{id} {i}"),
            );
        }
    }

    fn write(&self, id: &str, rel: &str, text: &str) {
        self.dir.write(&format!("user/mods/{id}/{rel}"), text);
    }

    fn cache(&self) -> PathBuf {
        self.dir.0.join("cache")
    }

    /// One start: the mod scan, then the mod cook.
    fn start_with(&self, progress: &mut dyn FnMut(&str, usize, usize)) -> (ModList, BootCook) {
        self.start_until(progress, &|| false)
    }

    /// One start whose cook `stop` stops, as the player's skip does.
    fn start_until(
        &self,
        progress: &mut dyn FnMut(&str, usize, usize),
        stop: &dyn Fn() -> bool,
    ) -> (ModList, BootCook) {
        self.start_with_stops(progress, stop, &|| false)
    }

    fn start_with_stops(
        &self,
        progress: &mut dyn FnMut(&str, usize, usize),
        stop: &dyn Fn() -> bool,
        quit: Quit<'_>,
    ) -> (ModList, BootCook) {
        let mut list = find_mods(&ModSetup {
            user_data: self.dir.0.join("user"),
            new_active: true,
            ..ModSetup::default()
        })
        .list;
        let setup = ModCookSetup {
            shipped: &self.shipped,
            kinds: &self.kinds,
            logic: &self.logic,
            assets: &self.assets,
            game_build: 7,
            cache: self.cache(),
            cook_cache: self.dir.0.join("cook_cache"),
            format_version: self.format_version,
        };
        let cook = cook_mod_list_until(&mut list, &setup, progress, stop, quit);
        (list, cook)
    }

    /// One start whose game exits once `quit` says so.
    fn start_and_quit(&self, quit: Quit<'_>) -> (ModList, BootCook) {
        self.start_with_stops(&mut |_, _, _| {}, &|| false, quit)
    }

    fn start(&self) -> (ModList, BootCook) {
        self.start_with(&mut |_, _, _| {})
    }
}

fn has(cook: &BootCook, id: &str) -> bool {
    cook.content.iter().any(|c| c.entry.id == id)
}

fn field<'a>(cook: &'a BootCook, id: &str, key: &str) -> Option<&'a ValueKind> {
    let c = cook.content.iter().find(|c| c.entry.id == id)?;
    c.entry.fields.get(key).map(|v| &v.kind)
}

fn three_mods() -> Game {
    let game = Game::new();
    for id in ["mod_a", "mod_b", "mod_c"] {
        game.install(id, &format!("[[item]]\nid = \"{id}_item\"\n"), 2);
    }
    game
}

// req: ENG-MOD-017
#[test]
fn a_second_start_with_nothing_changed_cooks_nothing_and_logs_the_mods_reused() {
    let game = three_mods();
    let (_, first) = game.start();
    assert!(!first.reused);
    assert_eq!(first.assets_cooked, 6);
    let mut jobs = 0;
    let (list, again) = game.start_with(&mut |_, _, _| jobs += 1);
    assert!(again.reused);
    assert_eq!((again.assets_cooked, jobs), (0, 0), "no cook job runs");
    for id in ["mod_a", "mod_b", "mod_c"] {
        assert!(
            again.log.contains(&format!("mod `{id}` reused")),
            "{:?}",
            again.log
        );
        assert!(has(&again, &format!("{id}_item")));
        assert_eq!(list.get(id).unwrap().state, ModState::Ready);
    }
    assert_eq!(again.packages.len(), 3);
}

#[test]
fn a_changed_build_order_or_source_cooks_again() {
    let game = three_mods();
    game.start();
    // A changed file of one mod.
    game.write("mod_b", "textures/mod_b0.tex", "mod_b 0, changed");
    let (_, changed) = game.start();
    assert!(!changed.reused);
    assert_eq!(changed.assets_cooked, 1);
    assert!(game.start().1.reused);
    // A changed load order.
    let list = game.dir.0.join("user").join(crate::mods::MOD_LIST_FILE);
    let text = std::fs::read_to_string(&list).unwrap();
    let swapped = text
        .replace("mod_a", "mod_x")
        .replace("mod_c", "mod_a")
        .replace("mod_x", "mod_c");
    std::fs::write(&list, swapped).unwrap();
    let (list, reordered) = game.start();
    assert!(!reordered.reused);
    assert_eq!(reordered.assets_cooked, 0);
    assert_eq!(list.ready(), ["mod_c", "mod_b", "mod_a"]);
}

// req: ENG-ASSET-040
#[test]
fn another_format_version_cooks_every_asset_of_a_cooked_mod_again() {
    let mut game = three_mods();
    assert_eq!(game.start().1.assets_cooked, 6);
    assert!(game.start().1.reused);
    game.format_version += 1;
    let (list, cook) = game.start();
    assert_eq!((cook.reused, cook.assets_cooked), (false, 6));
    assert_eq!(list.ready(), ["mod_a", "mod_b", "mod_c"]);
    assert!(game.start().1.reused);
}

// req: ENG-MOD-028
#[test]
fn a_missing_or_damaged_record_cooks_the_data_content_again_and_no_asset() {
    let game = three_mods();
    game.start();
    let record = game.cache().join(RECORD_FILE);
    for damage in [None, Some(&b"\x01\xff\xff"[..])] {
        match damage {
            None => std::fs::remove_file(&record).unwrap(),
            Some(bytes) => std::fs::write(&record, bytes).unwrap(),
        }
        let (_, cook) = game.start();
        assert!(!cook.reused, "{damage:?}");
        assert_eq!(cook.assets_cooked, 0, "{damage:?}");
        for id in ["mod_a", "mod_b", "mod_c"] {
            assert!(has(&cook, &format!("{id}_item")));
            assert!(cook.log.contains(&format!("mod `{id}` cooked, 0 assets")));
        }
        assert!(game.start().1.reused, "the cook wrote a new record");
    }
}

// req: ENG-MOD-029
#[test]
fn a_file_changed_between_two_cook_jobs_cooks_the_mod_again_at_the_next_start() {
    let game = three_mods();
    let (_, first) = game.start_with(&mut |id, done, _| {
        if id == "mod_a" && done == 1 {
            // The first texture is cooked; it changes before the second one's job.
            game.write(
                "mod_a",
                "textures/mod_a0.tex",
                "mod_a 0, changed during the cook",
            );
        }
    });
    assert!(!first.reused);
    let (_, next) = game.start();
    assert!(!next.reused, "the change is detected");
    assert_eq!(next.assets_cooked, 1);
    assert!(game.start().1.reused, "the start after that cooks nothing");
}

/// Runs a start that the progress hook stops as a killed process would.
fn killed(game: &Game, at: &mut dyn FnMut(&str, usize) -> bool) {
    let stopped = catch_unwind(AssertUnwindSafe(|| {
        game.start_with(&mut |id, done, _| {
            assert!(!at(id, done), "killed");
        });
    }));
    assert!(stopped.is_err());
}

// req: ENG-MOD-019
#[test]
fn a_cook_killed_halfway_leaves_no_record_and_the_next_cook_skips_finished_textures() {
    let game = Game::new();
    game.install("big", "[[item]]\nid = \"big_item\"\n", 200);
    killed(&game, &mut |id, done| id == "big" && done == 100);
    assert!(!game.cache().join(RECORD_FILE).exists());
    let (list, second) = game.start();
    assert!(!second.reused);
    assert_eq!(
        second.assets_cooked, 100,
        "the finished textures come from the cache"
    );
    assert!(has(&second, "big_item"));
    assert_eq!(list.ready(), ["big"]);
    assert!(game.start().1.reused);
}

// req: ENG-MOD-019
#[test]
fn a_cook_killed_after_one_package_then_reverted_cooks_again() {
    let game = Game::new();
    game.install("mod_a", "[[item]]\nid = \"a_item\"\n", 2);
    game.install("mod_b", "[[item]]\nid = \"b_item\"\n", 2);
    assert!(!game.start().1.reused);
    game.write("mod_a", "textures/mod_a0.tex", "mod_a 0, changed");
    // Killed once mod_a's package is written, as mod_b's cook starts.
    killed(&game, &mut |id, _| id == "mod_b");
    game.write("mod_a", "textures/mod_a0.tex", "mod_a 0");
    let (_, next) = game.start();
    assert!(!next.reused, "no record says the reverted mods are cooked");
    assert_eq!(next.assets_cooked, 0);
    assert!(has(&next, "a_item") && has(&next, "b_item"));
}

#[cfg(unix)]
fn set_read_only(path: &Path, read_only: bool) {
    use std::os::unix::fs::PermissionsExt as _;
    for dir in [path.to_path_buf(), path.join(MOD_PACKAGES_DIR)] {
        let mode = if read_only { 0o555 } else { 0o755 };
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
    }
}

// req: ENG-MOD-030
#[cfg(unix)]
#[test]
fn with_a_read_only_cache_a_changed_mod_is_skipped_and_unchanged_mods_run() {
    let game = Game::new();
    game.install("mod_a", "[[item]]\nid = \"a_item\"\n", 1);
    game.install(
        "mod_b",
        "[[item]]\nid = \"sword\"\nreplace = true\nvalue = 20\nweight = 9.0\n",
        1,
    );
    game.install(
        "mod_c",
        "[[item]]\nid = \"sword\"\npatch = true\nvalue = 99\n",
        1,
    );
    let (_, first) = game.start();
    assert_eq!(
        field(&first, "sword", "weight"),
        Some(&ValueKind::Float(9.0))
    );
    game.write("mod_b", "textures/mod_b0.tex", "mod_b 0, changed");
    set_read_only(&game.cache(), true);
    let (list, cook) = game.start();
    set_read_only(&game.cache(), false);
    assert!(has(&cook, "a_item"), "A's content stays");
    let b = list.get("mod_b").unwrap();
    assert_eq!(b.state, ModState::Skipped);
    assert!(b.active, "still active in the list");
    assert!(
        matches!(b.errors.as_slice(), [ModError::Cook(_)]),
        "{:?}",
        b.errors
    );
    assert_eq!(list.ready(), ["mod_a", "mod_c"]);
    // C's patch applies to the game's entry, without B's replacement.
    assert_eq!(field(&cook, "sword", "value"), Some(&ValueKind::Int(99)));
    assert_eq!(
        field(&cook, "sword", "weight"),
        Some(&ValueKind::Float(2.5))
    );
    assert_eq!(cook.packages.len(), 2);
    assert!(cook.packages.iter().all(|p| Package::open(p).is_ok()));
    // Once the cache can be written again, B cooks.
    let (list, again) = game.start();
    assert!(!again.reused);
    assert_eq!(list.ready(), ["mod_a", "mod_b", "mod_c"]);
}

#[test]
fn a_damaged_mod_package_is_cooked_again() {
    let game = three_mods();
    game.start();
    std::fs::write(
        game.cache().join(MOD_PACKAGES_DIR).join("mod_b.mwpk"),
        b"damaged",
    )
    .unwrap();
    let (list, cook) = game.start();
    assert!(!cook.reused);
    assert_eq!(list.ready(), ["mod_a", "mod_b", "mod_c"]);
    assert!(cook.packages.iter().all(|p| Package::open(p).is_ok()));
}

#[test]
fn a_record_round_trips_and_rejects_trailing_bytes() {
    let record = Record {
        build: 3,
        mods: vec![("mod_a".to_owned(), 1), ("mod_b".to_owned(), u64::MAX)],
    };
    let mut bytes = encode_record(&record);
    assert_eq!(decode_record(&bytes), Ok(record));
    bytes.push(0);
    assert!(decode_record(&bytes).is_err());
}

#[test]
fn an_archive_fingerprint_is_its_size_and_time_and_a_folder_counts_cooker_files_only() {
    let dir = Dir::new();
    let assets = assets();
    dir.write("m/mod.toml", "id = \"m\"\n");
    dir.write("m/a.tex", "a");
    let before = fingerprint(&dir.0.join("m"), ModForm::Folder, &assets);
    dir.write("m/notes.txt", "not read by the cooker");
    assert_eq!(
        fingerprint(&dir.0.join("m"), ModForm::Folder, &assets),
        before
    );
    dir.write("m/a.tex", "a, longer");
    assert_ne!(
        fingerprint(&dir.0.join("m"), ModForm::Folder, &assets),
        before
    );
    dir.write("m.zip", "zip");
    let zip = fingerprint(&dir.0.join("m.zip"), ModForm::Archive, &assets);
    dir.write("m.zip", "zip, longer");
    assert_ne!(
        fingerprint(&dir.0.join("m.zip"), ModForm::Archive, &assets),
        zip
    );
}

// req: ENG-MOD-021
#[test]
fn skipping_mid_cook_skips_the_cooking_and_queued_mods_and_the_next_start_cooks_them() {
    let game = Game::new();
    game.install("mod_a", "[[item]]\nid = \"a_item\"\n", 2);
    game.install("mod_b", "[[item]]\nid = \"b_item\"\n", 200);
    game.install("mod_c", "[[item]]\nid = \"c_item\"\n", 2);
    let b_done = std::cell::Cell::new(0);
    let (list, skipped) = game.start_until(
        &mut |id, done, _| {
            if id == "mod_b" {
                b_done.set(done);
            }
        },
        &|| b_done.get() == 100,
    );
    assert_eq!(list.ready(), ["mod_a"]);
    assert!(has(&skipped, "a_item"));
    assert!(!has(&skipped, "b_item") && !has(&skipped, "c_item"));
    for id in ["mod_b", "mod_c"] {
        let e = list.get(id).unwrap();
        assert_eq!(
            (e.state, e.active),
            (ModState::Skipped, true),
            "skipped, and still active in the list"
        );
        assert!(
            skipped
                .log
                .contains(&format!("mod `{id}` skipped before its cook finished"))
        );
    }
    assert_eq!(skipped.packages.len(), 1);
    assert!(!game.cache().join(RECORD_FILE).exists());
    let (list, next) = game.start();
    assert_eq!(list.ready(), ["mod_a", "mod_b", "mod_c"]);
    assert_eq!(
        next.assets_cooked, 102,
        "the finished textures come from the cache"
    );
    assert!(has(&next, "b_item") && has(&next, "c_item"));
    assert!(game.start().1.reused);
}

// req: ENG-LOOP-052
#[test]
fn quitting_in_any_step_ends_the_cook_at_the_next_file_or_mod_and_the_next_start_cooks() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    // How often a whole cook asks: at every file it lists or reads and every mod it validates.
    let asked = AtomicUsize::new(0);
    let game = three_mods();
    let (whole, _) = game.start_and_quit(&|| {
        asked.fetch_add(1, Ordering::Relaxed);
        false
    });
    let whole = whole.ready().len();
    let total = asked.load(Ordering::Relaxed);
    assert!(total > 30, "asked only {total} times");
    for at in 0..total {
        let game = three_mods();
        let asked = AtomicUsize::new(0);
        let (list, cook) = game.start_and_quit(&|| asked.fetch_add(1, Ordering::Relaxed) >= at);
        // Each of the 4 threads ends at its next question, and so does each step after it.
        let after = asked.load(Ordering::Relaxed) - at;
        assert!(after <= 40, "asked {after} times after quitting at {at}");
        if cook.packages.len() == whole {
            // It had finished, but for writing its record.
            continue;
        }
        assert!(list.ready().is_empty() && cook.packages.is_empty(), "{at}");
        assert!(cook.content.is_empty(), "{at}");
        assert!(!game.cache().join(RECORD_FILE).exists(), "{at}");
        let (list, next) = game.start();
        assert_eq!(list.ready().len(), whole, "{at}");
        assert!(!next.reused, "{at}");
    }
}

/// Installs 200 folder mods holding 100,000 source files: in each, 250 content files of one
/// entry each, 50,000 entries in total, 249 translation files, and one texture.
fn two_hundred_mods() -> Game {
    let game = Game::new();
    for m in 0..200 {
        let id = format!("mod_{m:03}");
        let root = format!("user/mods/{id}");
        game.dir.write(
            &format!("{root}/mod.toml"),
            &format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1\"\n"),
        );
        game.dir.write(
            &format!("{root}/textures/{id}.tex"),
            &format!("{id} texture"),
        );
        for i in 0..250 {
            game.dir.write(
                &format!("{root}/content/e{i}.toml"),
                &format!("[[item]]\nid = \"{id}_e{i}\"\nvalue = {i}\nweight = 1.5\n"),
            );
        }
        for i in 0..249 {
            game.dir.write(
                &format!("{root}/text/t{i}.po"),
                &format!("msgid \"{id}.t{i}\"\nmsgstr \"{i}\"\n"),
            );
        }
    }
    game
}

/// The budget's bound on the reference machine, where `MUDWRIGHT_MOD_BENCH` is set; elsewhere,
/// such as on the dev server with the gate's other tests running beside it, three times that,
/// and on CI runners, whose shared Windows disks cooked 200 mods in 37 s, five times.
fn budget(seconds: f64) -> f64 {
    if std::env::var_os("MUDWRIGHT_MOD_BENCH").is_some() {
        seconds
    } else if std::env::var_os("CI").is_some() {
        seconds * 5.0
    } else {
        seconds * 3.0
    }
}

// req: ENG-MOD-031, ENG-MOD-033
#[test]
fn two_hundred_unchanged_mods_check_within_1_s_and_their_data_content_cooks_within_10_s() {
    let game = two_hundred_mods();
    let (_, first) = game.start();
    assert_eq!(first.packages.len(), 200, "{:?}", first.log);
    assert_eq!(first.content.len(), 50_001);
    // Unchanged: the scan and the mod check, median of 5 starts.
    let mut times: Vec<f64> = (0..5)
        .map(|_| {
            let started = std::time::Instant::now();
            let (_, again) = game.start();
            assert!(again.reused);
            started.elapsed().as_secs_f64()
        })
        .collect();
    times.sort_by(f64::total_cmp);
    assert!(
        times[2] <= budget(1.0),
        "the mod check took {:.2} s",
        times[2]
    );
    // One mod's file changed: the data content of all 200 cooks again.
    game.dir.write(
        "user/mods/mod_100/content/e3.toml",
        "[[item]]\nid = \"mod_100_e3\"\nvalue = 99\n",
    );
    let (list, changed) = game.start();
    assert!(!changed.reused);
    assert_eq!(list.ready().len(), 200);
    let line = changed
        .log
        .iter()
        .find(|l| l.starts_with("mods' data content cooked: 200 mods, 50001 entries, in "))
        .unwrap_or_else(|| panic!("{:?}", changed.log));
    let seconds: f64 = line
        .rsplit(" in ")
        .next()
        .and_then(|t| t.strip_suffix(" s"))
        .unwrap()
        .parse()
        .unwrap();
    assert!(seconds <= budget(10.0), "{line}");
    assert_eq!(
        field(&changed, "mod_100_e3", "value"),
        Some(&ValueKind::Int(99))
    );
}
