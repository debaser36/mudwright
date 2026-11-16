use std::sync::Arc;

use mudwright_assets::{Package, write_package};
use mudwright_content::{
    KindRegistry, Layer, LogicRegistry, Validated, Value, cook_entries, read_entry, validate,
    validate_stack,
};
use mudwright_core::Position;
use mudwright_ecs::World;

use super::*;
use crate::define::{ComponentTypes, EntityKinds};
use crate::place::{NoBounds, register_world_kinds};
use crate::testkit::Dir;

fn kinds() -> KindRegistry {
    let mut world = World::new();
    crate::stream::register_components(&mut world);
    world.end_startup();
    let mut kinds = KindRegistry::with_engine_kinds();
    register_world_kinds(&mut kinds, Arc::new(NoBounds));
    EntityKinds::new(ComponentTypes::of(&world)).register(&mut kinds);
    kinds
}

const CHARACTERS: &str = r#"[[character]]
id = "smith"
name = "Smith"
body = "bodies/smith"
"#;

const TALK: &str = r#"dialogue smith_talk
var asked = false

topic ask_work for smith
  when not asked
  menu "Any work for me?"                       #line:p2x8rm

  speaker: My apprentice went to the old mine.   #line:k3f9qa
  choice "I'll find him."                        #line:a81bz0
    do asked = true
    speaker: Bless you.                          #line:q7v2lc
  choice "Not my problem."                       #line:h5w1tn
    speaker: Figures.                            #line:c9e3ub
    -> grumble
  speaker: Watch out for the foreman.            #line:t2n8wd

node grumble
  speaker: Nobody helps anybody anymore.         #line:x4r6pd
  -> end

// A second entry in the same file.
dialogue smith_more
topic news for smith
  repeatable
  order 2
  menu "News?"                                   #line:aaaaa1
  speaker: None today.                           #line:aaaaa2
"#;

fn check(files: &[(&str, &str)]) -> Validated {
    let files: Vec<(String, String)> = files
        .iter()
        .map(|(n, t)| ((*n).to_owned(), (*t).to_owned()))
        .collect();
    validate(&files, &kinds(), &LogicRegistry::new())
}

fn line_column(e: &mudwright_content::ContentError) -> (u32, u32) {
    match e.location.position() {
        Position::LineColumn { line, column } => (*line, *column),
        other => panic!("{other:?}"),
    }
}

/// The kinds and depths of a topic's or node's body elements.
fn shape(body: &Value) -> Vec<(String, i64)> {
    let mudwright_content::ValueKind::Array(items) = &body.kind else {
        panic!("{body:?}")
    };
    items
        .iter()
        .map(|e| {
            let kind = e.get("kind").and_then(Value::as_str).unwrap().to_owned();
            let depth = match e.get("depth").map(|d| &d.kind) {
                Some(mudwright_content::ValueKind::Int(d)) => *d,
                other => panic!("{other:?}"),
            };
            (kind, depth)
        })
        .collect()
}

// req: ENG-DLG-001
#[test]
fn dialogue_entries_cook_and_load_and_their_topics_and_nodes_read_by_id() {
    let v = check(&[("chars.toml", CHARACTERS), ("smith.dlg", TALK)]);
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    let dir = Dir::new();
    let path = dir.0.join("content.mwpk");
    write_package(&path, &cook_entries(&v, &kinds())).unwrap();
    let package = Package::open(&path).unwrap();
    let talk = read_entry(&package, DIALOGUE_KIND, "smith_talk").unwrap();
    let more = read_entry(&package, DIALOGUE_KIND, "smith_more").unwrap();
    let subs = |c: &mudwright_content::Checked| -> Vec<(String, String)> {
        c.entry
            .sub_entries
            .iter()
            .map(|s| (s.field.clone(), s.id.clone()))
            .collect()
    };
    assert_eq!(
        subs(&talk),
        [
            ("topics".to_owned(), "ask_work".to_owned()),
            ("nodes".to_owned(), "grumble".to_owned())
        ]
    );
    assert_eq!(subs(&more), [("topics".to_owned(), "news".to_owned())]);
    assert_eq!(talk.vars.len(), 1);
    // The topic's body keeps its tree as depths.
    let topic = &talk.entry.fields.get("topics").map(|t| match &t.kind {
        mudwright_content::ValueKind::Array(a) => a[0].clone(),
        _ => panic!(),
    });
    let topic = topic.as_ref().unwrap();
    let want: Vec<(String, i64)> = [
        ("line", 0),
        ("choice", 0),
        ("do", 1),
        ("line", 1),
        ("choice", 0),
        ("line", 1),
        ("jump", 1),
        ("line", 0),
    ]
    .iter()
    .map(|(k, d)| ((*k).to_owned(), *d))
    .collect();
    assert_eq!(shape(topic.get("body").unwrap()), want);
    assert_eq!(
        topic
            .get("menu")
            .and_then(|m| m.get("text"))
            .and_then(Value::as_str),
        Some("Any work for me?")
    );
    // Its condition and its effect compiled, with the other entry's flags.
    assert_eq!(talk.conditions.len(), 1);
    assert_eq!(talk.effects.len(), 1);
    let news = more.entry.fields.get("topics").unwrap();
    let mudwright_content::ValueKind::Array(news) = &news.kind else {
        panic!()
    };
    assert_eq!(
        news[0].get("repeatable").and_then(Value::as_bool),
        Some(true)
    );
}

