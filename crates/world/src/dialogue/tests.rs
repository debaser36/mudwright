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

// req: ENG-DLG-001, ENG-DATA-001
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

fn pairs(files: &[(&str, &str)]) -> Vec<(String, String)> {
    files
        .iter()
        .map(|(n, t)| ((*n).to_owned(), (*t).to_owned()))
        .collect()
}

/// A tag source that gives these tags in order.
fn draws(list: &[&str]) -> impl FnMut() -> String {
    let mut list: Vec<String> = list.iter().rev().map(|s| (*s).to_owned()).collect();
    move || list.pop().expect("a tag to draw")
}

// req: ENG-DLG-008
#[test]
fn the_tagging_command_appends_a_space_and_a_tag_and_changes_nothing_else() {
    let original = "dialogue d\r\ntopic t for smith\r\n  menu \"Hello?\"\r\n\r\n  speaker: Hi.   \r\n  choice \"Bye.\"\r\n    player: Bye. #line:aaaaa1\r\n  speaker: Done. #line:aaaaa2\r\n// speaker: a comment\r\n";
    let files = pairs(&[("d.dlg", original), ("other.toml", "x = 1\n")]);
    // The first draw is a tag the file uses already: it is drawn again.
    let mut draw = draws(&["aaaaa1", "bbbbb1", "bbbbb2", "bbbbb3"]);
    let tagged = tag_lines(&files, &mut draw).unwrap();
    assert_eq!(tagged.added, 3);
    assert_eq!(tagged.files.len(), 1, "only the dialogue file");
    let new = &tagged.files[0].1;
    for tag in ["bbbbb1", "bbbbb2", "bbbbb3"] {
        assert_eq!(new.matches(&format!(" #line:{tag}")).count(), 1, "{new}");
    }
    assert!(new.contains("  menu \"Hello?\" #line:bbbbb1\r\n"), "{new}");
    assert!(new.contains("  speaker: Hi.    #line:bbbbb2\r\n"), "{new}");
    // Removing each added space and tag restores the original bytes.
    let mut restored = new.clone();
    for tag in ["bbbbb1", "bbbbb2", "bbbbb3"] {
        restored = restored.replace(&format!(" #line:{tag}"), "");
    }
    assert_eq!(restored, original);
    // A second run changes no file.
    let again = tag_lines(&pairs(&[("d.dlg", new)]), &mut draws(&[])).unwrap();
    assert_eq!(again, Tagged::default());
    // The tagged file loads with no warning.
    let v = check(&[("chars.toml", CHARACTERS), ("d.dlg", new)]);
    assert!(v.errors.is_empty() && v.warnings.is_empty(), "{v:?}");
    // The generator gives six lower-case letters and digits.
    let mut source = tag_source(7);
    let tag = source();
    assert!(
        tag.len() == 6
            && tag
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    );
    assert_ne!(source(), tag);
}

const UNTAGGED: &str =
    "dialogue quiet\ntopic t for smith\n  menu \"Psst.\" #line:uuuuu1\n  speaker: No tag here.\n";

// req: ENG-DLG-009
#[test]
fn an_untagged_element_is_a_warning_in_development_and_rejected_by_cook_and_mod_cook() {
    // A development load accepts it and warns once, naming its position.
    let v = check(&[("chars.toml", CHARACTERS), ("q.dlg", UNTAGGED)]);
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    assert!(v.get(DIALOGUE_KIND, "quiet").is_some());
    assert_eq!(v.warnings.len(), 1, "{:?}", v.warnings);
    assert_eq!(line_column(&v.warnings[0]), (4, 3));
    crate::testkit::logs::start();
    let files = pairs(&[("chars.toml", CHARACTERS), ("q.dlg", UNTAGGED)]);
    let (_store, errors) =
        mudwright_content::ContentStore::load(files, &kinds(), &LogicRegistry::new());
    assert!(errors.is_empty());
    let warned = crate::testkit::logs::at(log::Level::Warn);
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(
        warned[0].contains("q.dlg") && warned[0].contains("line tag"),
        "{warned:?}"
    );
    // Cook mode fails with an error at that position.
    let root = Dir::new();
    std::fs::write(root.0.join("chars.toml"), CHARACTERS).unwrap();
    std::fs::write(root.0.join("q.dlg"), UNTAGGED).unwrap();
    let package = root.0.join("out.mwpk");
    match mudwright_content::cook_content_mode(&root.0, &kinds(), &LogicRegistry::new(), &package) {
        Err(mudwright_content::CookFailure::Invalid(errors)) => {
            assert_eq!(errors.len(), 1, "{errors:?}");
            assert_eq!(line_column(&errors[0]), (4, 3));
        }
        other => panic!("{other:?}"),
    }
    assert!(!package.exists());
    // A mod holding the file is disabled with that error.
    let report = stack(UNTAGGED);
    assert!(!report.mods[0].active);
    assert_eq!(
        report.mods[0].errors.len(),
        1,
        "{:?}",
        report.mods[0].errors
    );
    assert_eq!(line_column(&report.mods[0].errors[0]), (4, 3));
}

