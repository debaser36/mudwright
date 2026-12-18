use std::sync::atomic::{AtomicU32, Ordering};

use mudwright_assets::archive::{ZipEntry, write_zip};

use super::*;
use crate::logic::LogicRegistry;
use crate::schema::{ContentKind, Field, FieldType, KindRegistry, Schema};
use crate::stack::{Layer, validate_stack};

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-mods-{}-{}",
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

fn manifest_text(id: &str, requires: &[&str]) -> String {
    let requires: Vec<String> = requires.iter().map(|r| format!("\"{r}\"")).collect();
    format!(
        "id = \"{id}\"\nname = \"Mod {id}\"\nversion = \"1\"\nrequires = [{}]\n",
        requires.join(", ")
    )
}

/// A folder mod in `dir`, under the folder name `folder`.
fn install(dir: &Path, folder: &str, manifest: Option<&str>) -> PathBuf {
    let path = dir.join(folder);
    std::fs::create_dir_all(&path).unwrap();
    if let Some(text) = manifest {
        std::fs::write(path.join(MANIFEST), text).unwrap();
    }
    path
}

/// A scan of mods held in memory, each `(id, requires)`.
fn scan_of(mods: &[(&str, &[&str])]) -> Scan {
    Scan {
        mods: mods
            .iter()
            .map(|(id, requires)| Installed {
                location: PathBuf::from(format!("mods/{id}")),
                form: ModForm::Folder,
                manifest: Ok(Manifest {
                    id: (*id).to_owned(),
                    name: (*id).to_owned(),
                    version: "1".to_owned(),
                    requires: requires.iter().map(|r| (*r).to_owned()).collect(),
                    ..Manifest::default()
                }),
            })
            .collect(),
        warnings: Vec::new(),
    }
}

fn stored(mods: &[(&str, bool)]) -> StoredList {
    StoredList {
        mods: mods
            .iter()
            .map(|(id, active)| StoredMod {
                id: (*id).to_owned(),
                active: *active,
            })
            .collect(),
    }
}

fn order(list: &StoredList) -> Vec<&str> {
    list.mods.iter().map(|m| m.id.as_str()).collect()
}

fn state(list: &ModList, id: &str) -> ModState {
    list.get(id).unwrap().state
}

fn errors(list: &ModList, id: &str) -> Vec<String> {
    list.get(id)
        .unwrap()
        .errors
        .iter()
        .map(ToString::to_string)
        .collect()
}

#[test]
fn manifest_fields_and_ids() {
    let m = parse_manifest(
        "id = \"more_swords\"\nname = \"More swords\"\ndescription = \"d\"\nauthor = \"a\"\n\
         version = \"1.2\"\ngame_version = \"1.0\"\nrequires = [\"base_fix\"]\n",
        &[],
    )
    .unwrap();
    assert_eq!(m.id, "more_swords");
    assert_eq!(m.game_version.as_deref(), Some("1.0"));
    assert_eq!(m.requires, ["base_fix"]);
    assert!(is_valid_mod_id(&"a".repeat(64)));
    assert!(!is_valid_mod_id(&"a".repeat(65)));
    for bad in ["", "1a", "_a", "Game", "a-b", "a b"] {
        assert!(!is_valid_mod_id(bad), "{bad}");
    }
    let reserved = ["mudgrave".to_owned()];
    for (text, needle) in [
        ("id = \"game\"\nname = \"n\"\nversion = \"1\"\n", "reserved"),
        (
            "id = \"engine\"\nname = \"n\"\nversion = \"1\"\n",
            "reserved",
        ),
        (
            "id = \"mudgrave\"\nname = \"n\"\nversion = \"1\"\n",
            "reserved",
        ),
        ("id = \"a\"\nversion = \"1\"\n", "`name` is missing"),
        (
            "id = \"a\"\nname = \"n\"\nversion = \"1\"\nextra = 1\n",
            "unknown key",
        ),
        (
            "id = \"a\"\nname = \"n\"\nversion = 1\n",
            "must be a string",
        ),
        (
            "id = \"a\"\nname = \"n\"\nversion = \"1\"\nrequires = [\"B\"]\n",
            "requires",
        ),
        ("id = = \"a\"", ""),
    ] {
        let error = parse_manifest(text, &reserved).unwrap_err();
        assert!(error.contains(needle), "{text}: {error}");
    }
}

