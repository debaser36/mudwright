//! The quest and dialogue workspace: dialogue files written only from the text pane or by
//! span edits, the text pane refusing a commit over a hand edit, and the character view's
//! topics, on files in temporary content roots (ENG-EDIT, Quest and dialogue workspace).

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mudwright_content::{
    ContentKind, Field, FieldType, KindRegistry, LogicRegistry, Schema, Type, validate,
};
use mudwright_core::Position;
use mudwright_ecs::World;
use mudwright_editor::{
    Commit, EditError, EntryOp, PaneCommit, RenameIndex, Renamed, RootFiles, Sources, Template,
    TextPane, offered_topics,
};
use mudwright_world::define::{ComponentTypes, EntityKinds};
use mudwright_world::place::{NoBounds, register_world_kinds};

/// A content root in the temporary directory, removed when dropped.
struct Root(PathBuf);

impl Root {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir()
            .join("mudwright-editor-workspace")
            .join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let root = Self(dir);
        for (file, text) in files {
            root.write(file, text);
        }
        root
    }

    fn write(&self, file: &str, text: &str) {
        let path = self.0.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.0.join(file)).unwrap()
    }

    /// Every file, sorted, relative to the root.
    fn files(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = fs::read_dir(&self.0)
            .unwrap()
            .flatten()
            .filter(|e| e.path().is_file())
            .map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                (name, fs::read_to_string(e.path()).unwrap())
            })
            .collect();
        out.sort();
        out
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn kinds() -> KindRegistry {
    let mut world = World::new();
    mudwright_world::stream::register_components(&mut world);
    world.end_startup();
    let mut kinds = KindRegistry::with_engine_kinds();
    register_world_kinds(&mut kinds, Arc::new(NoBounds));
    EntityKinds::new(ComponentTypes::of(&world)).register(&mut kinds);
    kinds.register(ContentKind {
        name: "ware".to_owned(),
        schema: Schema::new(vec![Field::required("name", FieldType::PlayerText)]),
        cook_version: 1,
        check: None,
    });
    kinds
}

fn logic() -> LogicRegistry {
    let mut logic = LogicRegistry::new();
    logic.query("has", vec![Type::Entry("ware".to_owned())], Type::Bool);
    logic.effect("give", vec![Type::Entry("ware".to_owned())]);
    logic
}

fn errors(files: &[(String, String)]) -> Vec<String> {
    let v = validate(files, &kinds(), &logic());
    v.errors.iter().map(ToString::to_string).collect()
}

const ITEMS: &str = r#"[[ware]]
id = "iron_sword"
name = "Iron Sword"
"#;

const CHARACTERS: &str = r#"[[character]]
id = "smith"
name = "Smith"
body = "bodies/smith"

[[character]]
id = "miller"
name = "Miller"
body = "bodies/miller"
"#;

/// A dialogue file with unusual spacing and comments.
const TALK: &str = "//   Smith's lines,   kept as written.   \n\
dialogue smith_talk\n\
\n\
\n\
topic ask_sword for smith\n\
\x20   // four spaces, and a comment inside the topic\n\
\x20   when has(iron_sword)\n\
\x20   menu \"About this sword...\"                #line:p2x8rm\n\
\n\
\x20   speaker:    Keep it   sharp.  // not a comment     #line:k3f9qa\n\
\x20   do give(iron_sword)\n\
// the end\n";

fn game(name: &str) -> Root {
    Root::new(
        name,
        &[
            ("characters.toml", CHARACTERS),
            ("items.toml", ITEMS),
            ("smith.dlg", TALK),
        ],
    )
}

