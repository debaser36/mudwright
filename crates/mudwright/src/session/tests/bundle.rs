//! A bug report bundle's save (ENG-DIAG, Bug reports).

use mudwright_core::bugreport::{BundleRequest, BundleSave, read_bundle, write_bundle};
use mudwright_world::{BuildInfo, SaveStore, Slot, with_streaming};

use super::*;

const HERO: &str = "[[item]]\nid = \"lantern\"\nname = \"Lantern\"\nmesh = \"items/lantern\"\n\n[[item]]\nid = \"letter\"\nname = \"Letter\"\nmesh = \"items/letter\"\n\n[[character]]\nid = \"hero\"\nname = \"Hero\"\nbody = \"bodies/hero\"\nunique = true\ncomponents = { carrier = {} }\nitems = [{ item = \"lantern\" }]\n\n";

fn build() -> BuildInfo {
    BuildInfo {
        game_id: "testgame".to_owned(),
        save_version: 2,
        oldest_supported: 1,
    }
}

fn content() -> String {
    format!(
        "{HERO}{}{}",
        place(
            "home",
            0.0,
            "",
            "tex/a",
            "{ id = \"chest\", position = [3, 0, 0] }"
        ),
        place("far", 2000.0, "", "tex/b", "")
    )
}

fn harness(dir: &Dir) -> Harness {
    let h = Harness::new(&content(), 5.0, &[], &[]);
    h.session.borrow_mut().enable_saves(SaveSetup {
        store: SaveStore::new(&dir.0, build(), 3),
        build: build(),
        migrations: Vec::new(),
        variables: Vec::new(),
        mods: Vec::new(),
        entry_exists: Box::new(|_| true),
    });
    h
}

fn store(dir: &Dir) -> SaveStore {
    SaveStore::new(&dir.0, build(), 3)
}

/// Frames until no save is pending or being written.
fn settle_writes(h: &mut Harness) -> Vec<SaveOutcome> {
    let mut out = Vec::new();
    for _ in 0..500 {
        h.frame();
        if h.session.borrow().pool.pending() > 0 {
            h.session.borrow_mut().pool.wait_for_results(1);
        }
        out.extend(h.session.borrow_mut().take_save_outcomes());
        if !h.session.borrow().saves_pending() {
            break;
        }
    }
    out
}

/// Asks for the bundle's save, frames until the save point serialized it, and writes the
/// bundle into the user data directory; returns the bundle's path.
fn write(h: &mut Harness, dir: &Dir) -> PathBuf {
    h.session.borrow_mut().request_bundle_save(&h.runner.states);
    let mut save = None;
    for _ in 0..50 {
        h.frame();
        save = h.session.borrow_mut().take_bundle_save();
        if save.is_some() {
            break;
        }
    }
    let save = save.expect("the bundle's save was serialized");
    let logs = dir.0.join("logs");
    let mut request = BundleRequest::new(&logs, dir.0.join("crash-reports"));
    request.save = save;
    write_bundle(&dir.0, &request, std::time::SystemTime::now()).unwrap()
}

/// The save inside a bundle.
fn bundle_save(path: &std::path::Path) -> Vec<u8> {
    read_bundle(path)
        .unwrap()
        .into_iter()
        .find(|(name, _)| *name == format!("save/{BUNDLE_SAVE_NAME}"))
        .expect("the bundle holds a save")
        .1
}

/// Every file under `dir`, with its bytes.
fn files(dir: &std::path::Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let path = e.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.insert(path.clone(), std::fs::read(&path).unwrap());
            }
        }
    }
    out
}

fn carried(h: &Harness, item: &str) -> usize {
    let s = h.session.borrow();
    let streaming = s.regions().unwrap().streaming();
    streaming
        .carried_items(PLAYER_ID)
        .into_iter()
        .filter(|id| streaming.item_entry(*id).as_deref() == Some(item))
        .count()
}

fn give_letter(h: &Harness) {
    h.session.borrow_mut().with_world(|world| {
        with_streaming(world, |world, streaming| {
            let mut next = streaming.counter();
            let mut ids = || {
                next += 1;
                next - 1
            };
            streaming
                .give(world, &mut ids, PLAYER_ID, "letter", 1)
                .unwrap();
            streaming.set_counter(next);
        })
    });
}

fn take_letter(h: &Harness) {
    h.session.borrow_mut().with_world(|world| {
        with_streaming(world, |world, streaming| {
            streaming.take(world, PLAYER_ID, "letter", 1).unwrap();
        })
    });
}