// req: ENG-MOD-002
#[test]
fn a_mod_without_a_valid_manifest_is_broken_and_never_active() {
    let dir = Dir::new();
    let no_manifest = install(&dir.0, "no_manifest", None);
    let bad_id = install(
        &dir.0,
        "bad_id",
        Some("id = \"Game!\"\nname = \"n\"\nversion = \"1\"\n"),
    );
    install(&dir.0, "fine", Some(&manifest_text("fine", &[])));
    install(&dir.0, ".hidden", None);
    std::fs::write(dir.0.join("readme.txt"), "not a mod").unwrap();
    let scan = scan_mod_dirs(std::slice::from_ref(&dir.0), &[]);
    assert_eq!(
        scan.mods.len(),
        3,
        "the hidden folder and the file are ignored"
    );

    // The player's list turns every mod on; the broken ones still aren't active.
    let (list, _) = ModList::build(&stored(&[("fine", true)]), &scan, true);
    for (location, manifest) in [&no_manifest, &bad_id].map(|l| (l, l.join(MANIFEST))) {
        let e = list
            .entries
            .iter()
            .find(|e| e.location.as_ref() == Some(location))
            .unwrap();
        assert_eq!(e.state, ModState::Broken);
        assert!(!e.active);
        assert_eq!(e.errors.len(), 1);
        let text = e.errors[0].to_string();
        assert!(text.contains(&manifest.display().to_string()), "{text}");
    }
    assert!(list.entries[1].errors[0].to_string().contains("Game!"));
    assert_eq!(list.ready(), ["fine"]);
}

// req: ENG-MOD-003
#[test]
fn a_requirement_must_be_active_and_earlier() {
    let scan = scan_of(&[("a", &[]), ("b", &["a"])]);
    let cases = [
        (stored(&[("a", false), ("b", true)]), "isn't active"),
        (
            stored(&[("b", true), ("a", true)]),
            "later in the load order",
        ),
        (stored(&[("b", true)]), ""),
    ];
    for (list, why) in &cases[..2] {
        let (list, _) = ModList::build(list, &scan, false);
        assert_eq!(state(&list, "b"), ModState::Disabled);
        let errors = errors(&list, "b");
        assert_eq!(errors.len(), 1);
        assert!(
            errors[0].contains("`a`") && errors[0].contains(why),
            "{errors:?}"
        );
    }
    let (list, _) = ModList::build(&stored(&[("a", true), ("b", true)]), &scan, false);
    assert_eq!(list.ready(), ["a", "b"]);

    // A required mod that isn't installed.
    let (list, _) = ModList::build(&cases[2].0, &scan_of(&[("b", &["a"])]), false);
    assert_eq!(state(&list, "b"), ModState::Disabled);
    assert!(errors(&list, "b")[0].contains("`a`, which isn't installed"));
}

fn chain() -> (Scan, StoredList) {
    (
        scan_of(&[("a", &[]), ("b", &["a"]), ("c", &["b"])]),
        stored(&[("a", true), ("b", true), ("c", true)]),
    )
}

fn assert_chain_disabled(list: &ModList) {
    for (id, needs) in [("b", "`a`"), ("c", "`b`")] {
        assert_eq!(state(list, id), ModState::Disabled, "{id}");
        let errors = errors(list, id);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains(needs), "{id}: {errors:?}");
    }
    assert!(list.ready().is_empty());
}

fn item_kinds() -> KindRegistry {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(ContentKind {
        name: "item".to_owned(),
        schema: Schema::new(vec![Field::optional("value", FieldType::Int)]),
        cook_version: 1,
        check: None,
    });
    kinds
}

fn layer(id: Option<&str>, text: &str) -> Layer {
    let name = id.map_or("game/items.toml".to_owned(), |id| {
        format!("{id}/items.toml")
    });
    Layer {
        mod_id: id.map(str::to_owned),
        files: vec![(name, text.to_owned())],
    }
}

