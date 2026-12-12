use super::*;
use crate::language::LanguageRules;
use crate::logic::LogicRegistry;
use crate::message::{MessageFormatter, NoValues};
use crate::stack::{Layer, validate_stack};
use crate::testlog::{capture_log, take_logged};
use crate::translation::{LanguageTable, Localizer, PoSource};
use log::Level;

fn kinds() -> KindRegistry {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(ContentKind {
        name: "item".to_owned(),
        schema: Schema::new(vec![
            Field::required("name", FieldType::PlayerText),
            Field::optional("description", FieldType::PlayerText),
            Field::optional("damage", FieldType::Int),
        ]),
        cook_version: 1,
        check: None,
    });
    kinds.register(ContentKind {
        name: "quest".to_owned(),
        schema: Schema::new(vec![
            Field::required("title", FieldType::PlayerText),
            Field::optional(
                "log",
                FieldType::Table(Schema::new(vec![Field::optional(
                    "done",
                    FieldType::PlayerText,
                )])),
            ),
            Field::optional(
                "steps",
                FieldType::SubEntries(Schema::new(vec![
                    Field::optional("journal", FieldType::PlayerText),
                    Field::optional("goal", FieldType::Text),
                ])),
            ),
            Field::optional("hints", FieldType::List(Box::new(FieldType::PlayerText))),
        ]),
        cook_version: 1,
        check: None,
    });
    kinds
}

fn layer(mod_id: Option<&str>, file: &str, text: &str) -> Layer {
    Layer {
        mod_id: mod_id.map(str::to_owned),
        files: vec![(file.to_owned(), text.to_owned())],
    }
}

/// The default messages of a stack whose every layer must be valid.
fn texts(layers: &[Layer]) -> DefaultMessages {
    let report = validate_stack(layers, &kinds(), &LogicRegistry::new());
    assert!(
        report.content.errors.is_empty(),
        "{:?}",
        report.content.errors
    );
    assert!(report.mods.iter().all(|m| m.active), "{:?}", report.mods);
    report.texts
}

/// A German PO file with `(key, msgid, msgstr)` entries.
fn german(entries: &[(&str, &str, &str)]) -> String {
    let mut out = "msgid \"\"\nmsgstr \"\"\n\"Language: de\\n\"\n".to_owned();
    for (key, id, text) in entries {
        out.push_str(&format!(
            "\nmsgctxt \"{key}\"\nmsgid \"{id}\"\nmsgstr \"{text}\"\n"
        ));
    }
    out
}

/// A development localizer showing German from these `(path, text)` PO files.
fn in_german(defaults: DefaultMessages, files: &[(&str, &str)]) -> Localizer {
    let sources: Vec<PoSource<'_>> = files
        .iter()
        .map(|(path, text)| PoSource {
            path,
            text,
            own: true,
        })
        .collect();
    let (table, problems) =
        LanguageTable::build(LanguageRules::new("de"), &sources, &defaults, &[]);
    assert!(problems.is_empty(), "{problems:?}");
    let mut l = Localizer::new(
        defaults,
        MessageFormatter::new(LanguageRules::new("en")),
        true,
    );
    l.set_language(Some(table));
    l
}

#[test]
fn keys_derive_from_kind_entry_sub_entry_and_field_and_text_entries_from_their_id() {
    let kinds = kinds();
    let file = "[[quest]]\nid = \"missing_smith\"\ntitle = \"The Missing Smith\"\n\
                hints = [\"Ask around\"]\nlog = { done = \"Found him\" }\n\
                [[quest.steps]]\nid = \"ask_around\"\njournal = \"Ask in town.\"\ngoal = \"x\"\n\
                [[text]]\nid = \"settings_title\"\nmessage = \"Settings\"\n";
    let report = validate_stack(
        &[layer(None, "q.toml", file)],
        &kinds,
        &LogicRegistry::new(),
    );
    assert!(
        report.content.errors.is_empty(),
        "{:?}",
        report.content.errors
    );
    let mut keys: Vec<(String, String)> = report
        .content
        .entries
        .values()
        .flat_map(|c| entry_texts(&c.entry, &kinds))
        .map(|t| {
            assert_eq!(&file[t.at..t.at + 1], "\"", "{t:?} points at its string");
            (t.key, t.text)
        })
        .collect();
    keys.sort();
    let want = [
        ("quest.missing_smith.ask_around.journal", "Ask in town."),
        ("quest.missing_smith.log.done", "Found him"),
        ("quest.missing_smith.title", "The Missing Smith"),
        ("text.settings_title", "Settings"),
    ];
    let want: Vec<(String, String)> = want
        .iter()
        .map(|(k, t)| ((*k).to_owned(), (*t).to_owned()))
        .collect();
    assert_eq!(keys, want, "text in a plain list has no key");
    for (key, _) in &want {
        assert_eq!(report.texts.roots(key), Some(&[GAME_ROOT.to_owned()][..]));
    }
}

