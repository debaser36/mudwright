use super::*;
use crate::message::{Arg, NoValues};
use crate::testlog::{capture_log, take_logged};
use log::Level;

/// A PO file for a language with `(key, msgid, msgstr)` entries.
fn po(language: &str, entries: &[(&str, &str, &str)]) -> String {
    let mut out = format!("msgid \"\"\nmsgstr \"\"\n\"Language: {language}\\n\"\n");
    for (key, id, text) in entries {
        out.push_str(&format!(
            "\nmsgctxt \"{key}\"\nmsgid \"{id}\"\nmsgstr \"{text}\"\n"
        ));
    }
    out
}

fn own<'a>(path: &'a str, text: &'a str) -> PoSource<'a> {
    PoSource {
        path,
        text,
        own: true,
    }
}

fn defaults(messages: &[(&str, &str, &str)]) -> DefaultMessages {
    let mut d = DefaultMessages::new();
    for (root, key, text) in messages {
        d.insert(root, key, text).unwrap();
    }
    d
}

/// A localizer showing `tag`, built from `files`, with the given message globals.
fn localizer(
    tag: &str,
    defaults: DefaultMessages,
    files: &[PoSource<'_>],
    globals: &[&str],
) -> (Localizer, Vec<LocProblem>) {
    let (table, problems) =
        LanguageTable::build(LanguageRules::new(tag), files, &defaults, globals);
    let mut l = Localizer::new(
        defaults,
        MessageFormatter::new(LanguageRules::new("en")),
        true,
    );
    l.set_language(Some(table));
    (l, problems)
}

fn show(l: &mut Localizer, root: &str, key: &str) -> String {
    l.format(root, key, &NoValues, &NoValues)
}

fn levels(logged: &[(Level, String)], level: Level) -> Vec<&str> {
    logged
        .iter()
        .filter(|(l, _)| *l == level)
        .map(|(_, m)| m.as_str())
        .collect()
}

// req: ENG-LOC-008
#[test]
fn translations_are_found_by_key_not_by_their_english_text() {
    let d = defaults(&[
        ("game", "item.key.name", "Key"),
        ("game", "text.key_hint", "Key"),
    ]);
    let file = po(
        "de",
        &[
            ("item.key.name", "Key", "Schlüssel"),
            ("text.key_hint", "Key", "Taste"),
        ],
    );
    let (mut l, problems) = localizer("de", d, &[own("lang/de/game.po", &file)], &[]);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(show(&mut l, "game", "item.key.name"), "Schlüssel");
    assert_eq!(show(&mut l, "game", "text.key_hint"), "Taste");
    // Another root's file isn't the game's.
    let d = defaults(&[("game", "text.key_hint", "Key")]);
    let (mut l, _) = localizer("de", d, &[own("lang/de/engine.po", &file)], &[]);
    assert_eq!(show(&mut l, "game", "text.key_hint"), "Key");
}

// req: ENG-LOC-016
#[test]
fn translations_of_removed_keys_are_skipped_with_one_warning_per_file() {
    capture_log();
    let d = defaults(&[("game", "text.kept", "Kept")]);
    let file = po(
        "de",
        &[
            ("text.gone_1", "One", "Eins"),
            ("text.kept", "Kept", "Behalten"),
            ("text.gone_2", "Two", "Zwei"),
            ("text.gone_3", "Three", "Drei"),
        ],
    );
    let (mut l, problems) = localizer("de", d, &[own("lang/de/game.po", &file)], &[]);
    let logged = take_logged();
    let warnings = levels(&logged, Level::Warn);
    assert_eq!(warnings.len(), 1, "{logged:?}");
    assert!(warnings[0].contains("lang/de/game.po") && warnings[0].contains('3'));
    assert!(levels(&logged, Level::Error).is_empty());
    assert_eq!(problems.len(), 1);
    assert_eq!(show(&mut l, "game", "text.kept"), "Behalten");
}

// req: ENG-LOC-028
#[test]
fn broken_mismatched_and_undeclared_files_are_handled_as_failures_says() {
    capture_log();
    let d = || {
        defaults(&[
            ("game", "text.title", "Title"),
            ("game", "text.start", "Start"),
        ])
    };
    let truncated = format!(
        "{}\nmsgctxt \"text.start\"\nmsgid \"Start\"\n",
        po("de", &[("text.title", "Title", "Überschrift")])
    );
    let (mut l, problems) = localizer("de", d(), &[own("lang/de/game.po", &truncated)], &[]);
    let logged = take_logged();
    let errors = levels(&logged, Level::Error);
    assert_eq!(errors.len(), 1, "{logged:?}");
    assert!(errors[0].contains("lang/de/game.po:"), "{}", errors[0]);
    assert_eq!(problems.len(), 1);
    assert_eq!(show(&mut l, "game", "text.title"), "Title");

    let austrian = po("de_AT", &[("text.title", "Title", "Überschrift")]);
    let (mut l, problems) = localizer("de-AT", d(), &[own("lang/de-at/game.po", &austrian)], &[]);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(show(&mut l, "game", "text.title"), "Überschrift");
    // A header for another language makes the whole file missing.
    let swiss = po("de_CH", &[("text.title", "Title", "Überschrift")]);
    let (mut l, problems) = localizer("de-AT", d(), &[own("lang/de-at/game.po", &swiss)], &[]);
    assert!(problems[0].error && problems[0].message.contains("de_CH"));
    assert_eq!(show(&mut l, "game", "text.title"), "Title");

    take_logged();
    let unknown = po("xx", &[("text.title", "Title", "Xitle")]);
    let files = [
        own("lang/de-at/game.po", &austrian),
        own("lang/xx/game.po", &unknown),
    ];
    let problems = check_po_files(&files, &["en", "de-AT"]);
    let logged = take_logged();
    assert_eq!(levels(&logged, Level::Warn).len(), 1, "{logged:?}");
    assert!(levels(&logged, Level::Warn)[0].contains("lang/xx/game.po"));
    assert_eq!(problems.len(), 1);
    assert!(!problems[0].error);
}

// req: ENG-LOC-006
#[test]
fn a_translation_reading_an_unknown_value_is_reported_with_its_line_and_skipped() {
    capture_log();
    let d = defaults(&[
        ("game", "text.arrows", "{count} arrows"),
        ("game", "text.title", "Title"),
    ]);
    let file = po(
        "de",
        &[
            ("text.title", "Title", "Überschrift"),
            (
                "text.arrows",
                "{count} arrows",
                "{count} Pfeile von {owner}",
            ),
        ],
    );
    let (mut l, problems) = localizer(
        "de",
        d,
        &[own("lang/de/game.po", &file)],
        &["player_gender"],
    );
    let logged = take_logged();
    let errors = levels(&logged, Level::Error);
    assert_eq!(errors.len(), 1, "{logged:?}");
    // The entry for `text.arrows` starts at line 9, its `msgstr` at line 11.
    assert!(
        errors[0].starts_with("lang/de/game.po:11:"),
        "{}",
        errors[0]
    );
    assert!(errors[0].contains("owner"));
    assert_eq!(problems.len(), 1);
    let count = [("count", Arg::Number(crate::Number::Int(3)))];
    assert_eq!(
        l.format("game", "text.arrows", &count, &NoValues),
        "3 arrows"
    );
    assert_eq!(show(&mut l, "game", "text.title"), "Überschrift");
}

#[test]
fn a_translation_with_a_category_its_language_lacks_or_bad_syntax_is_skipped() {
    let d = defaults(&[("game", "a", "{n} x"), ("game", "b", "b")]);
    let file = po(
        "de",
        &[
            ("a", "{n} x", "{n, plural, few {# y} other {# z}}"),
            ("b", "b", "{"),
        ],
    );
    let (_, problems) = localizer("de", d, &[own("lang/de/game.po", &file)], &[]);
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems[0].message.contains("`few`"));
    assert!(problems[1].message.contains("syntax"));
}