// req: ENG-MOD-004
#[test]
fn a_disabled_requirement_disables_the_mods_that_need_it() {
    let (scan, list) = chain();
    let inactive = stored(&[("a", false), ("b", true), ("c", true)]);
    let (built, _) = ModList::build(&inactive, &scan, false);
    assert_eq!(state(&built, "a"), ModState::Inactive);
    assert_chain_disabled(&built);

    // A disabled for invalid data content.
    let (mut built, _) = ModList::build(&list, &scan, false);
    assert_eq!(built.ready(), ["a", "b", "c"]);
    let layers = [
        layer(None, "[[item]]\nid = \"sword\"\nvalue = 1\n"),
        layer(Some("a"), "[[item]]\nid = \"axe\"\nweight = 3\n"),
        layer(Some("b"), "[[item]]\nid = \"bow\"\nvalue = 2\n"),
        layer(Some("c"), "[[item]]\nid = \"club\"\nvalue = 3\n"),
    ];
    let report = validate_stack(&layers, &item_kinds(), &LogicRegistry::new());
    built.apply_validation(&report.mods);
    assert_eq!(state(&built, "a"), ModState::Disabled);
    assert!(
        built
            .get("a")
            .unwrap()
            .errors
            .iter()
            .any(|e| matches!(e, ModError::Content(_)))
    );
    assert_chain_disabled(&built);

    // A skipped during its cook.
    let (mut built, _) = ModList::build(&list, &scan, false);
    built.skip(&["a"]);
    assert_eq!(state(&built, "a"), ModState::Skipped);
    assert_chain_disabled(&built);
}

// req: ENG-MOD-005
#[test]
fn installing_keeps_the_order_of_listed_mods() {
    let listed = [
        ("e", true),
        ("b", false),
        ("d", true),
        ("a", true),
        ("c", false),
    ];
    let mut mods: Vec<(&str, &[&str])> = listed.iter().map(|(id, _)| (*id, &[][..])).collect();
    mods.push(("new", &["d"]));
    let (_, placed) = ModList::build(&stored(&listed), &scan_of(&mods), false);
    let kept: Vec<&str> = order(&placed)
        .into_iter()
        .filter(|id| *id != "new")
        .collect();
    assert_eq!(kept, ["e", "b", "d", "a", "c"]);
    assert_eq!(placed.mods.len(), 6);
}

// req: ENG-MOD-006
#[test]
fn new_mods_go_after_their_last_requirement_or_at_the_end() {
    let list = stored(&[("a", true), ("b", true), ("c", true)]);
    let scan = scan_of(&[("a", &[]), ("b", &[]), ("c", &[]), ("needs_a", &["a"])]);
    let (_, placed) = ModList::build(&list, &scan, false);
    assert_eq!(order(&placed), ["a", "needs_a", "b", "c"]);
    let scan = scan_of(&[("a", &[]), ("b", &[]), ("c", &[]), ("free", &[])]);
    let (_, placed) = ModList::build(&list, &scan, false);
    assert_eq!(order(&placed), ["a", "b", "c", "free"]);

    // Found in one scan: y requires the new x, z requires nothing.
    let scan = scan_of(&[("y", &["x"]), ("z", &[]), ("x", &[])]);
    let (built, placed) = ModList::build(&StoredList::default(), &scan, true);
    assert_eq!(order(&placed), ["x", "y", "z"]);
    assert_eq!(built.ready(), ["x", "y", "z"]);

    // A requirement placed later than its ID order, and a cycle at the end, disabled.
    let scan = scan_of(&[("a", &["b"]), ("b", &[]), ("p", &["q"]), ("q", &["p"])]);
    let (built, placed) = ModList::build(&StoredList::default(), &scan, true);
    assert_eq!(order(&placed), ["b", "a", "p", "q"]);
    assert_eq!(built.ready(), ["b", "a"]);
    assert_eq!(state(&built, "p"), ModState::Disabled);
    assert_eq!(state(&built, "q"), ModState::Disabled);
}

