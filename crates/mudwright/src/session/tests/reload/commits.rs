//! The editor's commits reaching the running world (ENG-EDIT, Edits reach sources on commit).

use mudwright_content::{ValueKind, cook_entries};
use mudwright_editor::{Commit, EntryOp, Sources};

use super::*;
use crate::content::POLL_INTERVAL;

/// A commit that sets the yard's entity list, as releasing a transform handle on the crate
/// does.
pub(super) fn move_crate(x: f64) -> Commit {
    let v = |kind| mudwright_content::Value { kind, span: 0..0 };
    let crate_entry = ValueKind::Table(vec![
        (
            "id".to_owned(),
            0..0,
            v(ValueKind::String("crate".to_owned())),
        ),
        (
            "position".to_owned(),
            0..0,
            v(ValueKind::Array(
                [x, 0.0, 0.0].map(|f| v(ValueKind::Float(f))).to_vec(),
            )),
        ),
    ]);
    Commit::new("move the crate").op(
        "yard.toml",
        EntryOp::Set {
            kind: "place".to_owned(),
            id: "yard".to_owned(),
            path: vec!["entities".to_owned()],
            value: ValueKind::Array(vec![v(crate_entry)]),
        },
    )
}

/// The cooked form of every active entry.
pub(super) fn cooked(live: &Live) -> Vec<mudwright_assets::CookedAsset> {
    let kinds = {
        let mut kinds = KindRegistry::with_engine_kinds();
        register_world_kinds(&mut kinds, Arc::new(NoBounds));
        live.world_content.entity_kinds.register(&mut kinds);
        kinds
    };
    let files = mudwright_content::read_root(&live.root.0).unwrap();
    let v = mudwright_content::validate(&files, &kinds, &LogicRegistry::new());
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    cook_entries(&v, &kinds)
}

// req: ENG-EDIT-002
#[test]
fn a_commit_and_the_same_hand_edit_give_identical_text_content_and_world() {
    let (mut edited, mut by_hand) = (yard(), yard());
    let crate_id = placed_id("yard", "crate");
    assert_eq!(edited.position(crate_id), Some(Vec3::new(2.0, 0.0, 0.0)));

    let mut sources = Sources::new(&edited.root.0);
    let batch = sources.commit(&move_crate(7.5)).unwrap();
    edited.content.hand(batch);
    by_hand.edit(
        "yard.toml",
        "position = [2.0, 0.0, 0.0]",
        "position = [7.5, 0.0, 0.0]",
    );
    for live in [&mut edited, &mut by_hand] {
        live.within_budget("the crate moving", |s| {
            position(s, crate_id) == Some(Vec3::new(7.5, 0.0, 0.0))
        });
    }
    assert_eq!(edited.text("yard.toml"), by_hand.text("yard.toml"));
    assert!(edited.text("yard.toml").starts_with("# The yard.\n"));
    assert_eq!(cooked(&edited), cooked(&by_hand));
}

// A commit goes to hot reload at once, and the watcher's event for the same write does
// nothing more.
// req: ENG-EDIT-002
#[test]
fn a_commit_skips_the_quiet_period_and_is_applied_once() {
    let mut live = yard();
    let mut sources = Sources::new(&live.root.0);
    let batch = sources.commit(&move_crate(7.5)).unwrap();
    let start = live.now;
    live.content.hand(batch);
    let crate_id = placed_id("yard", "crate");
    live.within_budget("the crate moving", |s| {
        position(s, crate_id) == Some(Vec3::new(7.5, 0.0, 0.0))
    });
    assert!(live.now - start <= TICK * 2, "{:?}", live.now - start);
    // The watcher reports the same write: no second batch.
    for _ in 0..30 {
        live.content.poll(live.now, &mut live.content_pool);
        assert_eq!(live.content_pool.pending(), 0, "no second batch");
        live.now += POLL_INTERVAL;
    }
    // A hand edit after it applies as usual.
    live.edit("yard.toml", "[7.5, 0.0, 0.0]", "[3.0, 0.0, 0.0]");
    live.within_budget("the hand edit", |s| {
        position(s, crate_id) == Some(Vec3::new(3.0, 0.0, 0.0))
    });
}

// req: ENG-EDIT-008
#[test]
fn a_commit_to_a_read_only_file_leaves_the_world_and_history_as_they_were() {
    let mut live = yard();
    let path = live.root.0.join("yard.toml");
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&path, permissions).unwrap();
    let mut sources = Sources::new(&live.root.0);
    let error = sources.commit(&move_crate(7.5)).unwrap_err();
    assert_eq!(error.file(), Some("yard.toml"));
    assert!(error.to_string().contains("yard.toml"), "{error}");
    assert_eq!(sources.undo_len(), 0);
    // No batch was handed on, and the watcher sees no change.
    live.frames(30);
    let crate_id = placed_id("yard", "crate");
    assert_eq!(live.position(crate_id), Some(Vec3::new(2.0, 0.0, 0.0)));
    assert_eq!(live.text("yard.toml"), YARD);
    // A read-only file can't be removed on Windows.
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    std::fs::set_permissions(&path, permissions).unwrap();
}