// req: ENG-DLG-011
#[test]
fn a_line_indented_with_the_other_character_is_one_syntax_error_at_its_position() {
    let text = "dialogue d\ntopic t for smith\n  menu \"M\"\n  choice \"A\"\n\tspeaker: hi\n";
    let v = check(&[("chars.toml", CHARACTERS), ("d.dlg", text)]);
    assert_eq!(v.errors.len(), 1, "{:?}", v.errors);
    let e = &v.errors[0];
    assert_eq!(line_column(e), (5, 1));
    assert!(e.message.contains("syntax error"), "{}", e.message);
    assert!(v.get(DIALOGUE_KIND, "d").is_none());
    // Tabs first, then spaces, the other way round.
    let text = "dialogue d\ntopic t for smith\n\tmenu \"M\"\n\tchoice \"A\"\n\t  speaker: hi\n";
    let v = check(&[("chars.toml", CHARACTERS), ("d.dlg", text)]);
    assert_eq!(v.errors.len(), 1, "{:?}", v.errors);
    assert_eq!(line_column(&v.errors[0]), (5, 2));
}

fn stack(mod_text: &str) -> mudwright_content::StackReport {
    let layers = [
        Layer {
            mod_id: None,
            files: vec![
                ("chars.toml".to_owned(), CHARACTERS.to_owned()),
                ("smith.dlg".to_owned(), TALK.to_owned()),
            ],
        },
        Layer {
            mod_id: Some("m".to_owned()),
            files: vec![("m/talk.dlg".to_owned(), mod_text.to_owned())],
        },
    ];
    validate_stack(&layers, &kinds(), &LogicRegistry::new())
}

// req: ENG-DLG-061
#[test]
fn a_dialogue_entry_can_be_replaced_but_not_patched() {
    let body = "topic gossip for smith\n  menu \"Gossip?\"  #line:mmmmm1\n  speaker: Hush.  #line:mmmmm2\n";
    let report = stack(&format!("// A mod.\ndialogue smith_talk patch\n{body}"));
    let status = &report.mods[0];
    assert!(!status.active);
    assert_eq!(status.errors.len(), 1, "{:?}", status.errors);
    assert_eq!(line_column(&status.errors[0]).0, 2, "the `dialogue` line");
    assert!(status.errors[0].message.contains("syntax error"));
    let report = stack(&format!("dialogue smith_talk replace\n{body}"));
    assert!(report.mods[0].active, "{:?}", report.mods[0].errors);
    let talk = report.content.get(DIALOGUE_KIND, "smith_talk").unwrap();
    let ids: Vec<&str> = talk
        .entry
        .sub_entries
        .iter()
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(ids, ["gossip"]);
}

#[test]
fn syntax_details() {
    let ok = |text: &str| {
        let v = check(&[("chars.toml", CHARACTERS), ("d.dlg", text)]);
        assert!(v.errors.is_empty(), "{text}: {:?}", v.errors);
        v
    };
    let bad = |text: &str| -> String {
        let v = check(&[("chars.toml", CHARACTERS), ("d.dlg", text)]);
        assert_eq!(v.errors.len(), 1, "{text}: {:?}", v.errors);
        v.errors[0].message.clone()
    };
    // A choice's `when` and `shown` sit directly under it; `else` follows an `if`.
    let v = ok(
        "dialogue d\nvar n = 3\nvar f = 0.5\ntopic t for smith\n  menu \"M\"\n  choice \"A\"\n    when n > 2\n    shown\n    speaker: a\n  if n > 1\n    speaker: b\n  else\n    speaker: c\n",
    );
    let d = v.get(DIALOGUE_KIND, "d").unwrap();
    assert_eq!(d.vars.len(), 2);
    assert_eq!(d.conditions.len(), 2);
    assert!(bad("dialogue d\ntopic t for smith\n  menu \"M\"\n  else\n").contains("`else`"));
    assert!(bad("dialogue d\nvar s = \"x\"\n").contains("a default is"));
    assert!(
        bad("dialogue d\ntopic t for smith\n  menu \"M\"\n  speaker: a\n  when x\n")
            .contains("header")
    );
    assert!(
        bad("dialogue d\ntopic t for smith\n  menu \"M\"\n  speaker: a\n    speaker: b\n")
            .contains("indentation")
    );
    assert!(bad("  dialogue d\n").contains("indentation"));
    assert!(bad("topic t for smith\n").contains("dialogue"));
    assert!(bad("dialogue d\ntopic t for smith\n  menu \"M\" #line:abc\n").contains("line tag"));
    assert!(
        bad("dialogue d\ntopic t for smith\n  menu \"M\"\n  menu \"N\"\n").contains("two `menu`")
    );
    // A missing menu is a schema error.
    assert!(bad("dialogue d\ntopic t for smith\n  speaker: a\n").contains("menu"));
    // An error in a condition points into the dialogue file.
    let v = check(&[
        ("chars.toml", CHARACTERS),
        (
            "d.dlg",
            "dialogue d\ntopic t for smith\n  when (1 +\n  menu \"M\"\n",
        ),
    ]);
    assert_eq!(v.errors.len(), 1, "{:?}", v.errors);
    assert_eq!(line_column(&v.errors[0]).0, 3);
}
