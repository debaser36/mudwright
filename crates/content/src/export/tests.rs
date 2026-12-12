use super::*;
use crate::schema::KindRegistry;

const NOW: &str = "2026-12-13 09:41+0000";

fn text(key: &str, message: &str) -> ExportText {
    ExportText {
        key: key.to_owned(),
        text: message.to_owned(),
        notes: vec![format!("entry: text {key}")],
    }
}

fn entry<'a>(file: &'a PoFile, key: &str) -> Option<&'a PoEntry> {
    file.entries
        .iter()
        .find(|e| e.context.as_deref() == Some(key))
}

/// Writes and parses again, as the next export reads it.
fn round(file: &PoFile) -> PoFile {
    parse_po(&write_po(file)).unwrap()
}

/// A German file whose three entries are translated.
fn translated(texts: &[ExportText]) -> PoFile {
    let mut file = refresh_po(None, "game", "de", texts, NOW);
    for e in &mut file.entries[1..] {
        e.text = format!("de: {}", e.id);
        e.comments.push("checked by Anna".to_owned());
    }
    round(&file)
}

#[test]
fn po_dates_are_utc_minutes() {
    assert_eq!(po_date(0), "1970-01-01 00:00+0000");
    assert_eq!(po_date(1_797_154_860), NOW);
    assert_eq!(po_date(951_868_740), "2000-02-29 23:59+0000");
}

// req: ENG-LOC-009
#[test]
fn an_export_adds_marks_and_obsoletes_exactly_the_three_changed_entries_and_then_changes_nothing() {
    let before = [
        text("text.a", "Alpha"),
        text("text.b", "Bravo"),
        text("text.c", "Charlie"),
    ];
    let old = translated(&before);
    // Added `d`, changed `b`, removed `c`.
    let after = [
        text("text.a", "Alpha"),
        text("text.b", "Bravo, changed"),
        text("text.d", "Delta"),
    ];
    let new = round(&refresh_po(Some(&old), "game", "de", &after, "later"));

    assert_eq!(new.entries[0], old.entries[0], "the header is kept");
    let a = entry(&new, "text.a").unwrap();
    let old_a = entry(&old, "text.a").unwrap();
    assert_eq!(
        (&a.id, &a.text, &a.comments, &a.flags),
        (&old_a.id, &old_a.text, &old_a.comments, &old_a.flags)
    );

    let b = entry(&new, "text.b").unwrap();
    assert_eq!(b.id, "Bravo, changed");
    assert_eq!(b.text, "de: Bravo", "the translation is kept");
    assert!(b.fuzzy());
    assert_eq!(b.previous_id.as_deref(), Some("Bravo"));
    assert_eq!(b.comments, ["checked by Anna"]);

    let d = entry(&new, "text.d").unwrap();
    assert_eq!((d.id.as_str(), d.text.as_str()), ("Delta", ""));
    assert!(!d.fuzzy() && !d.obsolete);

    let c = entry(&new, "text.c").unwrap();
    assert!(c.obsolete);
    assert_eq!((c.id.as_str(), c.text.as_str()), ("Charlie", "de: Charlie"));
    // Obsolete entries come after the others.
    assert!(new.entries.last().unwrap().obsolete);
    assert_eq!(new.entries.len(), 5);

    // A second export changes no byte.
    let again = write_po(&refresh_po(Some(&new), "game", "de", &after, "later still"));
    assert_eq!(again, write_po(&new));

    // Restoring the removed text revives its translation.
    let restored = [
        after[0].clone(),
        after[1].clone(),
        before[2].clone(),
        after[2].clone(),
    ];
    let revived = round(&refresh_po(Some(&new), "game", "de", &restored, "later"));
    let c = entry(&revived, "text.c").unwrap();
    assert!(!c.obsolete && !c.fuzzy());
    assert_eq!(c.text, "de: Charlie");
    assert!(revived.entries.iter().all(|e| !e.obsolete));
}

// req: ENG-LOC-009
#[test]
fn an_untranslated_changed_message_gets_no_fuzzy_flag_and_a_marked_one_keeps_its_first_message() {
    let old = round(&refresh_po(
        None,
        "game",
        "de",
        &[text("text.a", "One")],
        NOW,
    ));
    let new = refresh_po(Some(&old), "game", "de", &[text("text.a", "Two")], NOW);
    let a = entry(&new, "text.a").unwrap();
    assert!(!a.fuzzy() && a.previous_id.is_none());

    let mut old = old;
    old.entries[1].text = "Eins".to_owned();
    let twice = [text("text.a", "Two"), text("text.a", "Three")];
    let mut file = old;
    for t in twice {
        file = round(&refresh_po(Some(&file), "game", "de", &[t], NOW));
    }
    let a = entry(&file, "text.a").unwrap();
    assert_eq!(a.id, "Three");
    assert_eq!(a.previous_id.as_deref(), Some("One"));
    assert_eq!(a.flags, ["fuzzy"]);
}