// req: ENG-MOD-007
#[test]
fn a_disabled_mod_for_another_game_version_shows_both_versions() {
    let mut scan = scan_of(&[("old", &[]), ("same", &[])]);
    for m in &mut scan.mods {
        let Ok(manifest) = &mut m.manifest else {
            unreachable!()
        };
        manifest.game_version = Some(if manifest.id == "old" { "0.9" } else { "1.0" }.to_owned());
    }
    let (mut list, _) = ModList::build(&stored(&[("old", true), ("same", true)]), &scan, false);
    assert_eq!(list.get("old").unwrap().versions_shown("1.0"), None);
    // Game version 1.0's item has no `weight` field any more; the mod still sets it.
    let layers = [
        layer(None, "[[item]]\nid = \"sword\"\nvalue = 1\n"),
        layer(Some("old"), "[[item]]\nid = \"axe\"\nweight = 3\n"),
        layer(Some("same"), "[[item]]\nid = \"bow\"\nvalue = 2\n"),
    ];
    let report = validate_stack(&layers, &item_kinds(), &LogicRegistry::new());
    list.apply_validation(&report.mods);
    let old = list.get("old").unwrap();
    assert_eq!(old.state, ModState::Disabled);
    assert_eq!(old.versions_shown("1.0"), Some(("0.9", "1.0")));
    assert!(
        old.errors.iter().any(|e| e.to_string().contains("weight")),
        "{:?}",
        old.errors
    );
    // An active mod for another version shows no versions, nor does a disabled mod made for
    // the running version.
    assert_eq!(list.get("same").unwrap().state, ModState::Ready);
    let mut same = list.get("same").unwrap().clone();
    same.state = ModState::Disabled;
    assert_eq!(same.versions_shown("1.0"), None);
}

// req: ENG-MOD-015
#[test]
fn mods_are_found_in_user_data_and_registered_directories() {
    let root = Dir::new();
    let user_data = root.0.join("user");
    let store = root.0.join("store");
    install(
        &user_data.join(MODS_DIR),
        "local",
        Some(&manifest_text("local", &[])),
    );
    install(
        &store,
        "subscribed",
        Some(&manifest_text("subscribed", &[])),
    );
    let setup = ModSetup {
        user_data: user_data.clone(),
        registered: vec![store, root.0.join("gone")],
        reserved: Vec::new(),
        new_active: false,
    };
    let found = find_mods(&setup);
    let ids: Vec<_> = found
        .list
        .entries
        .iter()
        .filter_map(|e| e.id.as_deref())
        .collect();
    assert_eq!(ids, ["local", "subscribed"]);
    assert!(
        found
            .list
            .entries
            .iter()
            .all(|e| e.state == ModState::Inactive)
    );
    assert_eq!(found.log.len(), 1, "{:?}", found.log);
    assert!(found.log[0].contains("gone"));
    let written = StoredList::read(&user_data.join(MOD_LIST_FILE));
    assert_eq!(
        written,
        (stored(&[("local", false), ("subscribed", false)]), None)
    );
}

// req: ENG-MOD-016
#[test]
fn every_copy_of_a_duplicated_mod_id_is_broken() {
    let root = Dir::new();
    let first = install(
        &root.0.join("one"),
        "copy",
        Some(&manifest_text("twice", &[])),
    );
    let second = install(
        &root.0.join("two"),
        "other",
        Some(&manifest_text("twice", &[])),
    );
    let dirs = [root.0.join("one"), root.0.join("two")];
    let scan = scan_mod_dirs(&dirs, &[]);
    let (list, placed) = ModList::build(&stored(&[("twice", true)]), &scan, true);
    assert_eq!(order(&placed), ["twice"]);
    assert_eq!(list.entries.len(), 2);
    for e in &list.entries {
        assert_eq!(e.state, ModState::Broken);
        assert!(!e.active);
        let text = e.errors[0].to_string();
        for path in [&first, &second] {
            assert!(text.contains(&path.display().to_string()), "{text}");
        }
    }
    assert!(list.ready().is_empty());
}

/// An archive mod at `dir/file`, holding `entries`.
fn install_zip(dir: &Path, file: &str, entries: &[ZipEntry]) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(file);
    std::fs::write(&path, write_zip(entries)).unwrap();
    path
}