// req: ENG-LOC-005
#[test]
fn a_russian_translation_from_a_po_file_selects_on_a_global_its_english_lacks() {
    let d = defaults(&[("game", "text.found_key", "You found the key.")]);
    let file = po(
        "ru",
        &[(
            "text.found_key",
            "You found the key.",
            "{player_gender, select, feminine {Ты нашла ключ.} other {Ты нашёл ключ.}}",
        )],
    );
    let files = [own("lang/ru/game.po", &file)];
    let (mut l, problems) = localizer("ru", d, &files, &["player_gender"]);
    assert!(problems.is_empty(), "{problems:?}");
    let shown = |l: &mut Localizer, gender: &str| {
        l.format(
            "game",
            "text.found_key",
            &NoValues,
            &[("player_gender", Arg::Text(gender))],
        )
    };
    assert_eq!(shown(&mut l, "masculine"), "Ты нашёл ключ.");
    assert_eq!(shown(&mut l, "feminine"), "Ты нашла ключ.");
    l.set_language(None);
    assert_eq!(shown(&mut l, "masculine"), "You found the key.");
    assert_eq!(shown(&mut l, "feminine"), "You found the key.");
}

// req: ENG-LOC-011
#[test]
fn a_stale_translation_shows_and_warns_once_until_its_flag_is_cleared() {
    capture_log();
    // The English text changed after the translation was made.
    let changed = || defaults(&[("game", "text.greeting", "Hello there!")]);
    let file = po("de", &[("text.greeting", "Hello!", "Hallo!")]);
    let (mut l, _) = localizer("de", changed(), &[own("lang/de/game.po", &file)], &[]);
    take_logged();
    // 60 s at 60 frames a second.
    for _ in 0..3600 {
        assert_eq!(show(&mut l, "game", "text.greeting"), "Hallo!");
    }
    let logged = take_logged();
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert_eq!(logged[0].0, Level::Warn);
    assert!(logged[0].1.contains("text.greeting"));

    // What the export leaves: the new `msgid` and the fuzzy flag, which alone keeps it stale.
    let greeting = crate::export::ExportText {
        key: "text.greeting".to_owned(),
        text: "Hello there!".to_owned(),
        notes: Vec::new(),
    };
    let exported = crate::export::write_po(&crate::export::refresh_po(
        Some(&parse_po(&file).unwrap()),
        "game",
        "de",
        &[greeting],
        "2026-12-13 00:00+0000",
    ));
    assert!(
        exported.contains("#, fuzzy\n#| msgid \"Hello!\"\n"),
        "{exported}"
    );
    assert!(exported.contains("msgid \"Hello there!\"\nmsgstr \"Hallo!\""));
    let (mut l, _) = localizer("de", changed(), &[own("lang/de/game.po", &exported)], &[]);
    take_logged();
    for _ in 0..3600 {
        assert_eq!(show(&mut l, "game", "text.greeting"), "Hallo!");
    }
    assert_eq!(take_logged().len(), 1);

    // A translator clears the flag.
    let reviewed = exported.replace("#, fuzzy\n", "");
    let (mut l, _) = localizer("de", changed(), &[own("lang/de/game.po", &reviewed)], &[]);
    take_logged();
    assert_eq!(show(&mut l, "game", "text.greeting"), "Hallo!");
    assert!(take_logged().is_empty());

    // A release build shows it without a warning.
    let defaults = changed();
    let (table, _) = LanguageTable::build(
        LanguageRules::new("de"),
        &[own("lang/de/game.po", &exported)],
        &defaults,
        &[],
    );
    let mut l = Localizer::new(
        defaults,
        MessageFormatter::new(LanguageRules::new("en")),
        false,
    );
    l.set_language(Some(table));
    take_logged();
    assert_eq!(show(&mut l, "game", "text.greeting"), "Hallo!");
    assert!(take_logged().is_empty());
}

