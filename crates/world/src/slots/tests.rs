use std::sync::atomic::{AtomicU32, Ordering};

use mudwright_core::serial::FieldType;

use super::*;
use crate::savefile::{SaveFile, SaveProblem, decode_save};

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-slots-{}-{}",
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

fn build() -> BuildInfo {
    BuildInfo {
        game_id: "testgame".to_owned(),
        save_version: 1,
        oldest_supported: 1,
    }
}

fn save(p: Playthrough, kind: SaveKind, made_at: u64, body: &[u8]) -> SaveFile {
    SaveFile {
        game_id: "testgame".to_owned(),
        save_version: 1,
        listing: Listing {
            playthrough: p,
            kind,
            sequence: 0,
            made_at,
            played: 0,
            build: "0.1.0".to_owned(),
            game_value: Vec::new(),
            thumbnail: None,
        },
        mods: Vec::new(),
        schema: vec![crate::savefile::SchemaEntry {
            category: crate::savefile::SchemaCategory::Resource,
            name: "clock".to_owned(),
            ty: FieldType::U64,
        }],
        body: body.to_vec(),
    }
}

fn write(store: &SaveStore, slot: Slot, s: &mut SaveFile) -> PathBuf {
    store.write(&slot, s, &mut |_| {}, None).unwrap().0
}

fn body_of(path: &Path) -> Vec<u8> {
    decode_save(&std::fs::read(path).unwrap(), &build())
        .unwrap()
        .body
}

// req: ENG-SAVE-016, ENG-SAVE-051
#[test]
fn one_quicksave_per_playthrough() {
    let dir = Dir::new();
    let store = SaveStore::new(&dir.0, build(), DEFAULT_AUTOSAVES);
    let (a, b) = (new_playthrough(), new_playthrough());
    assert_ne!(a, b, "two new games, two playthroughs");
    let other = write(
        &store,
        Slot::Quick,
        &mut save(b, SaveKind::Quick, 1, b"other"),
    );
    let before = std::fs::read(&other).unwrap();
    let first = write(
        &store,
        Slot::Quick,
        &mut save(a, SaveKind::Quick, 1, b"first"),
    );
    let second = write(
        &store,
        Slot::Quick,
        &mut save(a, SaveKind::Quick, 2, b"second"),
    );
    assert_eq!(first, second);
    assert_eq!(body_of(&second), b"second");
    let quicks = store
        .list()
        .into_iter()
        .filter(|e| e.listing.as_ref().is_ok_and(|l| l.playthrough == a))
        .count();
    assert_eq!(quicks, 1);
    assert_eq!(std::fs::read(&other).unwrap(), before);
}

// req: ENG-SAVE-017, ENG-SAVE-047
#[test]
fn autosaves_rotate_per_playthrough_by_sequence_number() {
    let dir = Dir::new();
    let store = SaveStore::new(&dir.0, build(), 3);
    let (a, b) = (new_playthrough(), new_playthrough());
    write(&store, Slot::Auto, &mut save(b, SaveKind::Auto, 0, b"b1"));
    let b_files: Vec<Vec<u8>> = store
        .list()
        .iter()
        .map(|e| std::fs::read(&e.path).unwrap())
        .collect();
    // Five autosaves, the system clock going back a day after the second.
    for (i, made) in [
        100_000,
        200_000,
        200_000 - 86_400,
        300_000 - 86_400,
        400_000 - 86_400,
    ]
    .iter()
    .enumerate()
    {
        write(
            &store,
            Slot::Auto,
            &mut save(a, SaveKind::Auto, *made, format!("a{}", i + 1).as_bytes()),
        );
    }
    let mut bodies: Vec<Vec<u8>> = store
        .list()
        .into_iter()
        .filter(|e| e.listing.as_ref().is_ok_and(|l| l.playthrough == a))
        .map(|e| body_of(&e.path))
        .collect();
    bodies.sort();
    assert_eq!(bodies, [b"a3".to_vec(), b"a4".to_vec(), b"a5".to_vec()]);
    let b_after: Vec<Vec<u8>> = store
        .list()
        .iter()
        .filter(|e| e.listing.as_ref().is_ok_and(|l| l.playthrough == b))
        .map(|e| std::fs::read(&e.path).unwrap())
        .collect();
    assert_eq!(b_after, b_files);
    // A lower count: the next autosave deletes the extras, oldest first.
    let mut store = store;
    store.set_autosaves(1);
    write(&store, Slot::Auto, &mut save(a, SaveKind::Auto, 500, b"a6"));
    let left: Vec<Vec<u8>> = store
        .list()
        .into_iter()
        .filter(|e| e.listing.as_ref().is_ok_and(|l| l.playthrough == a))
        .map(|e| body_of(&e.path))
        .collect();
    assert_eq!(left, [b"a6".to_vec()]);
}