// req: ENG-EDIT-018
#[test]
fn a_dialogue_file_changes_only_in_its_renamed_spans_and_an_inserted_template() {
    let root = game("rename-template");
    let kinds = kinds();
    let logic = logic();
    assert_eq!(errors(&root.files()), Vec::<String>::new());
    let mut sources = Sources::new(&root.0);
    let mut pane = TextPane::open(&sources, "smith.dlg").unwrap();

    // An edit by entry never reaches a dialogue file.
    let by_entry = Commit::new("set").op(
        "smith.dlg",
        EntryOp::Remove {
            kind: "dialogue".to_owned(),
            id: "smith_talk".to_owned(),
            path: vec!["topics".to_owned()],
        },
    );
    assert!(matches!(
        sources.commit(&by_entry),
        Err(EditError::Invalid { file, .. }) if file == "smith.dlg"
    ));
    assert_eq!(root.read("smith.dlg"), TALK);

    // The rename: span edits.
    let files = root.files();
    let roots = [RootFiles {
        name: "game",
        files: &files,
    }];
    let what = Renamed::Entry {
        kind: "ware".to_owned(),
        id: "iron_sword".to_owned(),
    };
    let plan = RenameIndex::new(&roots, &kinds, &logic)
        .plan("game", &what, "steel_sword")
        .unwrap();
    sources.commit(&plan.commit).unwrap();
    let renamed = TALK.replace("iron_sword", "steel_sword");
    assert_eq!(root.read("smith.dlg"), renamed);
    assert_eq!(
        plan.changes
            .iter()
            .filter(|r| r.file == "smith.dlg")
            .count(),
        2
    );

    // The pane follows the rename, then inserts a topic template inside the `do` line.
    assert!(pane.refresh(&sources).unwrap());
    assert_eq!(pane.text(), renamed);
    let caret = renamed.find("give(").unwrap();
    pane.set_caret(caret);
    let t0 = Instant::now();
    pane.insert(
        &Template::Topic {
            id: "ask_more".to_owned(),
            character: "smith".to_owned(),
        },
        t0,
    );
    assert!(matches!(
        pane.commit(&mut sources).unwrap(),
        PaneCommit::Written(_)
    ));

    let at = renamed.find("// the end").unwrap();
    let template = "\ntopic ask_more for smith\n    menu \"New topic\"\n\n    speaker: New line.\n";
    let expected = format!("{}{template}{}", &renamed[..at], &renamed[at..]);
    assert_eq!(root.read("smith.dlg"), expected);
    assert_eq!(errors(&root.files()), Vec::<String>::new());
}

// req: ENG-EDIT-033
#[test]
fn the_text_pane_refuses_a_commit_over_a_hand_edit_and_offers_reload_or_overwrite() {
    let root = game("hand-edit");
    let mut sources = Sources::new(&root.0);
    let mut pane = TextPane::open(&sources, "smith.dlg").unwrap();
    let hand = TALK.replace("Keep it   sharp.", "Keep it oiled.");
    root.write("smith.dlg", &hand);

    pane.set_caret(TALK.find("// the end").unwrap());
    let t0 = Instant::now();
    pane.type_str("// typed\n", t0);
    assert_eq!(
        pane.tick(&mut sources, t0 + Duration::from_millis(499))
            .unwrap(),
        None
    );
    assert_eq!(
        pane.tick(&mut sources, t0 + Duration::from_millis(500))
            .unwrap(),
        Some(PaneCommit::Conflict)
    );
    assert!(pane.conflict());
    assert_eq!(root.read("smith.dlg"), hand);
    assert_eq!(sources.undo_len(), 0);
    // It doesn't try again on its own.
    assert_eq!(
        pane.tick(&mut sources, t0 + Duration::from_secs(5))
            .unwrap(),
        None
    );
    assert_eq!(pane.commit(&mut sources).unwrap(), PaneCommit::Conflict);
    assert_eq!(root.read("smith.dlg"), hand);

    // Reloading shows the hand edit and drops the pane's own change.
    pane.reload(&sources).unwrap();
    assert!(!pane.conflict());
    assert_eq!(pane.text(), hand);

    // Without a hand edit, the pane commits 500 ms after the last keystroke.
    let t1 = t0 + Duration::from_secs(10);
    pane.set_caret(0);
    pane.type_str("// one\n", t1);
    pane.type_str("// two\n", t1 + Duration::from_millis(300));
    assert_eq!(
        pane.tick(&mut sources, t1 + Duration::from_millis(600))
            .unwrap(),
        None
    );
    let written = pane
        .tick(&mut sources, t1 + Duration::from_millis(800))
        .unwrap();
    assert!(matches!(written, Some(PaneCommit::Written(_))));
    let committed = format!("// one\n// two\n{hand}");
    assert_eq!(root.read("smith.dlg"), committed);
    assert_eq!(sources.undo_len(), 1);

    // Overwriting commits the pane's text over the hand edit as a new step.
    let hand2 = committed.replace("// one\n", "");
    root.write("smith.dlg", &hand2);
    pane.type_str("// three\n", t1 + Duration::from_secs(1));
    assert_eq!(pane.commit(&mut sources).unwrap(), PaneCommit::Conflict);
    assert!(matches!(
        pane.overwrite(&mut sources).unwrap(),
        PaneCommit::Written(_)
    ));
    assert_eq!(root.read("smith.dlg"), pane.text());
    assert_eq!(sources.undo_len(), 2);
    sources.undo().unwrap();
    assert_eq!(root.read("smith.dlg"), hand2);
}