// req: ENG-DIAG-009
#[test]
fn writing_three_bundles_in_play_leaves_every_save_slot_byte_identical() {
    let dir = Dir::new();
    let mut h = harness(&dir);
    h.new_game();
    for slot in [Slot::Quick, Slot::Auto, Slot::NewManual] {
        h.session
            .borrow_mut()
            .request_save(slot, &h.runner.states)
            .unwrap();
        assert!(settle_writes(&mut h)[0].result.is_ok());
    }
    let saves = dir.0.join("saves");
    let before = files(&saves);
    let listed = store(&dir).list();
    assert_eq!(listed.len(), 3);
    for n in 0..3 {
        // A different world each time, so each bundle's save is serialized anew.
        h.session
            .borrow_mut()
            .teleport(Vec3::new(5.0 + n as f32, 0.0, 0.0));
        let bundle = write(&mut h, &dir);
        assert!(!bundle_save(&bundle).is_empty());
    }
    assert_eq!(files(&saves), before, "no save file changed or appeared");
    let after = store(&dir).list();
    assert_eq!(after.len(), listed.len());
    assert!(
        after.iter().zip(&listed).all(|(a, b)| a.path == b.path),
        "the save list is unchanged"
    );
    assert!(h.session.borrow_mut().take_save_outcomes().is_empty());
}

// req: ENG-DIAG-008, ENG-DIAG-009
#[test]
fn a_bundles_save_restores_the_player_as_at_the_request_and_isnt_listed() {
    let dir = Dir::new();
    let mut h = harness(&dir);
    h.new_game();
    give_letter(&h);
    h.session.borrow_mut().teleport(Vec3::new(7.0, 0.0, 0.0));
    h.frame();
    let bundle = write(&mut h, &dir);
    assert!(
        store(&dir).list().is_empty(),
        "the save list doesn't show it"
    );
    // The player moves on and gives the letter away.
    take_letter(&h);
    h.session.borrow_mut().teleport(Vec3::new(12.0, 0.0, 0.0));
    h.frame();
    assert_eq!(carried(&h, "letter"), 0);
    // Loading the bundle's save restores them as they were.
    let checked = h.session.borrow().check(&bundle_save(&bundle)).unwrap();
    h.runner.request(
        Request::to(StateId::LOADING, "test hook")
            .0
            .with_payload(crate::states::LoadTarget::Save(Rc::new(checked))),
    );
    h.frame();
    h.until(StateId::PLAY, 500);
    assert_eq!(
        h.session.borrow().focus_position(),
        Vec3::new(7.0, 0.0, 0.0)
    );
    assert_eq!(carried(&h, "letter"), 1);
    assert_eq!(carried(&h, "lantern"), 1);
}

// req: ENG-DIAG-008
#[test]
fn a_bundle_save_requested_in_hold_waits_for_the_surroundings() {
    let dir = Dir::new();
    let mut h = Harness::with_read_delay(&content(), 5.0, &[], &[], Duration::from_millis(30));
    h.session.borrow_mut().enable_saves(SaveSetup {
        store: store(&dir),
        build: build(),
        migrations: Vec::new(),
        variables: Vec::new(),
        mods: Vec::new(),
        entry_exists: Box::new(|_| true),
    });
    h.new_game();
    h.session.borrow_mut().teleport(Vec3::new(2000.0, 0.0, 0.0));
    h.frame();
    assert_eq!(h.state(), StateId::HOLD);
    h.session.borrow_mut().request_bundle_save(&h.runner.states);
    h.frame();
    assert!(h.session.borrow().bundle_save_pending(), "held back");
    h.until(StateId::PLAY, 500);
    h.frame();
    let save = h.session.borrow_mut().take_bundle_save();
    assert!(matches!(save, Some(BundleSave::Save { .. })), "{save:?}");
}

// req: ENG-DIAG-008
#[test]
fn without_a_world_or_after_exit_the_bundle_has_no_save_and_says_why() {
    let dir = Dir::new();
    let mut h = harness(&dir);
    let without = |h: &mut Harness| {
        h.session.borrow_mut().request_bundle_save(&h.runner.states);
        match h.session.borrow_mut().take_bundle_save() {
            Some(BundleSave::Without(why)) => why,
            other => panic!("{other:?}"),
        }
    };
    assert!(without(&mut h).contains("no world"));
    h.new_game();
    h.runner.request(Request::to(StateId::EXIT, "quit").0);
    h.frame();
    assert!(without(&mut h).contains("exiting"));
}

// req: ENG-DIAG-008
#[cfg(feature = "editor")]
#[test]
fn in_edit_the_bundle_has_no_save_and_says_why() {
    let dir = Dir::new();
    let mut h = harness(&dir);
    h.runner.request(Request::to(StateId::EDIT, "test").0);
    h.until(StateId::EDIT, 10);
    h.session.borrow_mut().request_bundle_save(&h.runner.states);
    let save = h.session.borrow_mut().take_bundle_save();
    assert!(
        matches!(&save, Some(BundleSave::Without(why)) if why.contains("Edit")),
        "{save:?}"
    );
}