// req: ENG-SAVE-050
#[test]
fn deleting_a_save_leaves_the_others() {
    let dir = Dir::new();
    let store = SaveStore::new(&dir.0, build(), 3);
    let p = new_playthrough();
    let files: Vec<PathBuf> = (0..3)
        .map(|i| {
            write(
                &store,
                Slot::NewManual,
                &mut save(p, SaveKind::Manual, i, &[i as u8]),
            )
        })
        .collect();
    let keep: Vec<Vec<u8>> = files[1..]
        .iter()
        .map(|f| std::fs::read(f).unwrap())
        .collect();
    store.delete(&files[0]).unwrap();
    assert_eq!(store.list().len(), 2);
    let after: Vec<Vec<u8>> = files[1..]
        .iter()
        .map(|f| std::fs::read(f).unwrap())
        .collect();
    assert_eq!(after, keep);
}

// req: ENG-SAVE-052
#[test]
fn a_quicksave_after_loading_goes_to_the_loaded_playthrough() {
    let dir = Dir::new();
    let store = SaveStore::new(&dir.0, build(), 3);
    let (a, b) = (new_playthrough(), new_playthrough());
    let manual = write(
        &store,
        Slot::NewManual,
        &mut save(a, SaveKind::Manual, 1, b"m"),
    );
    let b_quick = write(&store, Slot::Quick, &mut save(b, SaveKind::Quick, 1, b"bq"));
    let before = std::fs::read(&b_quick).unwrap();
    // Loading the manual save continues its playthrough.
    let loaded = decode_save(&std::fs::read(&manual).unwrap(), &build()).unwrap();
    let quick = write(
        &store,
        Slot::Quick,
        &mut save(loaded.listing.playthrough, SaveKind::Quick, 2, b"aq"),
    );
    assert!(quick.starts_with(manual.parent().unwrap()));
    assert_eq!(std::fs::read(&b_quick).unwrap(), before);
}

// req: ENG-SAVE-063, ENG-SAVE-020
#[test]
fn unreadable_files_list_as_invalid_and_temporaries_are_skipped_and_removed() {
    let dir = Dir::new();
    let store = SaveStore::new(&dir.0, build(), 3);
    let p = new_playthrough();
    let good = write(
        &store,
        Slot::NewManual,
        &mut save(p, SaveKind::Manual, 1, b"ok"),
    );
    let bytes = std::fs::read(&good).unwrap();
    let folder = good.parent().unwrap();
    let mut header = bytes.clone();
    header[20] ^= 1;
    std::fs::write(folder.join("manual-7"), &header).unwrap();
    let mut listing = bytes.clone();
    listing[60] ^= 1;
    std::fs::write(folder.join("manual-8"), &listing).unwrap();
    let mut newer = save(p, SaveKind::Manual, 1, b"n");
    newer.save_version = 9;
    std::fs::write(folder.join("manual-9"), encode_save(&newer).0).unwrap();
    let mut other = save(p, SaveKind::Manual, 1, b"o");
    other.game_id = "othergame".to_owned();
    std::fs::write(folder.join("manual-10"), encode_save(&other).0).unwrap();
    // A process killed during a write.
    std::fs::write(folder.join("quick.tmp"), b"half a save").unwrap();
    let list = store.list();
    assert_eq!(list.len(), 5, "{list:?}");
    let invalid: Vec<&SaveEntry> = list.iter().filter(|e| e.listing.is_err()).collect();
    assert_eq!(invalid.len(), 4);
    let mut problems = Vec::new();
    for e in &invalid {
        let error = e.listing.as_ref().unwrap_err();
        assert!(!error.detail.is_empty());
        problems.push(error.problem);
        store.delete(&e.path).unwrap();
    }
    // manual-10, manual-7, manual-8, manual-9, by path.
    assert_eq!(
        problems,
        [
            SaveProblem::OtherGame,
            SaveProblem::Damaged,
            SaveProblem::Damaged,
            SaveProblem::Newer
        ]
    );
    assert_eq!(store.list().len(), 1);
    // The next start removes the temporary file.
    store.remove_temporaries();
    assert!(!folder.join("quick.tmp").exists());
}