// req: ENG-MOD-016
#[test]
fn a_folder_and_an_archive_of_one_mod_id_are_both_broken() {
    let root = Dir::new();
    let user_data = root.0.join("user");
    let store = root.0.join("store");
    let folder = install(
        &user_data.join(MODS_DIR),
        "twice",
        Some(&manifest_text("twice", &[])),
    );
    std::fs::write(folder.join("items.toml"), "").unwrap();
    let archive = install_zip(
        &store,
        "twice.zip",
        &[
            ZipEntry::stored("twice/mod.toml", manifest_text("twice", &[]).as_bytes()),
            ZipEntry::deflated("twice/items.toml", b""),
        ],
    );
    std::fs::write(
        user_data.join(MOD_LIST_FILE),
        StoredList {
            mods: vec![StoredMod {
                id: "twice".to_owned(),
                active: true,
            }],
        }
        .to_toml(),
    )
    .unwrap();
    let found = find_mods(&ModSetup {
        user_data,
        registered: vec![store],
        reserved: Vec::new(),
        new_active: true,
    });
    let list = &found.list;
    assert_eq!(list.entries.len(), 2);
    let forms: Vec<_> = list.entries.iter().map(|e| e.form).collect();
    assert!(forms.contains(&Some(ModForm::Folder)) && forms.contains(&Some(ModForm::Archive)));
    for e in &list.entries {
        assert_eq!(e.state, ModState::Broken);
        assert!(!e.active);
        let text = e.errors[0].to_string();
        for path in [&folder, &archive] {
            assert!(text.contains(&path.display().to_string()), "{text}");
        }
    }
    assert!(list.ready().is_empty(), "neither copy's content runs");
}

#[test]
fn archive_mods_are_found_beside_folders_and_other_files_are_ignored() {
    let root = Dir::new();
    let dir = root.0.join("mods");
    let manifest = manifest_text("zipped", &[]);
    install_zip(
        &dir,
        "zipped.ZIP",
        &[
            ZipEntry::deflated("zipped/mod.toml", manifest.as_bytes()),
            ZipEntry::stored("__MACOSX/zipped/._mod.toml", b"junk"),
        ],
    );
    install_zip(&dir, "empty.zip", &[ZipEntry::stored("readme.txt", b"")]);
    std::fs::write(dir.join("damaged.zip"), b"not a zip").unwrap();
    std::fs::write(dir.join("notes.txt"), b"").unwrap();
    install_zip(&dir, ".hidden.zip", &[]);
    let scan = scan_mod_dirs(std::slice::from_ref(&dir), &[]);
    let found: Vec<_> = scan
        .mods
        .iter()
        .map(|m| (m.location.file_name().unwrap().to_str().unwrap(), m.form))
        .collect();
    assert_eq!(
        found,
        [
            ("damaged.zip", ModForm::Archive),
            ("empty.zip", ModForm::Archive),
            ("zipped.ZIP", ModForm::Archive),
        ]
    );
    assert!(
        matches!(&scan.mods[0].manifest, Err(ModError::Files { path, .. }) if *path == dir.join("damaged.zip"))
    );
    assert!(matches!(
        scan.mods[1].manifest,
        Err(ModError::NoManifest { .. })
    ));
    assert_eq!(scan.mods[2].manifest.as_ref().unwrap().id, "zipped");
}