// req: ENG-DLG-010
#[test]
fn two_elements_with_one_tag_in_a_root_are_invalid_naming_both_positions() {
    let copy = "dialogue copy\ntopic t for smith\n  menu \"Again?\" #line:ccccc1\n\n  speaker: Watch out for the foreman.            #line:t2n8wd\n";
    let v = check(&[
        ("chars.toml", CHARACTERS),
        ("smith.dlg", TALK),
        ("copy.dlg", copy),
    ]);
    assert_eq!(v.errors.len(), 2, "{:?}", v.errors);
    let copied = v
        .errors
        .iter()
        .find(|e| e.location.file() == "copy.dlg")
        .unwrap();
    assert_eq!(line_column(copied), (5, 56), "at the tag");
    assert!(copied.message.contains("t2n8wd"), "{}", copied.message);
    assert!(
        copied.message.contains("smith.dlg, line 15"),
        "{}",
        copied.message
    );
    let original = v
        .errors
        .iter()
        .find(|e| e.location.file() == "smith.dlg")
        .unwrap();
    assert_eq!(line_column(original).0, 15);
    assert!(
        original.message.contains("copy.dlg, line 5"),
        "{}",
        original.message
    );
    assert!(v.get(DIALOGUE_KIND, "copy").is_none() && v.get(DIALOGUE_KIND, "smith_talk").is_none());
    // A mod may use a tag of the game's root: tags are unique within a root.
    let report = stack(copy);
    assert!(report.mods[0].active, "{:?}", report.mods[0].errors);
}

// req: ENG-DLG-039
#[test]
fn extra_speakers_with_one_label_or_a_reserved_label_are_invalid() {
    for (with, word) in [
        ("old_mine#foreman, quarry#foreman", "two extra speakers"),
        ("smith as player", "`player`"),
        ("smith as speaker", "`speaker`"),
    ] {
        let text = format!(
            "dialogue d\ntopic t for smith\n  menu \"M\" #line:wwwww1\n  with {with}\n  speaker: Hi. #line:wwwww2\n"
        );
        let v = check(&[("chars.toml", CHARACTERS), ("d.dlg", &text)]);
        assert_eq!(v.errors.len(), 1, "{with}: {:?}", v.errors);
        assert_eq!(line_column(&v.errors[0]).0, 4, "at the `with` line");
        assert!(
            v.errors[0].message.contains(word),
            "{}",
            v.errors[0].message
        );
    }
    // Distinct labels are fine, and a line may use them.
    let text = "dialogue d\ntopic t for smith\n  menu \"M\" #line:wwwww1\n  with old_mine#foreman, quarry#foreman as boss\n  boss: Hm. #line:wwwww2\n  foreman: Yes. #line:wwwww3\n";
    let v = check(&[("chars.toml", CHARACTERS), ("d.dlg", text)]);
    // The speakers name place entries that don't exist here; only that is wrong.
    assert!(
        v.errors.iter().all(|e| !e.message.contains("label")),
        "{:?}",
        v.errors
    );
}