#[test]
fn written_po_files_parse_back_to_the_same_entries() {
    let file = PoFile {
        entries: vec![
            new_header("game", Some("de"), NOW),
            PoEntry {
                comments: vec![String::new(), "a note".to_owned()],
                extracted: vec!["entry: text a".to_owned()],
                flags: vec!["fuzzy".to_owned()],
                previous_id: Some("Two\nlines".to_owned()),
                context: Some("text.a".to_owned()),
                id: "Two \"quoted\"\nlines\twith \\ tabs\n".to_owned(),
                text: "Zwei\nZeilen".to_owned(),
                ..PoEntry::default()
            },
            PoEntry {
                flags: vec!["fuzzy".to_owned()],
                previous_id: Some("Old\nGone".to_owned()),
                context: Some("text.gone".to_owned()),
                id: "Gone\nfor good".to_owned(),
                text: "Weg".to_owned(),
                obsolete: true,
                ..PoEntry::default()
            },
        ],
    };
    let parsed = parse_po(&write_po(&file)).unwrap();
    let strip = |f: &PoFile| -> Vec<PoEntry> {
        f.entries
            .iter()
            .map(|e| PoEntry {
                line: 0,
                text_line: 0,
                ..e.clone()
            })
            .collect()
    };
    assert_eq!(strip(&parsed), strip(&file));
    assert_eq!(parsed.header("Language"), Some("de"));
}

#[test]
fn a_template_lists_every_message_untranslated_and_keeps_its_header() {
    let texts = [text("text.a", "Alpha"), text("text.b", "Bravo")];
    let first = round(&template(None, "game", &texts, NOW));
    assert_eq!(first.header("POT-Creation-Date"), Some(NOW));
    assert_eq!(first.header("Language"), None);
    assert!(first.entries[1..].iter().all(|e| e.text.is_empty()));
    assert_eq!(first.entries.len(), 3);
    let second = template(Some(&first), "game", &texts, "later");
    assert_eq!(write_po(&second), write_po(&first));
}

fn kinds() -> KindRegistry {
    KindRegistry::with_engine_kinds()
}

const SOURCE: &str = "[[language]]\nid = \"german\"\ntag = \"de\"\nname = \"Deutsch\"\n\n\
    [[language]]\nid = \"english\"\ntag = \"en\"\nname = \"English\"\n\n\
    [[text]]\nid = \"greeting\"\nmessage = \"Hello, {name}! {weather}\"\nvalues = [\"name\"]\n";

// req: ENG-LOC-009
#[test]
fn a_root_exports_each_declared_language_but_the_default_and_a_template_with_notes() {
    let sources = vec![("texts.toml".to_owned(), SOURCE.to_owned())];
    let shipped = vec![(
        "lang/pl/game.po".to_owned(),
        write_po(&refresh_po(None, "game", "pl", &[], NOW)),
    )];
    let files = export_root(&sources, &shipped, &kinds(), "game", "en", None, NOW).unwrap();
    let paths: Vec<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        paths,
        ["lang/pl/game.po", "lang/de/game.po", "lang/game.pot"]
    );
    let de = parse_po(&files[1].1).unwrap();
    assert_eq!(de.header("Language"), Some("de"));
    let greeting = entry(&de, "text.greeting").unwrap();
    assert_eq!(
        greeting.extracted,
        [
            "entry: text greeting",
            "values: name",
            "globals: weather",
            "texts.toml:13"
        ]
    );

    // Exporting again over what it wrote changes nothing.
    let mut all = files.clone();
    all.extend(
        shipped
            .iter()
            .filter(|(p, _)| files.iter().all(|(q, _)| q != p))
            .cloned(),
    );
    let again = export_root(&sources, &all, &kinds(), "game", "en", None, "later").unwrap();
    assert!(again.is_empty(), "{again:?}");
}

// req: ENG-LOC-009
#[test]
fn a_game_root_also_refreshes_the_engine_root_including_a_default_language_that_isnt_english() {
    let sources = vec![("texts.toml".to_owned(), SOURCE.to_owned())];
    let engine = [text("text.settings_title", "Settings")];
    let files = export_root(&sources, &[], &kinds(), "game", "de", Some(&engine), NOW).unwrap();
    let paths: Vec<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        paths,
        [
            "lang/en/game.po",
            "lang/game.pot",
            "lang/de/engine.po",
            "lang/engine.pot"
        ]
    );
    let de = parse_po(&files[2].1).unwrap();
    assert_eq!(entry(&de, "text.settings_title").unwrap().id, "Settings");
}

#[test]
fn invalid_content_or_an_unreadable_po_file_fails_the_export() {
    let bad = vec![("texts.toml".to_owned(), "[[text]]\nid = \"x\"\n".to_owned())];
    assert!(export_root(&bad, &[], &kinds(), "game", "en", None, NOW).is_err());
    let sources = vec![("texts.toml".to_owned(), SOURCE.to_owned())];
    let broken = vec![("lang/de/game.po".to_owned(), "msgid \"x\n".to_owned())];
    let error = export_root(&sources, &broken, &kinds(), "game", "en", None, NOW).unwrap_err();
    assert!(error.starts_with("lang/de/game.po:1:"), "{error}");
}