// req: ENG-LOC-002
#[test]
fn a_game_greeting_and_an_engine_greeting_each_show_their_own_translation() {
    let mut defaults = texts(&[layer(
        None,
        "text.toml",
        "[[text]]\nid = \"greeting\"\nmessage = \"Well met\"\n",
    )]);
    defaults
        .insert(ENGINE_ROOT, "text.greeting", "Hello")
        .unwrap();
    let game = german(&[("text.greeting", "Well met", "Sei gegrüßt")]);
    let engine = german(&[("text.greeting", "Hello", "Hallo")]);
    let mut l = in_german(
        defaults,
        &[("lang/de/game.po", &game), ("lang/de/engine.po", &engine)],
    );
    assert_eq!(
        l.format_text("text.greeting", &NoValues, &NoValues),
        "Sei gegrüßt"
    );
    assert_eq!(
        l.format(ENGINE_ROOT, "text.greeting", &NoValues, &NoValues),
        "Hallo"
    );
}

const ITEMS: &str = "[[item]]\nid = \"sword\"\nname = \"Sword\"\ndescription = \"Sharp.\"\n\
                     [[item]]\nid = \"axe\"\nname = \"Axe\"\n";

fn game_german() -> String {
    german(&[
        ("item.sword.name", "Sword", "Schwert"),
        ("item.sword.description", "Sharp.", "Scharf."),
        ("item.axe.name", "Axe", "Axt"),
    ])
}

// req: ENG-LOC-003
#[test]
fn a_replacement_keeps_the_game_translation_of_an_unchanged_name_only() {
    let replacing = "[[item]]\nid = \"sword\"\nreplace = true\nname = \"Sword\"\ndamage = 9\n\
                     [[item]]\nid = \"axe\"\nreplace = true\nname = \"Great Axe\"\n";
    let defaults = texts(&[
        layer(None, "items.toml", ITEMS),
        layer(Some("tweaks"), "mods/tweaks/items.toml", replacing),
    ]);
    assert_eq!(
        defaults.roots("item.sword.name"),
        Some(&["tweaks".to_owned(), GAME_ROOT.to_owned()][..])
    );
    assert_eq!(
        defaults.roots("item.sword.description"),
        None,
        "the replacement has no description"
    );
    let game = game_german();
    let mut l = in_german(defaults, &[("lang/de/game.po", &game)]);
    let mut show = |key: &str| l.format_text(key, &NoValues, &NoValues);
    assert_eq!(show("item.sword.name"), "Schwert");
    assert_eq!(show("item.axe.name"), "Great Axe");
}

#[test]
fn a_mod_translation_of_its_own_key_wins_over_the_kept_one_and_a_patch_rekeys_what_it_sets() {
    let replacing = "[[item]]\nid = \"sword\"\nreplace = true\nname = \"Sword\"\n";
    let patching = "[[item]]\nid = \"axe\"\npatch = true\ndescription = \"Heavy.\"\n";
    let defaults = texts(&[
        layer(None, "items.toml", ITEMS),
        layer(Some("tweaks"), "mods/tweaks/items.toml", replacing),
        layer(Some("axes"), "mods/axes/items.toml", patching),
    ]);
    let game = game_german();
    let tweaks = german(&[("item.sword.name", "Sword", "Klinge")]);
    let axes = german(&[("item.axe.description", "Heavy.", "Schwer.")]);
    let mut l = in_german(
        defaults,
        &[
            ("lang/de/game.po", &game),
            ("lang/de/tweaks.po", &tweaks),
            ("lang/de/axes.po", &axes),
        ],
    );
    let mut show = |key: &str| l.format_text(key, &NoValues, &NoValues);
    assert_eq!(show("item.sword.name"), "Klinge");
    assert_eq!(
        show("item.axe.name"),
        "Axt",
        "the patch doesn't set the name"
    );
    assert_eq!(show("item.axe.description"), "Schwer.");
}

// req: ENG-LOC-020
#[test]
fn a_text_entry_shown_without_its_count_shows_the_placeholder_and_logs_once() {
    capture_log();
    let defaults = texts(&[layer(
        None,
        "text.toml",
        "[[text]]\nid = \"arrows_left\"\nmessage = \"{count} arrows left\"\nvalues = [\"count\"]\n",
    )]);
    let mut l = Localizer::new(
        defaults,
        MessageFormatter::new(LanguageRules::new("en")),
        true,
    );
    take_logged();
    for _ in 0..60 {
        assert_eq!(
            l.format_text("text.arrows_left", &NoValues, &NoValues),
            "{count} arrows left"
        );
    }
    let logged = take_logged();
    let errors: Vec<&String> = logged
        .iter()
        .filter(|(level, _)| *level == Level::Error)
        .map(|(_, m)| m)
        .collect();
    assert_eq!(errors.len(), 1, "{logged:?}");
    assert!(errors[0].contains("text.arrows_left") && errors[0].contains("count"));
}

#[test]
fn a_key_the_active_content_lacks_shows_itself_with_one_error() {
    capture_log();
    let mut l = Localizer::new(
        DefaultMessages::new(),
        MessageFormatter::new(LanguageRules::new("en")),
        true,
    );
    take_logged();
    for _ in 0..3 {
        assert_eq!(
            l.format_text("text.nope", &NoValues, &NoValues),
            "text.nope"
        );
    }
    let logged = take_logged();
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(logged[0].1.contains("text.nope"));
}