// req: ENG-DLG-060
#[test]
fn line_text_runs_to_its_end_less_its_tag_and_only_a_leading_slash_pair_comments() {
    let text = "dialogue d\ntopic t for smith\n  menu \"M\" #line:sssss1\n  // A comment.\n  speaker: see http://example.org // later\n  choice \"Say \\\"hi\\\" \\\\o/\" #line:sssss2\n";
    let v = check(&[("chars.toml", CHARACTERS), ("d.dlg", text)]);
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    let d = v.get(DIALOGUE_KIND, "d").unwrap();
    let topic = match &d.entry.fields.get("topics").unwrap().kind {
        mudwright_content::ValueKind::Array(a) => a[0].clone(),
        _ => panic!(),
    };
    let body = match &topic.get("body").unwrap().kind {
        mudwright_content::ValueKind::Array(a) => a.clone(),
        _ => panic!(),
    };
    assert_eq!(body.len(), 2, "the comment is no element");
    assert_eq!(
        body[0].get("text").and_then(Value::as_str),
        Some("see http://example.org // later")
    );
    assert_eq!(
        body[1].get("text").and_then(Value::as_str),
        Some("Say \"hi\" \\o/")
    );
    let tagged = tag_lines(&pairs(&[("d.dlg", text)]), &mut draws(&["ttttt1"])).unwrap();
    assert!(
        tagged.files[0]
            .1
            .contains("speaker: see http://example.org // later #line:ttttt1\n"),
        "{}",
        tagged.files[0].1
    );
}

#[test]
fn the_kind_check_finds_unknown_labels_and_jumps_and_a_shared_id() {
    let bad = |body: &str| -> Vec<String> {
        let text = format!("dialogue d\ntopic t for smith\n  menu \"M\" #line:kkkkk1\n{body}");
        let v = check(&[("chars.toml", CHARACTERS), ("d.dlg", &text)]);
        v.errors.iter().map(|e| e.message.clone()).collect()
    };
    assert!(bad("  wife: Hi. #line:kkkkk2\n")[0].contains("`wife`"));
    assert!(bad("  -> nowhere\n")[0].contains("no node"));
    assert!(bad("  -> end\nnode t\n  speaker: x #line:kkkkk2\n")[0].contains("one ID space"));
    assert!(bad("  -> n\nnode n\n  player: x #line:kkkkk2\n").is_empty());
}

// req: ENG-DATA-007
#[test]
fn an_unknown_name_in_the_dialogue_syntax_reports_its_line_and_column() {
    let at = |text: &str| -> ((u32, u32), String) {
        let v = check(&[("chars.toml", CHARACTERS), ("d.dlg", text)]);
        assert_eq!(v.errors.len(), 1, "{text}: {:?}", v.errors);
        (line_column(&v.errors[0]), v.errors[0].message.clone())
    };
    let head = "dialogue d\r\nvar asked = false\r\ntopic t for smith\r\n";
    let (pos, message) = at(&format!(
        "{head}  when asked and nobody_knows\r\n  menu \"M\"\r\n"
    ));
    assert_eq!(pos, (4, 18));
    assert!(message.contains("nobody_knows"), "{message}");
    // In a body's `if`, after non-ASCII line text, and in a `do`.
    let (pos, _) = at(&format!(
        "{head}  menu \"M\"\r\n  speaker: Grüße, Fremder.\r\n  if asked or nobody_knows\r\n"
    ));
    assert_eq!(pos, (6, 15));
    let (pos, _) = at(&format!(
        "{head}  menu \"M\"\r\n  do nobody_knows = true\r\n"
    ));
    assert_eq!(pos, (5, 6));
}

#[test]
fn dialogue_lines_choices_and_menus_are_keyed_by_their_tags_in_their_root() {
    let body = "topic gossip for smith\n  menu \"Gossip?\"  #line:mmmmm1\n  speaker: Hush.  #line:mmmmm2\n";
    let report = stack(&format!("dialogue other_talk\n{body}"));
    assert!(report.mods[0].active, "{:?}", report.mods[0].errors);
    let game = ["game".to_owned()];
    let m = ["m".to_owned()];
    for tag in ["p2x8rm", "k3f9qa", "a81bz0"] {
        assert_eq!(report.texts.roots(tag), Some(&game[..]), "{tag}");
    }
    assert_eq!(report.texts.roots("mmmmm1"), Some(&m[..]));
    assert_eq!(report.texts.text("m", "mmmmm2"), Some("Hush."));
    assert_eq!(
        report.texts.text("game", "p2x8rm"),
        Some("Any work for me?")
    );
}

const GREET: &str = "dialogue greet\ntopic hello for smith\n  menu \"Hello.\" #line:ggggg1\n  \
    speaker: {player_gender, select, feminine {Welcome, sister.} other {Welcome, brother.}} \
    #line:ggggg2\n";

fn gendered_logic() -> LogicRegistry {
    let mut logic = LogicRegistry::new();
    logic.message_global("player_gender");
    logic
}