// req: ENG-MOD-022
#[test]
fn archive_entries_and_folder_links_leading_outside_break_the_mod() {
    let root = Dir::new();
    let dir = root.0.join("mods");
    let bad = ["../x.toml", "/x.toml", "C:\\x.toml", "a\\b.toml"];
    for (i, entry) in bad.iter().enumerate() {
        install_zip(
            &dir,
            &format!("bad{i}.zip"),
            &[
                ZipEntry::stored(
                    "mod.toml",
                    manifest_text(&format!("bad{i}"), &[]).as_bytes(),
                ),
                ZipEntry::stored(entry, b"x"),
            ],
        );
    }
    let linked = install(&dir, "linked", Some(&manifest_text("linked", &[])));
    std::fs::create_dir_all(linked.join("data")).unwrap();
    let inside = install(&dir, "inside", Some(&manifest_text("inside", &[])));
    std::fs::create_dir_all(inside.join("data")).unwrap();
    // Two sibling links back up the mod: walked, they would nest about 2^40 folders deep.
    let looped = install(&dir, "looped", Some(&manifest_text("looped", &[])));
    std::fs::create_dir_all(looped.join("a")).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/etc", linked.join("data/etc")).unwrap();
        std::os::unix::fs::symlink("../mod.toml", inside.join("data/again.toml")).unwrap();
        std::os::unix::fs::symlink("..", looped.join("a/up")).unwrap();
        std::os::unix::fs::symlink(".", looped.join("a/here")).unwrap();
    }
    let scan = scan_mod_dirs(std::slice::from_ref(&dir), &[]);
    for (i, entry) in bad.iter().enumerate() {
        let m = scan
            .mods
            .iter()
            .find(|m| m.location == dir.join(format!("bad{i}.zip")))
            .unwrap();
        let text = m.manifest.as_ref().unwrap_err().to_string();
        assert!(text.contains(&format!("`{entry}`")), "{text}");
    }
    let state = |name: &str| {
        &scan
            .mods
            .iter()
            .find(|m| m.location == dir.join(name))
            .unwrap()
            .manifest
    };
    assert!(state("inside").is_ok(), "{:?}", state("inside"));
    #[cfg(unix)]
    {
        let error = state("linked").as_ref().unwrap_err();
        assert!(
            matches!(error, ModError::Files { path, .. } if *path == linked.join("data/etc")),
            "{error}"
        );
        let error = state("looped").as_ref().unwrap_err();
        assert!(
            matches!(error, ModError::Files { path, .. } if path.parent() == Some(&looped.join("a"))),
            "{error}"
        );
        assert!(error.to_string().contains("link to a folder"), "{error}");
    }
}

#[test]
fn a_missing_mod_keeps_its_place_and_a_bad_list_is_kept_aside() {
    let scan = scan_of(&[("b", &[])]);
    let (list, placed) = ModList::build(&stored(&[("a", true), ("b", true)]), &scan, false);
    assert_eq!(order(&placed), ["a", "b"]);
    assert_eq!(state(&list, "a"), ModState::Missing);

    let dir = Dir::new();
    let path = dir.0.join(MOD_LIST_FILE);
    std::fs::write(&path, "[[mod]]\nid = 3\n").unwrap();
    let (read, error) = StoredList::read(&path);
    assert_eq!(read, StoredList::default());
    assert!(error.unwrap().contains(".bad"));
    assert!(dir.0.join(format!("{MOD_LIST_FILE}.bad")).exists());
    assert_eq!(StoredList::read(&path), (StoredList::default(), None));

    let list = stored(&[("a", true), ("b", false)]);
    assert_eq!(StoredList::parse(&list.to_toml()).unwrap(), list);
}

// req: ENG-MOD-013
#[test]
fn the_mod_list_shows_the_conflicts_between_running_mods() {
    let scan = scan_of(&[("a", &[]), ("b", &[])]);
    let (mut list, _) = ModList::build(&stored(&[("a", true), ("b", true)]), &scan, false);
    let layers = [
        layer(None, "[[item]]\nid = \"sword\"\nvalue = 1\n"),
        layer(
            Some("a"),
            "[[item]]\nid = \"sword\"\npatch = true\nvalue = 2\n",
        ),
        layer(
            Some("b"),
            "[[item]]\nid = \"sword\"\npatch = true\nvalue = 3\n",
        ),
    ];
    let report = validate_stack(&layers, &item_kinds(), &LogicRegistry::new());
    list.apply_validation(&report.mods);
    list.set_conflicts(&report.conflicts);
    let shown = list.conflicts();
    assert_eq!(shown.len(), 1);
    let c = shown[0];
    assert_eq!(
        (c.kind.as_str(), c.entry.as_str(), c.path.as_str()),
        ("item", "sword", "value")
    );
    assert_eq!((c.earlier.as_str(), c.later.as_str()), ("a", "b"));
    // A mod skipped later in the run takes its conflicts with it.
    list.skip(&["b"]);
    assert!(list.conflicts().is_empty());
}