const GAME_A: &str = "dialogue smith_work\n\
\n\
topic ask_work for smith\n\
\x20 when has(iron_sword)\n\
\x20 menu \"Any work?\"\n\
\x20 speaker: No.\n\
\n\
topic ask_flour for miller\n\
\x20 menu \"Flour?\"\n\
\x20 speaker: Yes.\n";

const GAME_B: &str = "dialogue smith_gossip\n\
\n\
topic ask_town for smith\n\
\x20 order -1\n\
\x20 menu \"What's new?\"\n\
\x20 speaker: Nothing.\n";

const MOD_C: &str = "dialogue mod_smith\n\
\n\
topic ask_mod for smith\n\
\x20 when not has(iron_sword)\n\
\x20 menu \"Heard of the mod?\"\n\
\x20 speaker: What mod?\n";

// req: ENG-EDIT-019
#[test]
fn the_character_view_lists_the_topics_of_three_files_in_two_roots_with_their_conditions() {
    let kinds = kinds();
    let game: Vec<(String, String)> = [
        ("characters.toml", CHARACTERS),
        ("items.toml", ITEMS),
        ("work.dlg", GAME_A),
        ("gossip.dlg", GAME_B),
    ]
    .iter()
    .map(|(f, t)| ((*f).to_owned(), (*t).to_owned()))
    .collect();
    let test_mod = vec![("smith.dlg".to_owned(), MOD_C.to_owned())];
    let mut all = game.clone();
    all.extend(test_mod.clone());
    assert_eq!(errors(&all), Vec::<String>::new());

    let roots = [
        RootFiles {
            name: "game",
            files: &game,
        },
        RootFiles {
            name: "test_mod",
            files: &test_mod,
        },
    ];
    let topics = offered_topics(&roots, &kinds, "smith");
    let listed: Vec<(&str, &str, &str, Option<&str>)> = topics
        .iter()
        .map(|t| {
            (
                t.root.as_str(),
                t.file.as_str(),
                t.id.as_str(),
                t.when.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            ("game", "gossip.dlg", "ask_town", None),
            (
                "test_mod",
                "smith.dlg",
                "ask_mod",
                Some("not has(iron_sword)")
            ),
            ("game", "work.dlg", "ask_work", Some("has(iron_sword)")),
        ]
    );
    // Each opens at its ID in its file.
    assert!(matches!(
        topics[2].position,
        Position::LineColumn { line: 3, .. }
    ));
    assert_eq!(topics[2].menu, "Any work?");

    // A mod's replacement of a dialogue entry offers only the replacement's topics.
    let replacing = vec![(
        "smith.dlg".to_owned(),
        "dialogue smith_gossip replace\n\ntopic ask_rumor for smith\n  menu \"Rumors?\"\n  \
         speaker: None.\n"
            .to_owned(),
    )];
    let roots = [
        RootFiles {
            name: "game",
            files: &game,
        },
        RootFiles {
            name: "test_mod",
            files: &replacing,
        },
    ];
    let ids: Vec<String> = offered_topics(&roots, &kinds, "smith")
        .into_iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(ids, ["ask_rumor", "ask_work"]);
}