// req: ENG-LOC-007
#[test]
fn a_line_selecting_on_a_message_global_takes_the_form_for_its_value() {
    use mudwright_content::{
        Arg, DefaultMessages, GAME_ROOT, LanguageRules, Localizer, MessageFormatter, NoValues,
        entry_texts,
    };
    let kinds = kinds();
    let files = pairs(&[("chars.toml", CHARACTERS), ("greet.dlg", GREET)]);
    let v = validate(&files, &kinds, &gendered_logic());
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    let mut defaults = DefaultMessages::new();
    let mut line = None;
    for c in v.entries.values() {
        for t in entry_texts(&c.entry, &kinds) {
            defaults.insert(GAME_ROOT, &t.key, &t.text).unwrap();
            defaults.show_from(&t.key, vec![GAME_ROOT.to_owned()]);
            if t.text.contains("select") {
                line = Some(t.key);
            }
        }
    }
    let line = line.unwrap();
    let rules = LanguageRules::new("en");
    let mut localizer = Localizer::new(defaults, MessageFormatter::new(rules), false);
    for (gender, form) in [
        ("feminine", "Welcome, sister."),
        ("masculine", "Welcome, brother."),
    ] {
        let globals = [("player_gender", Arg::Text(gender))];
        assert_eq!(localizer.format_text(&line, &NoValues, &globals), form);
    }
}

// req: ENG-LOC-007
#[test]
fn a_line_or_an_item_description_naming_a_passed_value_fails_the_cook_at_its_position() {
    let owe = "dialogue owe\ntopic debt for smith\n  menu \"Debt?\" #line:ooooo1\n  \
        speaker: You owe me {count} coins. #line:ooooo2\n";
    let item = "[[item]]\nid = \"coin\"\nname = \"Coin\"\nmesh = \"models/coin\"\n\
        description = \"Worth {count} pennies.\"\n";
    let cases = [("owe.dlg", owe, (4, 24)), ("items.toml", item, (5, 23))];
    for (name, text, at) in cases {
        let root = Dir::new();
        std::fs::write(root.0.join("chars.toml"), CHARACTERS).unwrap();
        std::fs::write(root.0.join(name), text).unwrap();
        let package = root.0.join("out.mwpk");
        match mudwright_content::cook_content_mode(&root.0, &kinds(), &gendered_logic(), &package) {
            Err(mudwright_content::CookFailure::Invalid(errors)) => {
                assert_eq!(errors.len(), 1, "{errors:?}");
                assert!(errors[0].message.contains("`count`"), "{errors:?}");
                assert!(errors[0].to_string().contains(name), "{errors:?}");
                assert_eq!(line_column(&errors[0]), at, "{errors:?}");
            }
            other => panic!("{name}: {other:?}"),
        }
        assert!(!package.exists());
    }
    // A message global is fine in both.
    let root = Dir::new();
    std::fs::write(root.0.join("chars.toml"), CHARACTERS).unwrap();
    std::fs::write(root.0.join("greet.dlg"), GREET).unwrap();
    std::fs::write(
        root.0.join("items.toml"),
        item.replace(
            "Worth {count} pennies.",
            "{player_gender, select, other {Worth a penny.}}",
        ),
    )
    .unwrap();
    let package = root.0.join("out.mwpk");
    let cooked =
        mudwright_content::cook_content_mode(&root.0, &kinds(), &gendered_logic(), &package);
    assert!(cooked.is_ok(), "{cooked:?}");
}

/// A node whose `if` blocks nest `levels` deep, with a line in the innermost.
fn nested_ifs(levels: usize) -> String {
    let mut text = "dialogue deep\nnode n\n".to_owned();
    for level in 1..=levels {
        text.push_str(&format!("{}if a\n", " ".repeat(level)));
    }
    text.push_str(&format!(
        "{}speaker: Hi. #line:aaaaaa\n",
        " ".repeat(levels + 1)
    ));
    text
}

// req: ENG-DLG-062, ENG-DATA-021
#[test]
fn blocks_nested_beyond_32_levels_are_a_syntax_error_not_a_stack_overflow() {
    let parse = |levels| mudwright_content::parse_source("deep.dlg", &nested_ifs(levels), &kinds());
    let errors = parse(32).errors;
    assert!(errors.is_empty(), "{errors:?}");
    for levels in [5_000, 33] {
        let errors = parse(levels).errors;
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].message.contains("32 levels"), "{errors:?}");
        // The first element too deep: below the entry, the node, and 33 `if`s.
        assert_eq!(line_column(&errors[0]).0, 36);
    }
}