fn conflict(kind: &str, entry: &str, earlier: &str, later: &str) -> Conflict {
    Conflict {
        kind: kind.to_owned(),
        entry: entry.to_owned(),
        path: String::new(),
        earlier: earlier.to_owned(),
        later: later.to_owned(),
    }
}

fn asset(path: &str, earlier: &str, later: &str) -> AssetConflict {
    AssetConflict {
        path: path.to_owned(),
        earlier: earlier.to_owned(),
        later: later.to_owned(),
    }
}

// req: ENG-MOD-035, ENG-MOD-014
#[test]
fn conflicts_are_grouped_by_pair_of_mods_with_a_count() {
    let scan = scan_of(&[("a", &[]), ("b", &[]), ("c", &[])]);
    let stored = stored(&[("a", true), ("b", true), ("c", true)]);
    let (mut list, _) = ModList::build(&stored, &scan, false);
    list.set_conflicts(&[
        conflict("item", "sword", "a", "c"),
        conflict("item", "sword", "a", "b"),
        conflict("item", "shield", "a", "b"),
        conflict("quest", "q1", "b", "c"),
    ]);
    list.set_asset_conflicts(&[asset("textures/rock.png", "a", "b")]);
    let pairs = list.conflict_pairs();
    let shown: Vec<(&str, &str, usize)> = pairs
        .iter()
        .map(|p| (p.earlier.as_str(), p.later.as_str(), p.count()))
        .collect();
    // In the load order of the later mod, then of the earlier one.
    assert_eq!(shown, [("a", "b", 3), ("a", "c", 1), ("b", "c", 1)]);
    let ab = &pairs[0];
    let entries: Vec<&str> = ab.content.iter().map(|c| c.entry.as_str()).collect();
    assert_eq!(entries, ["sword", "shield"]);
    assert_eq!(ab.assets, ["textures/rock.png"]);
    assert_eq!(list.asset_conflicts().len(), 1);
    // A mod that doesn't run takes its pairs with it.
    list.skip(&["a"]);
    let pairs = list.conflict_pairs();
    assert_eq!(pairs.len(), 1);
    assert_eq!((pairs[0].earlier.as_str(), pairs[0].count()), ("b", 1));
    assert!(list.asset_conflicts().is_empty());
}

// req: ENG-MOD-027
#[test]
fn a_run_list_replaces_the_mod_list_without_changing_the_stored_one() {
    let root = Dir::new();
    let user_data = root.0.join("user");
    for id in ["a", "b", "c"] {
        install(&user_data.join(MODS_DIR), id, Some(&manifest_text(id, &[])));
    }
    let setup = ModSetup {
        user_data: user_data.clone(),
        ..ModSetup::default()
    };
    // The stored list, as the player left it: A, then C, both active, and B inactive.
    let path = user_data.join(MOD_LIST_FILE);
    std::fs::write(
        &path,
        stored(&[("a", true), ("c", true), ("b", false)]).to_toml(),
    )
    .unwrap();
    let before = std::fs::read(&path).unwrap();

    let run = |ids: &[&str]| {
        let ids: Vec<String> = ids.iter().map(|s| (*s).to_owned()).collect();
        find_mods_for_run(&setup, &ids)
    };
    let found = run(&["b", "a"]);
    assert_eq!(found.list.ready(), ["b", "a"]);
    assert_eq!(found.list.get("c").unwrap().state, ModState::Inactive);
    assert!(found.errors.is_empty() && found.log.is_empty(), "{found:?}");
    assert_eq!(std::fs::read(&path).unwrap(), before);

    // An ID that names no installed mod is one error, and the rest loads.
    let found = run(&["b", "x"]);
    assert_eq!(found.list.ready(), ["b"]);
    assert_eq!(found.errors.len(), 1, "{:?}", found.errors);
    assert!(found.errors[0].contains("`x`"));
    assert!(found.list.get("x").is_none());
    assert_eq!(std::fs::read(&path).unwrap(), before);

    // With no stored list at all, none is written.
    std::fs::remove_file(&path).unwrap();
    assert_eq!(run(&["a"]).list.ready(), ["a"]);
    assert!(!path.exists());
}