// req: ENG-LOC-014
#[test]
fn mods_translate_any_root_and_the_later_one_wins() {
    let d = defaults(&[
        ("game", "text.title", "Title"),
        ("third", "text.map", "Map"),
    ]);
    let first_game = po("de", &[("text.title", "Title", "Überschrift vom Ersten")]);
    let first_third = po("de", &[("text.map", "Map", "Karte")]);
    let second_game = po("de", &[("text.title", "Title", "Überschrift vom Zweiten")]);
    let modded = |path, text| PoSource {
        path,
        text,
        own: false,
    };
    let files = [
        modded("lang/de/game.po", first_game.as_str()),
        modded("lang/de/third.po", first_third.as_str()),
        modded("lang/de/game.po", second_game.as_str()),
    ];
    let (mut l, problems) = localizer("de", d, &files, &[]);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(
        show(&mut l, "game", "text.title"),
        "Überschrift vom Zweiten"
    );
    assert_eq!(show(&mut l, "third", "text.map"), "Karte");
}

// req: ENG-LOC-002
#[test]
fn equal_keys_of_different_roots_keep_their_own_translations() {
    let d = defaults(&[
        ("game", "text.greeting", "Hello"),
        ("a_mod", "text.greeting", "Hi"),
    ]);
    let game = po("de", &[("text.greeting", "Hello", "Guten Tag")]);
    let modded = po("de", &[("text.greeting", "Hi", "Servus")]);
    let files = [
        own("lang/de/game.po", &game),
        own("lang/de/a_mod.po", &modded),
    ];
    let (mut l, _) = localizer("de", d, &files, &[]);
    assert_eq!(show(&mut l, "game", "text.greeting"), "Guten Tag");
    assert_eq!(show(&mut l, "a_mod", "text.greeting"), "Servus");
}

#[test]
fn a_missing_translation_falls_back_and_a_missing_key_shows_itself_once() {
    capture_log();
    let d = defaults(&[("game", "text.title", "Title")]);
    let (mut l, _) = localizer("de", d, &[], &[]);
    assert_eq!(show(&mut l, "game", "text.title"), "Title");
    assert!(take_logged().is_empty());
    for _ in 0..3 {
        assert_eq!(show(&mut l, "game", "text.nope"), "text.nope");
    }
    let logged = take_logged();
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(logged[0].1.contains("text.nope"));
}

#[test]
fn tags_and_paths() {
    assert!(same_tag("de_AT", "de-at"));
    assert!(!same_tag("de", "de-AT"));
    assert_eq!(po_path("lang/de/game.po"), Some(("de", "game")));
    assert_eq!(po_path("lang/de/x/game.po"), None);
    assert_eq!(po_path("lang/game.pot"), None);
}
